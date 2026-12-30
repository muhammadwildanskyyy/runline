use std::path::{Path, PathBuf};
use std::process::Command;

use runline_domain::entities::{ContainerAction, DockerDaemonSettings, DockerResourceUpdate};
use runline_domain::ports::ConfigPort;
use runline_domain::{DomainError, DomainResult};

use crate::config::FsConfigLoader;

use super::settings::{
    enriched_path_env, expand_tilde_path, find_docker_cli, move_sparse_file_safely,
    validate_destination_folder, DockerDesktopVmConfig,
};

/// Loads an explicitly saved `docker.colima_home` override from `~/.config/runline/config.toml`.
pub fn load_saved_colima_home(home: &Path) -> Option<PathBuf> {
    let cfg_path = home.join(".config").join("runline").join("config.toml");
    let loader = FsConfigLoader::with_path(cfg_path);
    let cfg = loader.load_config().ok()?;
    let raw = cfg.docker.colima_home?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(expand_tilde_path(trimmed, home))
}

/// Persists the user's chosen `COLIMA_HOME` into `~/.config/runline/config.toml`.
pub fn save_colima_home_preference(home: &Path, colima_home: &Path) -> DomainResult<()> {
    let cfg_path = home.join(".config").join("runline").join("config.toml");
    let loader = FsConfigLoader::with_path(cfg_path);
    let mut cfg = loader.load_config().unwrap_or_default();
    cfg.docker.colima_home = Some(colima_home.display().to_string());
    loader.save_config(&cfg)
}

/// Extracts `<colima_home>` from a Colima Docker socket path such as
/// `/Volumes/ssd_mini/colima_home/default/docker.sock` or `/Volumes/ssd_mini/colima_home/docker.sock`.
pub fn infer_colima_home_from_socket_path(socket_path: &str, profile: &str) -> Option<PathBuf> {
    let path = Path::new(socket_path.trim());
    if path.file_name().and_then(|n| n.to_str()) != Some("docker.sock") {
        return None;
    }
    let parent = path.parent()?;
    let expected_profile = if profile.is_empty() {
        "default"
    } else {
        profile
    };
    if parent.file_name().and_then(|n| n.to_str()) == Some(expected_profile) {
        return parent.parent().map(Path::to_path_buf);
    }
    if parent.join("_lima").exists() || parent.join(expected_profile).exists() {
        return Some(parent.to_path_buf());
    }
    None
}

/// Extracts `<colima_home>` from a running `limactl hostagent --socket <colima_home>/_lima/...` command line.
pub fn parse_colima_home_from_limactl_cmd(cmd_line: &str) -> Option<PathBuf> {
    if !cmd_line.contains("limactl") || !cmd_line.contains("hostagent") {
        return None;
    }
    let (_, after) = cmd_line.split_once(" --socket ")?;
    let (prefix, _) = after.split_once("/_lima/")?;
    let trimmed = prefix.trim();
    if trimmed.starts_with('/') && !trimmed.is_empty() {
        Some(PathBuf::from(trimmed))
    } else {
        None
    }
}

fn detect_colima_home_from_docker_context(home: &Path) -> Option<PathBuf> {
    let config_path = home.join(".docker").join("config.json");
    let raw = std::fs::read_to_string(config_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let ctx = val.get("currentContext")?.as_str()?.trim();
    let profile = if ctx == "colima" {
        "default"
    } else {
        let rest = ctx.strip_prefix("colima-")?;
        if rest.is_empty() {
            return None;
        }
        rest
    };

    let sock = super::resolve_docker_context_socket(home)?;
    infer_colima_home_from_socket_path(&sock, profile)
}

fn detect_colima_home_from_running_process() -> Option<PathBuf> {
    let out = Command::new("ps")
        .args(["-ax", "-o", "args="])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(found) = parse_colima_home_from_limactl_cmd(line) {
            return Some(found);
        }
    }
    None
}

