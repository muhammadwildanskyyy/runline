use serde::{Deserialize, Serialize};

/// Detected Docker runtime backend on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DockerRuntimeKind {
    DockerDesktop,
    Colima,
    OrbStack,
    RancherDesktop,
    #[default]
    Unknown,
}

/// Live Docker Engine disk consumption breakdown from `docker system df`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DockerDiskUsage {
    pub images_bytes: u64,
    pub images_reclaimable_bytes: u64,
    pub images_count: u64,
    pub containers_bytes: u64,
    pub containers_count: u64,
    pub volumes_bytes: u64,
    pub volumes_reclaimable_bytes: u64,
    pub volumes_count: u64,
    pub build_cache_bytes: u64,
    pub build_cache_reclaimable_bytes: u64,
}

/// Editable fields from `~/.docker/daemon.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockerDaemonSettings {
    pub experimental: bool,
    pub builder_gc_enabled: bool,
    pub builder_gc_keep_storage: String,
    pub default_shm_size: String,
}

impl Default for DockerDaemonSettings {
    fn default() -> Self {
        Self {
            experimental: false,
            builder_gc_enabled: true,
            builder_gc_keep_storage: "20GB".to_string(),
            default_shm_size: String::new(),
        }
    }
}

/// Snapshot of host hardware, active Docker VM limits, Docker Desktop resource settings,
/// daemon GC configuration, and live storage usage.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DockerResourceSettings {
    pub runtime: DockerRuntimeKind,
    pub engine_available: bool,
    pub server_version: String,
    pub docker_root_dir: String,
    pub host_cpus: u32,
    pub host_memory_mb: u64,
    pub active_cpus: u32,
    pub active_memory_mb: u64,
    pub cpus: u32,
    pub memory_mb: u64,
    pub swap_mb: u64,
    pub disk_size_mb: u64,
    pub colima_home: String,
    pub data_folder: String,
    pub use_resource_saver: bool,
    pub resource_saver_timeout_minutes: u32,
    pub vm_settings_writable: bool,
    pub vm_settings_status: String,
    pub daemon: DockerDaemonSettings,
    pub disk_usage: Option<DockerDiskUsage>,
}

/// User-submitted Docker Desktop VM & daemon resource changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockerResourceUpdate {
    pub cpus: u32,
    pub memory_mb: u64,
    pub swap_mb: u64,
    pub disk_size_mb: u64,
    pub colima_home: String,
    pub data_folder: String,
    pub move_disk_image: bool,
    pub use_resource_saver: bool,
    pub resource_saver_timeout_minutes: u32,
    pub daemon: DockerDaemonSettings,
    pub update_vm_settings: bool,
    pub update_daemon_settings: bool,
    pub restart_after_save: bool,
}
