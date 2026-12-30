use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use bollard::models::{ContainerUpdateBody, SystemDataUsageResponse};
use bollard::query_parameters::{
    ListImagesOptionsBuilder, ListVolumesOptionsBuilder, PruneBuildOptionsBuilder,
};
use bollard::Docker;
use runline_domain::entities::{
    ContainerAction, DockerDaemonSettings, DockerDiskUsage, DockerResourceSettings,
    DockerResourceUpdate, DockerRuntimeKind,
};
use runline_domain::{DomainError, DomainResult};
use serde_json::{json, Map, Value};

use super::colima;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerDesktopVmConfig {
    pub cpus: u32,
    pub memory_mb: u64,
    pub swap_mb: u64,
    pub disk_size_mb: u64,
    pub data_folder: String,
    pub use_resource_saver: bool,
    pub resource_saver_timeout_minutes: u32,
}

#[derive(Debug, Clone)]
enum DesktopSettingsProbe {
    Loaded {
        path: PathBuf,
        raw: String,
        config: DockerDesktopVmConfig,
    },
    PermissionDenied {
        path: PathBuf,
    },
    Unavailable {
        reason: String,
    },
}

/// Reads macOS host hardware CPU core count and total physical RAM in MiB.
pub fn read_host_hardware() -> (u32, u64) {
    let cpus = Command::new("sysctl")
        .args(["-n", "hw.ncpu"])
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(8);

    let memory_mb = Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|bytes| bytes / (1024 * 1024))
        .filter(|&mb| mb >= 1024)
        .unwrap_or(8192);

    (cpus, memory_mb)
}

/// Parses Docker Desktop `settings-store.json` (4.35+) or legacy `settings.json`.
pub fn parse_docker_desktop_settings_json(
    raw: &str,
    fallback_cpus: u32,
    fallback_memory_mb: u64,
) -> Option<DockerDesktopVmConfig> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;

    let cpus = read_u64_key(obj, &["cpus", "CpuCount", "cpuCount"])
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(fallback_cpus.max(1));

    let memory_mb = read_u64_key(obj, &["memoryMiB", "MemoryMiB"])
        .filter(|&v| v >= 512)
        .unwrap_or(fallback_memory_mb.max(1024));

    let swap_mb = read_u64_key(obj, &["swapMiB", "SwapMiB"]).unwrap_or(1024);

    let disk_size_mb = read_u64_key(obj, &["diskSizeMiB", "DiskSizeMiB"])
        .filter(|&v| v >= 4096)
        .unwrap_or(65_536);

    let data_folder = read_string_key(obj, &["dataFolder", "DataFolder"]).unwrap_or_default();

    let use_resource_saver =
        read_bool_key(obj, &["useResourceSaver", "UseResourceSaver"]).unwrap_or(true);

    let timeout_minutes = if let Some(secs) = read_u64_key(obj, &["ResourceSaverTimeoutSeconds"]) {
        ((secs.max(60)) / 60) as u32
    } else if let Some(mins) = read_u64_key(obj, &["resourceSaverTimeout", "ResourceSaverTimeout"])
    {
        mins.max(1) as u32
    } else {
        5
    };

    Some(DockerDesktopVmConfig {
        cpus,
        memory_mb,
        swap_mb,
        disk_size_mb,
        data_folder,
        use_resource_saver,
        resource_saver_timeout_minutes: timeout_minutes,
    })
}

/// Merges updated VM resource values into an existing Docker Desktop settings JSON document,
/// preserving all unrelated preferences and matching either PascalCase or camelCase schemas.
pub fn merge_docker_desktop_settings_json(
    raw: &str,
    update: &DockerResourceUpdate,
) -> DomainResult<String> {
    let mut root: Value = if raw.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(raw).map_err(|err| {
            DomainError::Docker(format!("invalid Docker Desktop settings JSON: {err}"))
        })?
    };

    let obj = root.as_object_mut().ok_or_else(|| {
        DomainError::Docker("Docker Desktop settings JSON root is not an object".to_string())
    })?;

    let prefers_pascal = obj.contains_key("CpuCount")
        || obj.contains_key("MemoryMiB")
        || obj.contains_key("DiskSizeMiB")
        || obj.contains_key("DataFolder")
        || obj.contains_key("UseResourceSaver");

    set_numeric_key(
        obj,
        &["cpus", "CpuCount", "cpuCount"],
        if prefers_pascal { "CpuCount" } else { "cpus" },
        u64::from(update.cpus.max(1)),
    );
    set_numeric_key(
        obj,
        &["memoryMiB", "MemoryMiB"],
        if prefers_pascal {
            "MemoryMiB"
        } else {
            "memoryMiB"
        },
        update.memory_mb.max(1024),
    );
    set_numeric_key(
        obj,
        &["swapMiB", "SwapMiB"],
        if prefers_pascal { "SwapMiB" } else { "swapMiB" },
        update.swap_mb,
    );
    set_numeric_key(
        obj,
        &["diskSizeMiB", "DiskSizeMiB"],
        if prefers_pascal {
            "DiskSizeMiB"
        } else {
            "diskSizeMiB"
        },
        update.disk_size_mb.max(16_384),
    );
    let trimmed_folder = update.data_folder.trim();
    if !trimmed_folder.is_empty() {
        set_string_key(
            obj,
            &["dataFolder", "DataFolder"],
            if prefers_pascal {
                "DataFolder"
            } else {
                "dataFolder"
            },
            trimmed_folder,
        );
    }
    set_bool_key(
        obj,
        &["useResourceSaver", "UseResourceSaver"],
        if prefers_pascal {
            "UseResourceSaver"
        } else {
            "useResourceSaver"
        },
        update.use_resource_saver,
    );

    let mins = u64::from(update.resource_saver_timeout_minutes.max(1));
    if obj.contains_key("ResourceSaverTimeoutSeconds") {
        obj.insert("ResourceSaverTimeoutSeconds".to_string(), json!(mins * 60));
    } else if obj.contains_key("ResourceSaverTimeout") {
        obj.insert("ResourceSaverTimeout".to_string(), json!(mins));
    } else if obj.contains_key("resourceSaverTimeout") || !prefers_pascal {
        obj.insert("resourceSaverTimeout".to_string(), json!(mins));
    } else {
        obj.insert("ResourceSaverTimeoutSeconds".to_string(), json!(mins * 60));
    }

    serde_json::to_string_pretty(&root).map_err(|err| {
        DomainError::Docker(format!(
            "failed to serialize Docker Desktop settings: {err}"
        ))
    })
}