/// Resolves the active Colima home directory in priority order:
/// 1. Saved Runline preference (`~/.config/runline/config.toml` -> `docker.colima_home`)
/// 2. `$COLIMA_HOME` environment variable
/// 3. Active Colima Docker context socket (`~/.docker/contexts/meta/*/meta.json`)
/// 4. Running `limactl hostagent` process socket path
/// 5. `~/.colima`, `~/.config/colima`, or fallback `~/.colima`
pub fn resolve_colima_home(home: &Path) -> PathBuf {
    if let Some(saved) = load_saved_colima_home(home) {
        return saved;
    }
    if let Ok(env_home) = std::env::var("COLIMA_HOME") {
        let trimmed = env_home.trim();
        if !trimmed.is_empty() {
            return expand_tilde_path(trimmed, home);
        }
    }
    if let Some(from_ctx) = detect_colima_home_from_docker_context(home) {
        return from_ctx;
    }
    if let Some(from_proc) = detect_colima_home_from_running_process() {
        return from_proc;
    }
    let dot_colima = home.join(".colima");
    if dot_colima.exists() {
        return dot_colima;
    }
    let xdg_colima = home.join(".config").join("colima");
    if xdg_colima.exists() {
        return xdg_colima;
    }
    dot_colima
}

pub fn colima_socket_path(colima_home: &Path, profile: &str) -> PathBuf {
    let prof = if profile.is_empty() {
        "default"
    } else {
        profile
    };
    colima_home.join(prof).join("docker.sock")
}

pub fn colima_home_has_instance(colima_home: &Path, profile: &str) -> bool {
    colima_yaml_path(colima_home, profile).exists() || colima_home.join("_lima").exists()
}

/// Resolves the active Colima profile from `~/.docker/config.json` (`colima` -> `default`,
/// `colima-<name>` -> `<name>`), defaulting to `"default"`.
pub fn resolve_colima_profile(home: &Path) -> String {
    let config_path = home.join(".docker").join("config.json");
    if let Ok(raw) = std::fs::read_to_string(config_path) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(ctx) = val
                .get("currentContext")
                .and_then(serde_json::Value::as_str)
            {
                let trimmed = ctx.trim();
                if trimmed == "colima" {
                    return "default".to_string();
                }
                if let Some(profile) = trimmed.strip_prefix("colima-") {
                    if !profile.is_empty() {
                        return profile.to_string();
                    }
                }
            }
        }
    }
    "default".to_string()
}

pub fn colima_lima_instance_name(profile: &str) -> String {
    if profile.is_empty() || profile == "default" {
        "colima".to_string()
    } else {
        format!("colima-{profile}")
    }
}

pub fn colima_yaml_path(colima_home: &Path, profile: &str) -> PathBuf {
    colima_home.join(profile).join("colima.yaml")
}

pub fn colima_default_datadisk_dir(colima_home: &Path, profile: &str) -> PathBuf {
    colima_home
        .join("_lima")
        .join("_disks")
        .join(colima_lima_instance_name(profile))
}

/// Detects the current folder holding Colima's `datadisk` (resolving symlinks if relocated).
pub fn detect_colima_disk_folder(colima_home: &Path, profile: &str) -> String {
    let default_dir = colima_default_datadisk_dir(colima_home, profile);
    let default_disk = default_dir.join("datadisk");
    if let Ok(target) = std::fs::read_link(&default_disk) {
        let resolved = if target.is_absolute() {
            target
        } else {
            default_dir.join(target)
        };
        if let Some(parent) = resolved.parent() {
            return parent.display().to_string();
        }
    }
    default_dir.display().to_string()
}

/// Parses `cpu`, `memory` (GiB), `disk` (GiB), and the `docker:` daemon block from `colima.yaml`.
pub fn parse_colima_yaml(
    raw: &str,
    fallback_cpus: u32,
    fallback_memory_mb: u64,
) -> (DockerDesktopVmConfig, DockerDaemonSettings) {
    let mut cpus = fallback_cpus.max(1);
    let mut memory_mb = fallback_memory_mb.max(1024);
    let mut disk_gb: u64 = 60;
    let mut daemon = DockerDaemonSettings::default();

    let mut in_docker = false;
    let mut in_builder = false;
    let mut in_gc = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();

        if indent == 0 {
            in_docker = false;
            in_builder = false;
            in_gc = false;

            if let Some(val) = strip_yaml_key(trimmed, "cpu") {
                if let Ok(parsed) = val.parse::<u32>() {
                    if parsed > 0 {
                        cpus = parsed;
                    }
                }
            } else if let Some(val) = strip_yaml_key(trimmed, "memory") {
                if let Ok(gib) = val.parse::<f64>() {
                    if gib >= 0.5 {
                        memory_mb = (gib * 1024.0).round() as u64;
                    }
                }
            } else if let Some(val) = strip_yaml_key(trimmed, "disk") {
                if let Ok(gib) = val.parse::<u64>() {
                    if gib >= 4 {
                        disk_gb = gib;
                    }
                }
            } else if let Some(val) = strip_yaml_key(trimmed, "docker") {
                if val.is_empty() {
                    in_docker = true;
                }
            }
            continue;
        }

        if !in_docker {
            continue;
        }

        if indent <= 2 {
            in_builder = false;
            in_gc = false;
            if let Some(val) = strip_yaml_key(trimmed, "experimental") {
                if let Some(b) = parse_yaml_bool(val) {
                    daemon.experimental = b;
                }
            } else if let Some(val) = strip_yaml_key(trimmed, "default-shm-size") {
                daemon.default_shm_size = unquote_yaml_scalar(val);
            } else if strip_yaml_key(trimmed, "builder").is_some() {
                in_builder = true;
            }
        } else if in_builder && indent <= 4 {
            in_gc = false;
            if strip_yaml_key(trimmed, "gc").is_some() {
                in_gc = true;
            }
        } else if in_gc && indent >= 4 {
            if let Some(val) = strip_yaml_key(trimmed, "enabled") {
                if let Some(b) = parse_yaml_bool(val) {
                    daemon.builder_gc_enabled = b;
                }
            } else if let Some(val) = strip_yaml_key(trimmed, "defaultKeepStorage") {
                let keep = unquote_yaml_scalar(val);
                if !keep.is_empty() {
                    daemon.builder_gc_keep_storage = keep;
                }
            }
        }
    }

    let vm = DockerDesktopVmConfig {
        cpus,
        memory_mb,
        swap_mb: 0,
        disk_size_mb: disk_gb.saturating_mul(1024),
        data_folder: String::new(),
        use_resource_saver: false,
        resource_saver_timeout_minutes: 0,
    };
    (vm, daemon)
}

/// Updates `cpu`, `memory`, `disk`, and/or `docker:` in `colima.yaml` while preserving all
/// comments, formatting, and unrelated sections.
pub fn merge_colima_yaml(raw: &str, update: &DockerResourceUpdate) -> DomainResult<String> {
    let (existing_vm, _) = parse_colima_yaml(raw, update.cpus.max(1), update.memory_mb.max(1024));
    let existing_disk_gb = existing_vm.disk_size_mb / 1024;
    let target_disk_gb = (update.disk_size_mb / 1024).max(16);

    if update.update_vm_settings
        && !raw.trim().is_empty()
        && existing_disk_gb > 0
        && target_disk_gb < existing_disk_gb
    {
        return Err(DomainError::Docker(format!(
            "Colima disk size can only be increased (current: {existing_disk_gb} GB)"
        )));
    }

    let mem_str = format_colima_memory_gib(update.memory_mb.max(1024));
    let mut out_lines: Vec<String> = Vec::new();
    let lines: Vec<&str> = raw.lines().collect();

    let mut saw_cpu = false;
    let mut saw_memory = false;
    let mut saw_disk = false;
    let mut saw_docker = false;

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start_matches(' ').len();

        if indent == 0 && !trimmed.is_empty() && !trimmed.starts_with('#') {
            if update.update_vm_settings && strip_yaml_key(trimmed, "cpu").is_some() {
                out_lines.push(format!("cpu: {}", update.cpus.max(1)));
                saw_cpu = true;
                i += 1;
                continue;
            }
            if update.update_vm_settings && strip_yaml_key(trimmed, "memory").is_some() {
                out_lines.push(format!("memory: {mem_str}"));
                saw_memory = true;
                i += 1;
                continue;
            }
            if update.update_vm_settings && strip_yaml_key(trimmed, "disk").is_some() {
                out_lines.push(format!("disk: {target_disk_gb}"));
                saw_disk = true;
                i += 1;
                continue;
            }
            if update.update_daemon_settings && strip_yaml_key(trimmed, "docker").is_some() {
                saw_docker = true;
                // Collect any indented lines under `docker:` so we preserve unrelated keys
                // (e.g. `insecure-registries`, `features`, `registry-mirrors`).
                let mut preserved_block_lines = Vec::new();
                i += 1;
                let mut skipping_managed_subtree = false;
                while i < lines.len() {
                    let sub = lines[i];
                    let sub_trimmed = sub.trim();
                    let sub_indent = sub.len() - sub.trim_start_matches(' ').len();
                    if !sub_trimmed.is_empty() && sub_indent == 0 {
                        break;
                    }
                    if sub_trimmed.is_empty() || sub_trimmed.starts_with('#') {
                        i += 1;
                        continue;
                    }
                    if sub_indent == 2 {
                        let is_managed = strip_yaml_key(sub_trimmed, "experimental").is_some()
                            || strip_yaml_key(sub_trimmed, "default-shm-size").is_some()
                            || strip_yaml_key(sub_trimmed, "builder").is_some();
                        skipping_managed_subtree = is_managed;
                    }
                    if !skipping_managed_subtree {
                        preserved_block_lines.push(sub.to_string());
                    }
                    i += 1;
                }

                emit_colima_docker_block(&mut out_lines, &update.daemon, &preserved_block_lines)?;
                continue;
            }
        }

        out_lines.push(line.to_string());
        i += 1;
    }

    if update.update_vm_settings {
        if !saw_cpu {
            out_lines.push(format!("cpu: {}", update.cpus.max(1)));
        }
        if !saw_memory {
            out_lines.push(format!("memory: {mem_str}"));
        }
        if !saw_disk {
            out_lines.push(format!("disk: {target_disk_gb}"));
        }
    }
    if update.update_daemon_settings && !saw_docker {
        emit_colima_docker_block(&mut out_lines, &update.daemon, &[])?;
    }

    let mut result = out_lines.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    Ok(result)
}