/// Parses `~/.docker/daemon.json` into typed daemon resource settings.
pub fn parse_daemon_json(raw: &str) -> DockerDaemonSettings {
    let mut settings = DockerDaemonSettings::default();
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return settings;
    };
    if let Some(exp) = val.get("experimental").and_then(Value::as_bool) {
        settings.experimental = exp;
    }
    if let Some(gc_enabled) = val.pointer("/builder/gc/enabled").and_then(Value::as_bool) {
        settings.builder_gc_enabled = gc_enabled;
    }
    if let Some(keep) = val
        .pointer("/builder/gc/defaultKeepStorage")
        .and_then(Value::as_str)
    {
        if !keep.trim().is_empty() {
            settings.builder_gc_keep_storage = keep.trim().to_string();
        }
    }
    if let Some(shm) = val.get("default-shm-size").and_then(Value::as_str) {
        settings.default_shm_size = shm.trim().to_string();
    }
    settings
}

/// Merges edited daemon resource fields into `~/.docker/daemon.json`, preserving all unrelated entries.
pub fn merge_daemon_json(raw: &str, settings: &DockerDaemonSettings) -> DomainResult<String> {
    let mut root: Value = if raw.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(raw)
            .map_err(|err| DomainError::Docker(format!("invalid ~/.docker/daemon.json: {err}")))?
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| DomainError::Docker("daemon.json root must be a JSON object".to_string()))?;

    obj.insert("experimental".to_string(), json!(settings.experimental));

    let builder = obj
        .entry("builder".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !builder.is_object() {
        *builder = Value::Object(Map::new());
    }
    if let Some(builder_obj) = builder.as_object_mut() {
        let gc = builder_obj
            .entry("gc".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !gc.is_object() {
            *gc = Value::Object(Map::new());
        }
        if let Some(gc_obj) = gc.as_object_mut() {
            gc_obj.insert("enabled".to_string(), json!(settings.builder_gc_enabled));
            let keep = if settings.builder_gc_keep_storage.trim().is_empty() {
                "20GB"
            } else {
                settings.builder_gc_keep_storage.trim()
            };
            gc_obj.insert("defaultKeepStorage".to_string(), json!(keep));
        }
    }

    let shm = settings.default_shm_size.trim();
    if shm.is_empty() {
        obj.remove("default-shm-size");
    } else {
        obj.insert("default-shm-size".to_string(), json!(shm));
    }

    serde_json::to_string_pretty(&root)
        .map_err(|err| DomainError::Docker(format!("failed to serialize daemon.json: {err}")))
}

fn read_u64_key(obj: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(val) = obj.get(*key) {
            if let Some(n) = val.as_u64() {
                return Some(n);
            }
            if let Some(f) = val.as_f64() {
                if f >= 0.0 {
                    return Some(f.round() as u64);
                }
            }
        }
    }
    None
}

fn read_bool_key(obj: &Map<String, Value>, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_bool))
}