fn validate_docker_size_literal(raw: &str, field: &str) -> DomainResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DomainError::Docker(format!("{field} cannot be empty")));
    }
    if trimmed.len() > 32
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '"' | '\'' | '\\' | '#' | ':' | ' '))
    {
        return Err(DomainError::Docker(format!(
            "invalid {field}: contains disallowed characters"
        )));
    }

    let split_idx = trimmed
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(trimmed.len());
    let (num_part, unit_part) = trimmed.split_at(split_idx);
    if num_part.is_empty()
        || num_part.starts_with('.')
        || num_part.ends_with('.')
        || num_part.matches('.').count() > 1
        || !num_part.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
    {
        return Err(DomainError::Docker(format!(
            "invalid {field}: expected numeric Docker size literal (e.g. \"20GB\", \"64m\")"
        )));
    }

    let valid_unit = matches!(
        unit_part.to_ascii_lowercase().as_str(),
        "" | "b"
            | "k"
            | "kb"
            | "kib"
            | "m"
            | "mb"
            | "mib"
            | "g"
            | "gb"
            | "gib"
            | "t"
            | "tb"
            | "tib"
    );
    if !valid_unit {
        return Err(DomainError::Docker(format!(
            "invalid {field}: unsupported size unit '{unit_part}'"
        )));
    }

    Ok(trimmed.to_string())
}

fn emit_colima_docker_block(
    out_lines: &mut Vec<String>,
    daemon: &DockerDaemonSettings,
    preserved_lines: &[String],
) -> DomainResult<()> {
    let keep = if daemon.builder_gc_keep_storage.trim().is_empty() {
        "20GB".to_string()
    } else {
        validate_docker_size_literal(&daemon.builder_gc_keep_storage, "builder_gc_keep_storage")?
    };
    let shm = daemon.default_shm_size.trim();
    let validated_shm = if shm.is_empty() {
        None
    } else {
        Some(validate_docker_size_literal(shm, "default_shm_size")?)
    };

    out_lines.push("docker:".to_string());
    out_lines.push(format!("  experimental: {}", daemon.experimental));
    out_lines.push("  builder:".to_string());
    out_lines.push("    gc:".to_string());
    out_lines.push(format!("      enabled: {}", daemon.builder_gc_enabled));
    out_lines.push(format!("      defaultKeepStorage: \"{keep}\""));
    if let Some(shm) = validated_shm {
        out_lines.push(format!("  default-shm-size: \"{shm}\""));
    }
    for extra in preserved_lines {
        out_lines.push(extra.clone());
    }
    Ok(())
}