fn read_string_key(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn set_numeric_key(obj: &mut Map<String, Value>, candidates: &[&str], default_key: &str, val: u64) {
    let target = candidates
        .iter()
        .find(|k| obj.contains_key(**k))
        .copied()
        .unwrap_or(default_key);
    obj.insert(target.to_string(), json!(val));
}

fn set_string_key(obj: &mut Map<String, Value>, candidates: &[&str], default_key: &str, val: &str) {
    let target = candidates
        .iter()
        .find(|k| obj.contains_key(**k))
        .copied()
        .unwrap_or(default_key);
    obj.insert(target.to_string(), json!(val));
}

fn set_bool_key(obj: &mut Map<String, Value>, candidates: &[&str], default_key: &str, val: bool) {
    let target = candidates
        .iter()
        .find(|k| obj.contains_key(**k))
        .copied()
        .unwrap_or(default_key);
    obj.insert(target.to_string(), json!(val));
}

fn docker_desktop_settings_candidates(home: &Path) -> Vec<(PathBuf, bool)> {
    let group_dir = home
        .join("Library")
        .join("Group Containers")
        .join("group.com.docker");
    vec![
        (group_dir.join("settings-store.json"), true),
        (group_dir.join("settings.json"), false),
    ]
}

fn probe_docker_desktop_settings(
    home: Option<&Path>,
    fallback_cpus: u32,
    fallback_memory_mb: u64,
) -> DesktopSettingsProbe {
    let Some(home_dir) = home else {
        return DesktopSettingsProbe::Unavailable {
            reason: "HOME directory not set".to_string(),
        };
    };

    let candidates = docker_desktop_settings_candidates(home_dir);
    let mut permission_denied_path: Option<PathBuf> = None;

    for (path, _is_store) in candidates {
        match std::fs::read_to_string(&path) {
            Ok(raw) => {
                if let Some(config) =
                    parse_docker_desktop_settings_json(&raw, fallback_cpus, fallback_memory_mb)
                {
                    return DesktopSettingsProbe::Loaded { path, raw, config };
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                if permission_denied_path.is_none() {
                    permission_denied_path = Some(path);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => continue,
        }
    }

    if let Some(path) = permission_denied_path {
        return DesktopSettingsProbe::PermissionDenied { path };
    }

    DesktopSettingsProbe::Unavailable {
        reason: "Docker Desktop settings file not found".to_string(),
    }
}

fn detect_runtime_kind(home: Option<&Path>, active_os: &str) -> DockerRuntimeKind {
    if Path::new("/Applications/Docker.app").exists()
        || active_os.to_ascii_lowercase().contains("docker desktop")
    {
        return DockerRuntimeKind::DockerDesktop;
    }
    if let Some(home_dir) = home {
        if colima::load_saved_colima_home(home_dir).is_some()
            || home_dir.join(".colima").exists()
            || home_dir.join(".config/colima").exists()
            || std::env::var_os("COLIMA_HOME").is_some()
        {
            return DockerRuntimeKind::Colima;
        }
        if home_dir.join(".orbstack").exists() {
            return DockerRuntimeKind::OrbStack;
        }
        if home_dir.join(".rd").exists() {
            return DockerRuntimeKind::RancherDesktop;
        }
    }
    if Path::new("/opt/homebrew/bin/colima").exists() || Path::new("/usr/local/bin/colima").exists()
    {
        return DockerRuntimeKind::Colima;
    }
    DockerRuntimeKind::Unknown
}

fn read_daemon_settings(home: Option<&Path>) -> DockerDaemonSettings {
    let Some(home_dir) = home else {
        return DockerDaemonSettings::default();
    };
    let path = home_dir.join(".docker").join("daemon.json");
    match std::fs::read_to_string(path) {
        Ok(raw) => parse_daemon_json(&raw),
        Err(_) => DockerDaemonSettings::default(),
    }
}

fn map_disk_usage(df: SystemDataUsageResponse) -> DockerDiskUsage {
    let mut usage = DockerDiskUsage::default();

    if let Ok(val) = serde_json::to_value(&df) {
        // Docker API >= 1.52 summary objects (`image_usage`, `container_usage`, `volume_usage`, `build_cache_usage`)
        if let Some(img) = val.get("image_usage").and_then(Value::as_object) {
            usage.images_count = json_u64(img, &["total_count", "active_count"]);
            usage.images_bytes = json_u64(img, &["total_size"]);
            usage.images_reclaimable_bytes = json_u64(img, &["reclaimable"]);
        }
        if let Some(ctr) = val.get("container_usage").and_then(Value::as_object) {
            usage.containers_count = json_u64(ctr, &["total_count", "active_count"]);
            usage.containers_bytes = json_u64(ctr, &["total_size"]);
        }
        if let Some(vol) = val.get("volume_usage").and_then(Value::as_object) {
            usage.volumes_count = json_u64(vol, &["total_count", "active_count"]);
            usage.volumes_bytes = json_u64(vol, &["total_size"]);
            usage.volumes_reclaimable_bytes = json_u64(vol, &["reclaimable"]);
        }
        if let Some(bc) = val.get("build_cache_usage").and_then(Value::as_object) {
            usage.build_cache_bytes = json_u64(bc, &["total_size"]);
            usage.build_cache_reclaimable_bytes = json_u64(bc, &["reclaimable"]);
        }
    }

    usage
}

fn json_u64(obj: &Map<String, Value>, keys: &[&str]) -> u64 {
    for key in keys {
        if let Some(v) = obj.get(*key) {
            if let Some(n) = v.as_u64() {
                return n;
            }
            if let Some(i) = v.as_i64() {
                if i >= 0 {
                    return i as u64;
                }
            }
        }
    }
    0
}

pub async fn collect_resource_settings(client: Option<&Docker>) -> DockerResourceSettings {
    let mut engine_available = false;
    let mut server_version = String::new();
    let mut docker_root_dir = String::new();
    let mut operating_system = String::new();
    let mut active_cpus = 0_u32;
    let mut active_memory_mb = 0_u64;
    let mut disk_usage = None;

    if let Some(docker) = client {
        engine_available = true;
        if let Ok(info) = docker.info().await {
            server_version = info.server_version.unwrap_or_default();
            docker_root_dir = info.docker_root_dir.unwrap_or_default();
            operating_system = info.operating_system.unwrap_or_default();
            active_cpus = info.ncpu.and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
            active_memory_mb = info
                .mem_total
                .map(|b| u64::try_from(b.max(0)).unwrap_or(0) / (1024 * 1024))
                .unwrap_or(0);
        }
        let mut usage = if let Ok(df) = docker.df(None).await {
            map_disk_usage(df)
        } else {
            DockerDiskUsage::default()
        };

        // Older Docker daemons (e.g. Engine 28 / API 1.48) return arrays instead of 1.52 summary objects;
        // populate image & volume totals via standard list APIs when summary counts are 0.
        if usage.images_count == 0 {
            let opts = ListImagesOptionsBuilder::default().all(false).build();
            if let Ok(imgs) = docker.list_images(Some(opts)).await {
                usage.images_count = imgs.len() as u64;
                for img in imgs {
                    let size = u64::try_from(img.size.max(0)).unwrap_or(0);
                    usage.images_bytes = usage.images_bytes.saturating_add(size);
                    if img.containers <= 0 {
                        usage.images_reclaimable_bytes =
                            usage.images_reclaimable_bytes.saturating_add(size);
                    }
                }
            }
        }
        if usage.volumes_count == 0 {
            let vopts = ListVolumesOptionsBuilder::default().build();
            if let Ok(vols) = docker.list_volumes(Some(vopts)).await {
                if let Some(list) = vols.volumes {
                    usage.volumes_count = list.len() as u64;
                    for vol in list {
                        if let Some(u) = vol.usage_data {
                            let size = u64::try_from(u.size.max(0)).unwrap_or(0);
                            usage.volumes_bytes = usage.volumes_bytes.saturating_add(size);
                            if u.ref_count <= 0 {
                                usage.volumes_reclaimable_bytes =
                                    usage.volumes_reclaimable_bytes.saturating_add(size);
                            }
                        }
                    }
                }
            }
        }
        disk_usage = Some(usage);
    }

    let os_clone = operating_system.clone();
    let local_settings = tokio::task::spawn_blocking(move || {
        collect_local_host_and_vm_settings(
            &os_clone,
            active_cpus,
            active_memory_mb,
            engine_available,
            server_version,
            docker_root_dir,
            disk_usage,
        )
    })
    .await;

    match local_settings {
        Ok(settings) => settings,
        Err(_) => DockerResourceSettings {
            engine_available,
            active_cpus,
            active_memory_mb,
            ..DockerResourceSettings::default()
        },
    }
}

fn collect_local_host_and_vm_settings(
    operating_system: &str,
    active_cpus: u32,
    active_memory_mb: u64,
    engine_available: bool,
    server_version: String,
    docker_root_dir: String,
    disk_usage: Option<DockerDiskUsage>,
) -> DockerResourceSettings {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let (host_cpus, host_memory_mb) = read_host_hardware();

    let runtime = detect_runtime_kind(home.as_deref(), operating_system);
    let fallback_cpus = if active_cpus > 0 {
        active_cpus
    } else {
        (host_cpus / 2).max(2)
    };
    let fallback_mem = if active_memory_mb > 0 {
        // Docker VM kernel reports slightly less than allocated MiB; round to nearest 256 MiB.
        ((active_memory_mb + 128) / 256) * 256
    } else {
        (host_memory_mb / 2).max(2048)
    };

    let (
        cpus,
        memory_mb,
        swap_mb,
        disk_size_mb,
        colima_home,
        data_folder,
        use_resource_saver,
        resource_saver_timeout_minutes,
        vm_settings_writable,
        vm_settings_status,
        daemon,
    ) = if runtime == DockerRuntimeKind::Colima {
        collect_colima_resource_fields(home.as_deref(), fallback_cpus, fallback_mem)
    } else {
        let active_disk_folder = detect_active_disk_folder(home.as_deref());
        let daemon = read_daemon_settings(home.as_deref());
        match probe_docker_desktop_settings(home.as_deref(), fallback_cpus, fallback_mem) {
            DesktopSettingsProbe::Loaded { path, config, .. } => (
                config.cpus,
                config.memory_mb,
                config.swap_mb,
                config.disk_size_mb,
                String::new(),
                if config.data_folder.is_empty() {
                    active_disk_folder
                } else {
                    config.data_folder
                },
                config.use_resource_saver,
                config.resource_saver_timeout_minutes,
                true,
                format!("Loaded from {}", path.display()),
                daemon,
            ),
            DesktopSettingsProbe::PermissionDenied { path } => (
                fallback_cpus,
                fallback_mem,
                1024,
                65_536,
                String::new(),
                active_disk_folder,
                true,
                5,
                false,
                format!(
                    "macOS blocked access to {}. Click 'Authorize Folder' or edit in Docker Desktop.",
                    path.display()
                ),
                daemon,
            ),
            DesktopSettingsProbe::Unavailable { reason } => (
                fallback_cpus,
                fallback_mem,
                1024,
                65_536,
                String::new(),
                active_disk_folder,
                true,
                5,
                false,
                reason,
                daemon,
            ),
        }
    };

    DockerResourceSettings {
        runtime,
        engine_available,
        server_version,
        docker_root_dir,
        host_cpus,
        host_memory_mb,
        active_cpus,
        active_memory_mb,
        cpus,
        memory_mb,
        swap_mb,
        disk_size_mb,
        colima_home,
        data_folder,
        use_resource_saver,
        resource_saver_timeout_minutes,
        vm_settings_writable,
        vm_settings_status,
        daemon,
        disk_usage,
    }
}

/// Detects the active Docker Desktop `dataFolder` by inspecting `com.docker.virtualization --disk`
/// arguments, falling back to Docker Desktop's default VM data directory.
pub fn detect_active_disk_folder(home: Option<&Path>) -> String {
    if let Ok(out) = Command::new("ps").args(["-ax", "-o", "args="]).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if !line.contains("com.docker.virtualization") {
                continue;
            }
            if let Some(folder) = parse_disk_arg_to_data_folder(line) {
                return folder;
            }
        }
    }

    home.map(|h| {
        h.join("Library")
            .join("Containers")
            .join("com.docker.docker")
            .join("Data")
            .join("vms")
            .join("0")
            .join("data")
            .display()
            .to_string()
    })
    .unwrap_or_default()
}

/// Extracts the parent `dataFolder` from a `com.docker.virtualization ... --disk <path>/Docker.raw` command line.
pub fn parse_disk_arg_to_data_folder(cmd_line: &str) -> Option<String> {
    let (_, after) = cmd_line.split_once(" --disk ")?;
    let raw_end = after.find(" --").unwrap_or(after.len());
    let disk_path_str = after[..raw_end].trim();
    if disk_path_str.is_empty() {
        return None;
    }
    let disk_path = Path::new(disk_path_str);
    let parent = disk_path.parent()?;
    if parent.file_name().and_then(|n| n.to_str()) == Some("DockerDesktop") {
        parent.parent().map(|p| p.display().to_string())
    } else {
        Some(parent.display().to_string())
    }
}

pub(crate) fn expand_tilde_path(raw: &str, home: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

pub(crate) fn validate_destination_folder(dest: &Path) -> DomainResult<()> {
    if !dest.is_absolute() {
        return Err(DomainError::Docker(format!(
            "disk image location must be an absolute path: {}",
            dest.display()
        )));
    }
    // Guard against creating a phantom directory inside /Volumes when an external SSD is unplugged.
    if let Ok(rel) = dest.strip_prefix("/Volumes") {
        if let Some(vol_name) = rel.components().next() {
            let mount_point = Path::new("/Volumes").join(vol_name);
            if !mount_point.exists() {
                return Err(DomainError::Docker(format!(
                    "external volume '{}' is not mounted",
                    mount_point.display()
                )));
            }
        }
    }
    std::fs::create_dir_all(dest).map_err(|err| {
        DomainError::Docker(format!(
            "failed to prepare disk folder {}: {err}",
            dest.display()
        ))
    })?;
    Ok(())
}

/// Moves a potentially huge sparse virtual disk (`Docker.raw` or Colima `datadisk`) safely across
/// filesystems using native `SEEK_DATA`/`SEEK_HOLE` extent skipping so multi-100 GiB sparse files
/// only read and copy their actual allocated bytes (e.g. ~3 GB instead of 100 GB).
pub fn move_sparse_file_safely(src: &Path, dst: &Path) -> DomainResult<()> {
    if std::fs::rename(src, dst).is_ok() {
        return Ok(());
    }

    let file_name = dst.file_name().and_then(|n| n.to_str()).unwrap_or("disk");
    static SPARSE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SPARSE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_dest = dst.with_file_name(format!(
        ".{file_name}.runline.{}.{nanos}.{seq}.tmp",
        std::process::id()
    ));

    let expected_len = std::fs::metadata(src)
        .map_err(|err| DomainError::Docker(format!("failed to stat {}: {err}", src.display())))?
        .len();

    if let Err(err) = copy_sparse_file_fast(src, &tmp_dest, expected_len) {
        let _ = std::fs::remove_file(&tmp_dest);
        return Err(err);
    }

    let actual_len = std::fs::metadata(&tmp_dest).map(|m| m.len()).unwrap_or(0);
    if actual_len != expected_len {
        let _ = std::fs::remove_file(&tmp_dest);
        return Err(DomainError::Docker(
            "sparse-copied disk image size mismatch; aborted relocation safely".to_string(),
        ));
    }

    std::fs::rename(&tmp_dest, dst).map_err(|err| {
        let _ = std::fs::remove_file(&tmp_dest);
        DomainError::Docker(format!("failed finalizing {}: {err}", dst.display()))
    })?;

    let _ = std::fs::remove_file(src);
    Ok(())
}

pub(crate) fn copy_sparse_file_fast(src: &Path, dst: &Path, expected_len: u64) -> DomainResult<()> {
    let mut src_file = File::open(src)
        .map_err(|err| DomainError::Docker(format!("failed opening {}: {err}", src.display())))?;
    let mut dst_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|err| DomainError::Docker(format!("failed creating {}: {err}", dst.display())))?;

    // Pre-size destination so unallocated holes remain sparse without writing zero blocks.
    dst_file
        .set_len(expected_len)
        .map_err(|err| DomainError::Docker(format!("failed sizing {}: {err}", dst.display())))?;

    if expected_len == 0 {
        return Ok(());
    }

    const BUF_SIZE: usize = 4 * 1024 * 1024;
    let mut buf = vec![0u8; BUF_SIZE];

    #[cfg(unix)]
    {
        match copy_using_seek_data(&mut src_file, &mut dst_file, expected_len, &mut buf) {
            Ok(true) => {
                dst_file.flush().map_err(|err| {
                    DomainError::Docker(format!("failed flushing {}: {err}", dst.display()))
                })?;
                return Ok(());
            }
            Ok(false) => {
                // Filesystem does not support SEEK_DATA/SEEK_HOLE; fall back to zero-skipping chunk copy.
                src_file.seek(SeekFrom::Start(0)).map_err(|err| {
                    DomainError::Docker(format!("seek reset failed on {}: {err}", src.display()))
                })?;
            }
            Err(err) => return Err(err),
        }
    }

    copy_skipping_zero_chunks(&mut src_file, &mut dst_file, expected_len, &mut buf)?;
    dst_file
        .flush()
        .map_err(|err| DomainError::Docker(format!("failed flushing {}: {err}", dst.display())))?;
    Ok(())
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn lseek_whence(file: &File, offset: i64, whence: libc::c_int) -> std::io::Result<i64> {
    use std::os::fd::AsRawFd;
    let rc = unsafe { libc::lseek(file.as_raw_fd(), offset as libc::off_t, whence) };
    if rc < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(rc as i64)
    }
}

#[cfg(unix)]
fn copy_using_seek_data(
    src: &mut File,
    dst: &mut File,
    expected_len: u64,
    buf: &mut [u8],
) -> DomainResult<bool> {
    let mut offset: u64 = 0;

    while offset < expected_len {
        let data_start = match lseek_whence(src, offset as i64, libc::SEEK_DATA) {
            Ok(pos) => (pos as u64).min(expected_len),
            Err(err) if err.raw_os_error() == Some(libc::ENXIO) => {
                // No further allocated data extents before EOF; remaining range is sparse hole.
                break;
            }
            Err(err)
                if matches!(
                    err.raw_os_error(),
                    Some(libc::EINVAL) | Some(libc::ENOTSUP) | Some(libc::EOPNOTSUPP)
                ) =>
            {
                return Ok(false);
            }
            Err(err) => {
                return Err(DomainError::Docker(format!(
                    "SEEK_DATA failed during sparse copy: {err}"
                )));
            }
        };

        if data_start >= expected_len {
            break;
        }

        let hole_start = match lseek_whence(src, data_start as i64, libc::SEEK_HOLE) {
            Ok(pos) => (pos as u64).min(expected_len),
            Err(err) if err.raw_os_error() == Some(libc::ENXIO) => expected_len,
            Err(_) => return Ok(false),
        };

        if hole_start <= data_start {
            offset = data_start.saturating_add(1);
            continue;
        }

        src.seek(SeekFrom::Start(data_start))
            .map_err(|err| DomainError::Docker(format!("source seek failed: {err}")))?;
        dst.seek(SeekFrom::Start(data_start))
            .map_err(|err| DomainError::Docker(format!("destination seek failed: {err}")))?;

        let mut remaining = hole_start - data_start;
        while remaining > 0 {
            let chunk_len = (remaining as usize).min(buf.len());
            let read_n = src
                .read(&mut buf[..chunk_len])
                .map_err(|err| DomainError::Docker(format!("sparse read failed: {err}")))?;
            if read_n == 0 {
                break;
            }
            dst.write_all(&buf[..read_n])
                .map_err(|err| DomainError::Docker(format!("sparse write failed: {err}")))?;
            remaining = remaining.saturating_sub(read_n as u64);
        }

        offset = hole_start;
    }

    Ok(true)
}

fn copy_skipping_zero_chunks(
    src: &mut File,
    dst: &mut File,
    expected_len: u64,
    buf: &mut [u8],
) -> DomainResult<()> {
    let mut offset: u64 = 0;
    while offset < expected_len {
        let read_n = src
            .read(buf)
            .map_err(|err| DomainError::Docker(format!("chunk read failed: {err}")))?;
        if read_n == 0 {
            break;
        }
        let slice = &buf[..read_n];
        if !slice.iter().all(|&b| b == 0) {
            dst.seek(SeekFrom::Start(offset))
                .map_err(|err| DomainError::Docker(format!("chunk seek failed: {err}")))?;
            dst.write_all(slice)
                .map_err(|err| DomainError::Docker(format!("chunk write failed: {err}")))?;
        }
        offset = offset.saturating_add(read_n as u64);
    }
    Ok(())
}

fn collect_colima_resource_fields(
    home: Option<&Path>,
    fallback_cpus: u32,
    fallback_mem: u64,
) -> (
    u32,
    u64,
    u64,
    u64,
    String,
    String,
    bool,
    u32,
    bool,
    String,
    DockerDaemonSettings,
) {
    let Some(home_dir) = home else {
        return (
            fallback_cpus,
            fallback_mem,
            0,
            61_440,
            String::new(),
            String::new(),
            false,
            0,
            false,
            "HOME directory not set".to_string(),
            DockerDaemonSettings::default(),
        );
    };

    let colima_home = colima::resolve_colima_home(home_dir);
    let colima_home_str = colima_home.display().to_string();
    let profile = colima::resolve_colima_profile(home_dir);
    let yaml_path = colima::colima_yaml_path(&colima_home, &profile);
    let disk_folder = colima::detect_colima_disk_folder(&colima_home, &profile);

    match std::fs::read_to_string(&yaml_path) {
        Ok(raw) => {
            let (vm, daemon) = colima::parse_colima_yaml(&raw, fallback_cpus, fallback_mem);
            (
                vm.cpus,
                vm.memory_mb,
                0,
                vm.disk_size_mb,
                colima_home_str,
                disk_folder,
                false,
                0,
                true,
                format!("Loaded Colima ({profile}) from {}", yaml_path.display()),
                daemon,
            )
        }
        Err(_) => (
            fallback_cpus,
            fallback_mem,
            0,
            61_440,
            colima_home_str,
            disk_folder,
            false,
            0,
            true,
            format!(
                "Colima config will be initialized at {}",
                yaml_path.display()
            ),
            DockerDaemonSettings::default(),
        ),
    }
}

fn find_existing_disk_raw(folder: &Path) -> Option<PathBuf> {
    let nested = folder.join("DockerDesktop").join("Docker.raw");
    if nested.exists() {
        return Some(nested);
    }
    let direct = folder.join("Docker.raw");
    if direct.exists() {
        return Some(direct);
    }
    None
}

fn relocate_docker_raw(old_folder: &Path, new_folder: &Path) -> DomainResult<()> {
    if old_folder == new_folder {
        return Ok(());
    }
    // Preserve existing disk image at target if user is switching back to an existing drive folder.
    if find_existing_disk_raw(new_folder).is_some() {
        return Ok(());
    }
    let Some(src_raw) = find_existing_disk_raw(old_folder) else {
        return Ok(());
    };

    let dest_dir = new_folder.join("DockerDesktop");
    std::fs::create_dir_all(&dest_dir).map_err(|err| {
        DomainError::Docker(format!("failed to create {}: {err}", dest_dir.display()))
    })?;
    let dest_raw = dest_dir.join("Docker.raw");
    move_sparse_file_safely(&src_raw, &dest_raw)
}

fn apply_colima_settings_to_disk(home: &Path, update: &DockerResourceUpdate) -> DomainResult<()> {
    let current_colima_home = colima::resolve_colima_home(home);
    let profile = colima::resolve_colima_profile(home);

    let requested_colima_home = update.colima_home.trim();
    let target_colima_home = if requested_colima_home.is_empty() {
        current_colima_home.clone()
    } else {
        let expanded = expand_tilde_path(requested_colima_home, home);
        validate_destination_folder(&expanded)?;
        expanded
    };
    let colima_home_changed = target_colima_home != current_colima_home;

    if colima_home_changed
        && (target_colima_home.starts_with(&current_colima_home)
            || current_colima_home.starts_with(&target_colima_home))
    {
        return Err(DomainError::Docker(format!(
            "cannot move Colima home between overlapping directories ({} -> {})",
            current_colima_home.display(),
            target_colima_home.display()
        )));
    }

    let old_yaml_path = colima::colima_yaml_path(&current_colima_home, &profile);
    let old_yaml_exists = old_yaml_path.exists();
    let target_has_existing = colima::colima_home_has_instance(&target_colima_home, &profile);

    let target_folder = update.data_folder.trim();
    let new_folder_opt =
        if !colima_home_changed && update.update_vm_settings && !target_folder.is_empty() {
            let expanded = expand_tilde_path(target_folder, home);
            validate_destination_folder(&expanded)?;
            Some(expanded)
        } else {
            None
        };

    let mut effective_update = update.clone();
    let yaml_path = colima::colima_yaml_path(&target_colima_home, &profile);
    let mut should_write_yaml = true;

    if colima_home_changed && target_has_existing {
        let existing_target_raw = std::fs::read_to_string(&yaml_path).unwrap_or_default();
        if !old_yaml_exists {
            // Switching from an uninitialized home to an existing Colima home:
            // preserve the destination's colima.yaml VM settings unless daemon settings changed.
            if !update.update_daemon_settings {
                should_write_yaml = false;
            } else {
                effective_update.update_vm_settings = false;
            }
        } else if !existing_target_raw.trim().is_empty() {
            let (target_vm, _) = colima::parse_colima_yaml(
                &existing_target_raw,
                effective_update.cpus.max(1),
                effective_update.memory_mb.max(1024),
            );
            if effective_update.disk_size_mb < target_vm.disk_size_mb {
                effective_update.disk_size_mb = target_vm.disk_size_mb;
            }
        }
    }

    // Pre-validate YAML merge before stopping Colima when editing an existing yaml in place.
    let prevalidated_yaml = if should_write_yaml && (!colima_home_changed || target_has_existing) {
        let existing_raw = std::fs::read_to_string(&yaml_path).unwrap_or_default();
        Some(colima::merge_colima_yaml(&existing_raw, &effective_update)?)
    } else {
        None
    };

    let mut stopped_for_apply = false;
    if update.restart_after_save || colima_home_changed {
        let _ = colima::control_colima_cli(&current_colima_home, &profile, ContainerAction::Stop);
        stopped_for_apply = true;
    }

    if colima_home_changed {
        if !target_has_existing
            && update.move_disk_image
            && colima::colima_home_has_instance(&current_colima_home, &profile)
        {
            if let Err(err) =
                colima::relocate_colima_home(&current_colima_home, &target_colima_home)
            {
                if stopped_for_apply {
                    let _ = colima::control_colima_cli(
                        &current_colima_home,
                        &profile,
                        ContainerAction::Start,
                    );
                }
                return Err(err);
            }
        }
        colima::save_colima_home_preference(home, &target_colima_home)?;
    }

    if !colima_home_changed && update.update_vm_settings && update.move_disk_image {
        if let Some(ref new_folder) = new_folder_opt {
            if let Err(err) =
                colima::relocate_colima_datadisk(&target_colima_home, &profile, new_folder)
            {
                if stopped_for_apply {
                    let _ = colima::control_colima_cli(
                        &target_colima_home,
                        &profile,
                        ContainerAction::Start,
                    );
                }
                return Err(err);
            }
        }
    }

    if should_write_yaml {
        let merged_yaml = match prevalidated_yaml {
            Some(yaml) => yaml,
            None => {
                let existing_raw = std::fs::read_to_string(&yaml_path).unwrap_or_default();
                colima::merge_colima_yaml(&existing_raw, &effective_update)?
            }
        };

        if let Some(parent) = yaml_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                DomainError::Docker(format!("failed to create {}: {err}", parent.display()))
            })?;
        }
        if let Err(err) = std::fs::write(&yaml_path, merged_yaml) {
            if stopped_for_apply {
                let _ = colima::control_colima_cli(
                    &target_colima_home,
                    &profile,
                    ContainerAction::Start,
                );
            }
            return Err(DomainError::Docker(format!(
                "failed to write {}: {err}",
                yaml_path.display()
            )));
        }
    }

    if update.restart_after_save {
        colima::control_colima_cli(&target_colima_home, &profile, ContainerAction::Start)?;
    } else if colima_home_changed {
        colima::sync_colima_docker_context(&target_colima_home, &profile);
    }

    Ok(())
}