fn format_colima_memory_gib(memory_mb: u64) -> String {
    if memory_mb % 1024 == 0 {
        format!("{}", memory_mb / 1024)
    } else {
        format!("{:.1}", memory_mb as f64 / 1024.0)
    }
}

fn strip_yaml_key<'a>(trimmed_line: &'a str, key: &str) -> Option<&'a str> {
    let rest = trimmed_line.strip_prefix(key)?;
    let after_colon = rest.strip_prefix(':')?;
    let without_comment = after_colon.split('#').next().unwrap_or(after_colon);
    Some(without_comment.trim())
}

fn parse_yaml_bool(val: &str) -> Option<bool> {
    match val.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" => Some(true),
        "false" | "no" => Some(false),
        _ => None,
    }
}

fn unquote_yaml_scalar(val: &str) -> String {
    let trimmed = val.trim();
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

/// Relocates Colima's Lima `datadisk` (preserving sparseness across volumes) and links
/// `~/.colima/_lima/_disks/<instance>/datadisk` cleanly so Colima & Lima continue working seamlessly.
pub fn relocate_colima_datadisk(
    colima_home: &Path,
    profile: &str,
    new_folder: &Path,
) -> DomainResult<()> {
    validate_destination_folder(new_folder)?;
    let default_dir = colima_default_datadisk_dir(colima_home, profile);
    let default_disk = default_dir.join("datadisk");

    let current_is_symlink = std::fs::symlink_metadata(&default_disk)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);

    let current_real = if current_is_symlink {
        match std::fs::read_link(&default_disk) {
            Ok(target) if target.is_absolute() => target,
            Ok(target) => default_dir.join(target),
            Err(_) => default_disk.clone(),
        }
    } else {
        default_disk.clone()
    };

    let target_disk = new_folder.join("datadisk");
    if current_real == target_disk {
        return Ok(());
    }

    // Moving back to default Lima disk directory: restore real file and remove symlink.
    if new_folder == default_dir {
        if current_is_symlink && current_real.exists() {
            std::fs::remove_file(&default_disk).map_err(|err| {
                DomainError::Docker(format!(
                    "failed to remove symlink {}: {err}",
                    default_disk.display()
                ))
            })?;
            move_sparse_file_safely(&current_real, &default_disk)?;
        }
        return Ok(());
    }

    // Moving to a custom folder (e.g. external SSD):
    if target_disk.exists() {
        // Do not overwrite an existing datadisk at destination; preserve old local file as backup.
        if current_is_symlink {
            let _ = std::fs::remove_file(&default_disk);
        } else if default_disk.exists() {
            let backup = default_dir.join("datadisk.runline.bak");
            std::fs::rename(&default_disk, &backup).map_err(|err| {
                DomainError::Docker(format!(
                    "failed backing up {} before switching disk: {err}",
                    default_disk.display()
                ))
            })?;
        }
    } else if current_real.exists() {
        move_sparse_file_safely(&current_real, &target_disk)?;
        if current_is_symlink {
            let _ = std::fs::remove_file(&default_disk);
        }
    } else {
        return Ok(());
    }

    std::fs::create_dir_all(&default_dir).map_err(|err| {
        DomainError::Docker(format!(
            "failed to prepare {}: {err}",
            default_dir.display()
        ))
    })?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target_disk, &default_disk).map_err(|err| {
        DomainError::Docker(format!(
            "failed to link {} -> {}: {err}",
            default_disk.display(),
            target_disk.display()
        ))
    })?;

    Ok(())
}

/// Relocates an entire Colima home directory (preserving sparse virtual disks `disk` and `datadisk`
/// across volumes and skipping ephemeral runtime sockets/locks).
pub fn relocate_colima_home(old_home: &Path, new_home: &Path) -> DomainResult<()> {
    if old_home == new_home {
        return Ok(());
    }
    if new_home.starts_with(old_home) || old_home.starts_with(new_home) {
        return Err(DomainError::Docker(format!(
            "cannot move Colima home between overlapping directories ({} -> {})",
            old_home.display(),
            new_home.display()
        )));
    }
    validate_destination_folder(new_home)?;
    if !old_home.exists() {
        return Ok(());
    }

    move_dir_contents_sparse(old_home, new_home)?;
    let _ = std::fs::remove_dir_all(old_home);
    Ok(())
}