pub fn apply_resource_settings_to_disk(update: &DockerResourceUpdate) -> DomainResult<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| DomainError::Docker("HOME environment variable unavailable".to_string()))?;

    if detect_runtime_kind(Some(&home), "") == DockerRuntimeKind::Colima {
        return apply_colima_settings_to_disk(&home, update);
    }

    let mut normalized_update = update.clone();

    if update.update_vm_settings {
        let probe = probe_docker_desktop_settings(
            Some(&home),
            update.cpus.max(1),
            update.memory_mb.max(1024),
        );
        match probe {
            DesktopSettingsProbe::Loaded {
                path, raw, config, ..
            } => {
                let target_folder_str = update.data_folder.trim();
                let new_folder_opt = if !target_folder_str.is_empty() {
                    let expanded = expand_tilde_path(target_folder_str, &home);
                    validate_destination_folder(&expanded)?;
                    normalized_update.data_folder = expanded.display().to_string();
                    Some(expanded)
                } else {
                    None
                };

                let old_folder_str = if config.data_folder.is_empty() {
                    detect_active_disk_folder(Some(&home))
                } else {
                    config.data_folder.clone()
                };

                // Stop Docker Desktop BEFORE rewriting settings-store.json / moving Docker.raw when restarting,
                // so shutting down does not overwrite our edits or lock the virtual disk file.
                let mut stopped_for_apply = false;
                if update.restart_after_save {
                    let _ = control_docker_desktop_cli(ContainerAction::Stop);
                    stopped_for_apply = true;
                }

                if update.move_disk_image {
                    if let Some(ref new_folder) = new_folder_opt {
                        if !old_folder_str.is_empty() {
                            let old_folder = PathBuf::from(&old_folder_str);
                            if let Err(err) = relocate_docker_raw(&old_folder, new_folder) {
                                if stopped_for_apply {
                                    let _ = control_docker_desktop_cli(ContainerAction::Start);
                                }
                                return Err(err);
                            }
                        }
                    }
                }

                let merged = merge_docker_desktop_settings_json(&raw, &normalized_update)?;
                if let Err(err) = std::fs::write(&path, merged) {
                    if stopped_for_apply {
                        let _ = control_docker_desktop_cli(ContainerAction::Start);
                    }
                    return Err(DomainError::Docker(format!(
                        "failed to write {}: {err}",
                        path.display()
                    )));
                }
            }
            DesktopSettingsProbe::PermissionDenied { path } => {
                return Err(DomainError::Docker(format!(
                    "macOS denied write access to {}. Authorize the Docker settings folder first.",
                    path.display()
                )));
            }
            DesktopSettingsProbe::Unavailable { reason } => {
                return Err(DomainError::Docker(format!(
                    "cannot update VM settings: {reason}"
                )));
            }
        }
    }

    if update.update_daemon_settings {
        let docker_dir = home.join(".docker");
        std::fs::create_dir_all(&docker_dir)
            .map_err(|err| DomainError::Docker(format!("failed to create ~/.docker: {err}")))?;
        let daemon_path = docker_dir.join("daemon.json");
        let existing = std::fs::read_to_string(&daemon_path).unwrap_or_default();
        let merged = merge_daemon_json(&existing, &update.daemon)?;
        std::fs::write(&daemon_path, merged).map_err(|err| {
            DomainError::Docker(format!("failed to write {}: {err}", daemon_path.display()))
        })?;
    }

    if update.restart_after_save {
        if update.update_vm_settings {
            control_docker_desktop_cli(ContainerAction::Start)?;
        } else {
            control_docker_desktop_cli(ContainerAction::Restart)?;
        }
    }

    Ok(())
}