fn is_ephemeral_colima_runtime_file(name: &str) -> bool {
    name.ends_with(".sock")
        || name.ends_with(".pid")
        || name == "in_use_by"
        || name == "boot-session.tmp"
}

fn move_dir_contents_sparse(src_dir: &Path, dst_dir: &Path) -> DomainResult<()> {
    std::fs::create_dir_all(dst_dir).map_err(|err| {
        DomainError::Docker(format!(
            "failed to create directory {}: {err}",
            dst_dir.display()
        ))
    })?;

    let entries = std::fs::read_dir(src_dir).map_err(|err| {
        DomainError::Docker(format!(
            "failed to read directory {}: {err}",
            src_dir.display()
        ))
    })?;

    for entry_res in entries {
        let entry = entry_res.map_err(|err| {
            DomainError::Docker(format!("failed iterating {}: {err}", src_dir.display()))
        })?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if is_ephemeral_colima_runtime_file(&name_str) {
            continue;
        }

        let src_path = entry.path();
        let dst_path = dst_dir.join(&name);
        let meta = std::fs::symlink_metadata(&src_path).map_err(|err| {
            DomainError::Docker(format!("failed inspecting {}: {err}", src_path.display()))
        })?;

        if meta.file_type().is_symlink() {
            if let Ok(target) = std::fs::read_link(&src_path) {
                if dst_path.exists() || std::fs::symlink_metadata(&dst_path).is_ok() {
                    let _ = std::fs::remove_file(&dst_path);
                }
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &dst_path).map_err(|err| {
                    DomainError::Docker(format!(
                        "failed recreating symlink {} -> {}: {err}",
                        dst_path.display(),
                        target.display()
                    ))
                })?;
            }
        } else if meta.is_dir() {
            move_dir_contents_sparse(&src_path, &dst_path)?;
        } else if meta.is_file() {
            if dst_path.exists() {
                continue;
            }
            move_sparse_file_safely(&src_path, &dst_path)?;
        }
    }

    Ok(())
}

/// Ensures the active Docker CLI context (`colima` or `colima-<profile>`) points to
/// `<colima_home>/<profile>/docker.sock`.
pub fn sync_colima_docker_context(colima_home: &Path, profile: &str) {
    let ctx_name = if profile.is_empty() || profile == "default" {
        "colima".to_string()
    } else {
        format!("colima-{profile}")
    };
    let sock = colima_socket_path(colima_home, profile);
    let host_arg = format!("host=unix://{}", sock.display());
    let docker_bin = find_docker_cli();

    let _ = Command::new(docker_bin)
        .env("PATH", enriched_path_env())
        .args(["context", "update", &ctx_name, "--docker", &host_arg])
        .output();
    let _ = Command::new(docker_bin)
        .env("PATH", enriched_path_env())
        .args(["context", "use", &ctx_name])
        .output();
}

pub fn find_colima_cli() -> &'static str {
    if Path::new("/opt/homebrew/bin/colima").exists() {
        "/opt/homebrew/bin/colima"
    } else if Path::new("/usr/local/bin/colima").exists() {
        "/usr/local/bin/colima"
    } else {
        "colima"
    }
}

pub fn control_colima_cli(
    colima_home: &Path,
    profile: &str,
    action: ContainerAction,
) -> DomainResult<()> {
    let subcmd = match action {
        ContainerAction::Start => "start",
        ContainerAction::Stop => "stop",
        ContainerAction::Restart => "restart",
        other => {
            return Err(DomainError::Docker(format!(
                "unsupported Colima action: {other:?}"
            )));
        }
    };

    let colima_bin = find_colima_cli();
    let mut cmd = Command::new(colima_bin);
    cmd.env("PATH", enriched_path_env());
    cmd.env("COLIMA_HOME", colima_home);
    cmd.arg(subcmd);
    if !profile.is_empty() && profile != "default" {
        cmd.args(["--profile", profile]);
    }

    let output = cmd.output().map_err(|err| {
        DomainError::Docker(format!("failed to invoke '{colima_bin} {subcmd}': {err}"))
    })?;

    if output.status.success() {
        if matches!(action, ContainerAction::Start | ContainerAction::Restart) {
            sync_colima_docker_context(colima_home, profile);
        }
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(DomainError::Docker(format!(
            "colima {subcmd} failed: {detail}"
        )))
    }
}