pub async fn update_container_resource_limits(
    client: &Docker,
    container_id: &str,
    cpu_cores: f64,
    memory_mb: u64,
) -> DomainResult<()> {
    // Docker expects NanoCPUs in units of 1e-9 CPUs; 0 resets to unlimited.
    let nano_cpus = if cpu_cores > 0.0 {
        Some((cpu_cores * 1_000_000_000.0).round() as i64)
    } else {
        Some(0)
    };

    // Docker expects memory & memory_swap in bytes; 0 resets memory limit to unlimited,
    // and memory_swap = -1 allows unlimited swap when bounded, or 0 when memory is reset.
    let (memory, memory_swap) = if memory_mb > 0 {
        let bytes = i64::try_from(memory_mb.saturating_mul(1024 * 1024))
            .map_err(|_| DomainError::Docker("memory limit exceeds i64 range".to_string()))?;
        (Some(bytes), Some(bytes.saturating_mul(2)))
    } else {
        (Some(0), Some(0))
    };

    let body = ContainerUpdateBody {
        nano_cpus,
        memory,
        memory_swap,
        ..Default::default()
    };

    client
        .update_container(container_id, body)
        .await
        .map_err(|err| {
            DomainError::Docker(format!(
                "failed to update resource limits for {container_id}: {err}"
            ))
        })?;

    Ok(())
}

pub async fn prune_docker_build_cache(client: &Docker) -> DomainResult<u64> {
    let opts = PruneBuildOptionsBuilder::default().all(true).build();
    let res = client
        .prune_build(Some(opts))
        .await
        .map_err(|err| DomainError::Docker(format!("prune_build_cache failed: {err}")))?;
    Ok(u64::try_from(res.space_reclaimed.unwrap_or(0).max(0)).unwrap_or(0))
}

pub(crate) fn enriched_path_env() -> String {
    let base = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
    match std::env::var("PATH") {
        Ok(existing) if !existing.is_empty() => format!("{base}:{existing}"),
        _ => base.to_string(),
    }
}

pub(crate) fn find_docker_cli() -> &'static str {
    let bundled = "/Applications/Docker.app/Contents/Resources/bin/docker";
    if Path::new(bundled).exists() {
        bundled
    } else if Path::new("/opt/homebrew/bin/docker").exists() {
        "/opt/homebrew/bin/docker"
    } else if Path::new("/usr/local/bin/docker").exists() {
        "/usr/local/bin/docker"
    } else {
        "docker"
    }
}

pub fn control_docker_desktop_cli(action: ContainerAction) -> DomainResult<()> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if detect_runtime_kind(home.as_deref(), "") == DockerRuntimeKind::Colima {
        let home_dir = home
            .as_deref()
            .ok_or_else(|| DomainError::Docker("HOME environment variable unavailable".into()))?;
        let colima_home = colima::resolve_colima_home(home_dir);
        let profile = colima::resolve_colima_profile(home_dir);
        return colima::control_colima_cli(&colima_home, &profile, action);
    }

    let subcmd = match action {
        ContainerAction::Start => "start",
        ContainerAction::Stop => "stop",
        ContainerAction::Restart => "restart",
        other => {
            return Err(DomainError::Docker(format!(
                "unsupported Docker Desktop action: {other:?}"
            )));
        }
    };

    let docker_bin = find_docker_cli();
    let output = Command::new(docker_bin)
        .env("PATH", enriched_path_env())
        .args(["desktop", subcmd])
        .output();

    match output {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            // Fallback via standard macOS Docker.app launch/quit if CLI plugin is absent or stopped.
            match action {
                ContainerAction::Start => {
                    let status = Command::new("open")
                        .args(["-a", "Docker"])
                        .status()
                        .map_err(|e| DomainError::Docker(format!("open -a Docker failed: {e}")))?;
                    if status.success() {
                        Ok(())
                    } else {
                        Err(DomainError::Docker(format!(
                            "docker desktop {subcmd} failed: {stderr}"
                        )))
                    }
                }
                ContainerAction::Stop => {
                    let status = Command::new("osascript")
                        .args(["-e", "quit app \"Docker\""])
                        .status()
                        .map_err(|e| DomainError::Docker(format!("quit Docker failed: {e}")))?;
                    if status.success() {
                        Ok(())
                    } else {
                        Err(DomainError::Docker(format!(
                            "docker desktop {subcmd} failed: {stderr}"
                        )))
                    }
                }
                ContainerAction::Restart => {
                    let _ = Command::new("osascript")
                        .args(["-e", "quit app \"Docker\""])
                        .status();
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let status = Command::new("open")
                        .args(["-a", "Docker"])
                        .status()
                        .map_err(|e| DomainError::Docker(format!("reopen Docker failed: {e}")))?;
                    if status.success() {
                        Ok(())
                    } else {
                        Err(DomainError::Docker(format!(
                            "docker desktop {subcmd} failed: {stderr}"
                        )))
                    }
                }
                _ => Err(DomainError::Docker(format!(
                    "docker desktop {subcmd} failed: {stderr}"
                ))),
            }
        }
        Err(err) => Err(DomainError::Docker(format!(
            "failed to invoke docker desktop {subcmd}: {err}"
        ))),
    }
}
