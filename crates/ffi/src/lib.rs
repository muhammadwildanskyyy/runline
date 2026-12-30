use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use runline_adapters::{
    current_uid, default_socket_path, AppleScriptTerminalLauncher, BollardDockerAdapter,
    CachedSecretStore, FsConfigLoader, Git2ScannerAdapter, GitHubActionsAdapter,
    HttpLocalLlmAdapter, KeyringSecretStore, MacOsLaunchAgentAdapter, MacOsPortScannerAdapter,
    MacOsTelemetryAdapter, PureClipboardDecoder, TcpWireDbProbeAdapter, UnixSocketIpcServer,
};
use runline_domain::entities::{
    ActiveTunnel, AlertEvent, AlertKind, BuildStatus, BuildTimer, CiRepoStatus, CiRunState,
    ComposeStack, Container, ContainerAction, ContainerHealth, ContainerState, DatabaseKind,
    DbHealth, DecodedClip, DecodedKind, DirtyFileEntry, DirtyGitRepo, DockerDaemonSettings,
    DockerDiskUsage, DockerResourceSettings, DockerResourceUpdate, DockerRuntimeKind,
    GitBranchStatus, LlmModel, LlmProvider, MemoryPressureLevel, PortBinding, PortProcess,
    TunnelKind, UnpushedCommitEntry,
};
use runline_domain::ports::{ConfigPort, SecretStorePort};
use runline_domain::{AppSnapshot, StatusLevel};
use runline_service::{init_logging, RunlineService, ServicePorts};
use thiserror::Error;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use tracing_appender::non_blocking::WorkerGuard;

uniffi::setup_scaffolding!();

#[derive(Debug, Error, uniffi::Error)]
pub enum FfiError {
    #[error("failed to initialize Runline core: {reason}")]
    InitFailed { reason: String },
    #[error("Runline operation failed: {reason}")]
    OperationFailed { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStatusLevel {
    Ok,
    Warn,
    Error,
}

impl From<StatusLevel> for FfiStatusLevel {
    fn from(value: StatusLevel) -> Self {
        match value {
            StatusLevel::Ok => Self::Ok,
            StatusLevel::Warn => Self::Warn,
            StatusLevel::Error => Self::Error,
        }
    }
}

impl From<FfiStatusLevel> for StatusLevel {
    fn from(value: FfiStatusLevel) -> Self {
        match value {
            FfiStatusLevel::Ok => Self::Ok,
            FfiStatusLevel::Warn => Self::Warn,
            FfiStatusLevel::Error => Self::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiContainerState {
    Running,
    Paused,
    Restarting,
    Exited,
    Dead,
    Created,
    Unknown,
}

impl From<ContainerState> for FfiContainerState {
    fn from(value: ContainerState) -> Self {
        match value {
            ContainerState::Running => Self::Running,
            ContainerState::Paused => Self::Paused,
            ContainerState::Restarting => Self::Restarting,
            ContainerState::Exited => Self::Exited,
            ContainerState::Dead => Self::Dead,
            ContainerState::Created => Self::Created,
            ContainerState::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiContainerHealth {
    Healthy,
    Unhealthy,
    Starting,
    None,
}

impl From<ContainerHealth> for FfiContainerHealth {
    fn from(value: ContainerHealth) -> Self {
        match value {
            ContainerHealth::Healthy => Self::Healthy,
            ContainerHealth::Unhealthy => Self::Unhealthy,
            ContainerHealth::Starting => Self::Starting,
            ContainerHealth::None => Self::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiContainerAction {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
}

impl From<FfiContainerAction> for ContainerAction {
    fn from(value: FfiContainerAction) -> Self {
        match value {
            FfiContainerAction::Start => Self::Start,
            FfiContainerAction::Stop => Self::Stop,
            FfiContainerAction::Restart => Self::Restart,
            FfiContainerAction::Pause => Self::Pause,
            FfiContainerAction::Unpause => Self::Unpause,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPortBinding {
    pub host_ip: String,
    pub host_port: u16,
    pub container_port: u16,
    pub protocol: String,
}

impl From<PortBinding> for FfiPortBinding {
    fn from(value: PortBinding) -> Self {
        Self {
            host_ip: value.host_ip,
            host_port: value.host_port,
            container_port: value.container_port,
            protocol: value.protocol,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiContainer {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub image: String,
    pub state: FfiContainerState,
    pub health: FfiContainerHealth,
    pub compose_project: Option<String>,
    pub ports: Vec<FfiPortBinding>,
    pub cpu_percent: Option<f64>,
    pub memory_mb: Option<f64>,
    pub memory_limit_mb: Option<f64>,
    pub net_rx_bytes: Option<u64>,
    pub net_tx_bytes: Option<u64>,
    pub block_read_bytes: Option<u64>,
    pub block_write_bytes: Option<u64>,
    pub pids: Option<u64>,
}

impl From<Container> for FfiContainer {
    fn from(value: Container) -> Self {
        let (
            cpu_percent,
            memory_mb,
            memory_limit_mb,
            net_rx_bytes,
            net_tx_bytes,
            block_read_bytes,
            block_write_bytes,
            pids,
        ) = match value.stats {
            Some(s) => (
                Some(s.cpu_percent),
                Some(s.memory_bytes as f64 / (1024.0 * 1024.0)),
                Some(s.memory_limit_bytes as f64 / (1024.0 * 1024.0)),
                Some(s.net_rx_bytes),
                Some(s.net_tx_bytes),
                Some(s.block_read_bytes),
                Some(s.block_write_bytes),
                Some(s.pids),
            ),
            None => (None, None, None, None, None, None, None, None),
        };
        Self {
            id: value.id,
            short_id: value.short_id,
            name: value.name,
            image: value.image,
            state: value.state.into(),
            health: value.health.into(),
            compose_project: value.compose_project,
            ports: value.ports.into_iter().map(Into::into).collect(),
            cpu_percent,
            memory_mb,
            memory_limit_mb,
            net_rx_bytes,
            net_tx_bytes,
            block_read_bytes,
            block_write_bytes,
            pids,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiComposeStack {
    pub project: String,
    pub containers: Vec<FfiContainer>,
}

impl From<ComposeStack> for FfiComposeStack {
    fn from(value: ComposeStack) -> Self {
        Self {
            project: value.project,
            containers: value.containers.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDockerRuntimeKind {
    DockerDesktop,
    Colima,
    OrbStack,
    RancherDesktop,
    Unknown,
}

impl From<DockerRuntimeKind> for FfiDockerRuntimeKind {
    fn from(value: DockerRuntimeKind) -> Self {
        match value {
            DockerRuntimeKind::DockerDesktop => Self::DockerDesktop,
            DockerRuntimeKind::Colima => Self::Colima,
            DockerRuntimeKind::OrbStack => Self::OrbStack,
            DockerRuntimeKind::RancherDesktop => Self::RancherDesktop,
            DockerRuntimeKind::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDockerDiskUsage {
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

impl From<DockerDiskUsage> for FfiDockerDiskUsage {
    fn from(value: DockerDiskUsage) -> Self {
        Self {
            images_bytes: value.images_bytes,
            images_reclaimable_bytes: value.images_reclaimable_bytes,
            images_count: value.images_count,
            containers_bytes: value.containers_bytes,
            containers_count: value.containers_count,
            volumes_bytes: value.volumes_bytes,
            volumes_reclaimable_bytes: value.volumes_reclaimable_bytes,
            volumes_count: value.volumes_count,
            build_cache_bytes: value.build_cache_bytes,
            build_cache_reclaimable_bytes: value.build_cache_reclaimable_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDockerDaemonSettings {
    pub experimental: bool,
    pub builder_gc_enabled: bool,
    pub builder_gc_keep_storage: String,
    pub default_shm_size: String,
}

impl From<DockerDaemonSettings> for FfiDockerDaemonSettings {
    fn from(value: DockerDaemonSettings) -> Self {
        Self {
            experimental: value.experimental,
            builder_gc_enabled: value.builder_gc_enabled,
            builder_gc_keep_storage: value.builder_gc_keep_storage,
            default_shm_size: value.default_shm_size,
        }
    }
}

impl From<FfiDockerDaemonSettings> for DockerDaemonSettings {
    fn from(value: FfiDockerDaemonSettings) -> Self {
        Self {
            experimental: value.experimental,
            builder_gc_enabled: value.builder_gc_enabled,
            builder_gc_keep_storage: value.builder_gc_keep_storage,
            default_shm_size: value.default_shm_size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDockerResourceSettings {
    pub runtime: FfiDockerRuntimeKind,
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
    pub daemon: FfiDockerDaemonSettings,
    pub disk_usage: Option<FfiDockerDiskUsage>,
}

impl From<DockerResourceSettings> for FfiDockerResourceSettings {
    fn from(value: DockerResourceSettings) -> Self {
        Self {
            runtime: value.runtime.into(),
            engine_available: value.engine_available,
            server_version: value.server_version,
            docker_root_dir: value.docker_root_dir,
            host_cpus: value.host_cpus,
            host_memory_mb: value.host_memory_mb,
            active_cpus: value.active_cpus,
            active_memory_mb: value.active_memory_mb,
            cpus: value.cpus,
            memory_mb: value.memory_mb,
            swap_mb: value.swap_mb,
            disk_size_mb: value.disk_size_mb,
            colima_home: value.colima_home,
            data_folder: value.data_folder,
            use_resource_saver: value.use_resource_saver,
            resource_saver_timeout_minutes: value.resource_saver_timeout_minutes,
            vm_settings_writable: value.vm_settings_writable,
            vm_settings_status: value.vm_settings_status,
            daemon: value.daemon.into(),
            disk_usage: value.disk_usage.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDockerResourceUpdate {
    pub cpus: u32,
    pub memory_mb: u64,
    pub swap_mb: u64,
    pub disk_size_mb: u64,
    pub colima_home: String,
    pub data_folder: String,
    pub move_disk_image: bool,
    pub use_resource_saver: bool,
    pub resource_saver_timeout_minutes: u32,
    pub daemon: FfiDockerDaemonSettings,
    pub update_vm_settings: bool,
    pub update_daemon_settings: bool,
    pub restart_after_save: bool,
}

impl From<FfiDockerResourceUpdate> for DockerResourceUpdate {
    fn from(value: FfiDockerResourceUpdate) -> Self {
        Self {
            cpus: value.cpus,
            memory_mb: value.memory_mb,
            swap_mb: value.swap_mb,
            disk_size_mb: value.disk_size_mb,
            colima_home: value.colima_home,
            data_folder: value.data_folder,
            move_disk_image: value.move_disk_image,
            use_resource_saver: value.use_resource_saver,
            resource_saver_timeout_minutes: value.resource_saver_timeout_minutes,
            daemon: value.daemon.into(),
            update_vm_settings: value.update_vm_settings,
            update_daemon_settings: value.update_daemon_settings,
            restart_after_save: value.restart_after_save,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPortProcess {
    pub port: u16,
    pub pid: u32,
    pub process_name: String,
    pub project_folder: Option<String>,
    pub command_line: Option<String>,
}

impl From<PortProcess> for FfiPortProcess {
    fn from(value: PortProcess) -> Self {
        Self {
            port: value.port,
            pid: value.pid,
            process_name: value.process_name,
            project_folder: value.project_folder,
            command_line: value.command_line,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTunnelKind {
    SshLocalForward,
    KubectlPortForward,
    Ngrok,
    Cloudflared,
}

impl From<TunnelKind> for FfiTunnelKind {
    fn from(value: TunnelKind) -> Self {
        match value {
            TunnelKind::SshLocalForward => Self::SshLocalForward,
            TunnelKind::KubectlPortForward => Self::KubectlPortForward,
            TunnelKind::Ngrok => Self::Ngrok,
            TunnelKind::Cloudflared => Self::Cloudflared,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTunnel {
    pub pid: u32,
    pub kind: FfiTunnelKind,
    pub target: String,
    pub local_port: Option<u16>,
}

impl From<ActiveTunnel> for FfiTunnel {
    fn from(value: ActiveTunnel) -> Self {
        Self {
            pid: value.pid,
            kind: value.kind.into(),
            target: value.target,
            local_port: value.local_port,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDatabaseKind {
    Postgres,
    Redis,
    MongoDb,
}

impl From<DatabaseKind> for FfiDatabaseKind {
    fn from(value: DatabaseKind) -> Self {
        match value {
            DatabaseKind::Postgres => Self::Postgres,
            DatabaseKind::Redis => Self::Redis,
            DatabaseKind::MongoDb => Self::MongoDb,
        }
    }
}

impl From<FfiDatabaseKind> for DatabaseKind {
    fn from(value: FfiDatabaseKind) -> Self {
        match value {
            FfiDatabaseKind::Postgres => Self::Postgres,
            FfiDatabaseKind::Redis => Self::Redis,
            FfiDatabaseKind::MongoDb => Self::MongoDb,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDbHealth {
    pub kind: FfiDatabaseKind,
    pub host: String,
    pub port: u16,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub message: Option<String>,
    pub connection_uri: String,
    pub has_saved_uri: bool,
}

impl From<DbHealth> for FfiDbHealth {
    fn from(value: DbHealth) -> Self {
        Self {
            kind: value.kind.into(),
            host: value.host,
            port: value.port,
            reachable: value.reachable,
            latency_ms: value.latency_ms,
            message: value.message,
            connection_uri: value.connection_uri,
            has_saved_uri: value.has_saved_uri,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLlmProvider {
    Ollama,
    LmStudio,
}

impl From<LlmProvider> for FfiLlmProvider {
    fn from(value: LlmProvider) -> Self {
        match value {
            LlmProvider::Ollama => Self::Ollama,
            LlmProvider::LmStudio => Self::LmStudio,
        }
    }
}

impl From<FfiLlmProvider> for LlmProvider {
    fn from(value: FfiLlmProvider) -> Self {
        match value {
            FfiLlmProvider::Ollama => Self::Ollama,
            FfiLlmProvider::LmStudio => Self::LmStudio,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLlmModel {
    pub provider: FfiLlmProvider,
    pub name: String,
    pub size_vram_bytes: Option<u64>,
}

impl From<LlmModel> for FfiLlmModel {
    fn from(value: LlmModel) -> Self {
        Self {
            provider: value.provider.into(),
            name: value.name,
            size_vram_bytes: value.size_vram_bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBuildStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBuildTimer {
    pub id: String,
    pub command: String,
    pub cwd: Option<String>,
    pub elapsed_secs: u64,
    pub status: FfiBuildStatus,
    pub exit_code: Option<i32>,
}

impl From<BuildTimer> for FfiBuildTimer {
    fn from(value: BuildTimer) -> Self {
        let (status, exit_code) = match value.status {
            BuildStatus::Running => (FfiBuildStatus::Running, None),
            BuildStatus::Succeeded => (FfiBuildStatus::Succeeded, Some(0)),
            BuildStatus::Failed { exit_code } => (FfiBuildStatus::Failed, Some(exit_code)),
        };
        Self {
            id: value.id,
            command: value.command,
            cwd: value.cwd,
            elapsed_secs: value.elapsed_secs,
            status,
            exit_code,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDecodedKind {
    Jwt,
    UnixTimestamp,
    Base64,
    UrlEncoded,
    Json,
}

impl From<DecodedKind> for FfiDecodedKind {
    fn from(value: DecodedKind) -> Self {
        match value {
            DecodedKind::Jwt => Self::Jwt,
            DecodedKind::UnixTimestamp => Self::UnixTimestamp,
            DecodedKind::Base64 => Self::Base64,
            DecodedKind::UrlEncoded => Self::UrlEncoded,
            DecodedKind::Json => Self::Json,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDecodedClip {
    pub kind: FfiDecodedKind,
    pub summary: String,
    pub formatted_output: String,
    pub expires_at_epoch_secs: Option<i64>,
}

impl From<DecodedClip> for FfiDecodedClip {
    fn from(value: DecodedClip) -> Self {
        Self {
            kind: value.kind.into(),
            summary: value.summary,
            formatted_output: value.formatted_output,
            expires_at_epoch_secs: value.expires_at_epoch_secs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMemoryPressure {
    Green,
    Yellow,
    Red,
}

impl From<MemoryPressureLevel> for FfiMemoryPressure {
    fn from(value: MemoryPressureLevel) -> Self {
        match value {
            MemoryPressureLevel::Green => Self::Green,
            MemoryPressureLevel::Yellow => Self::Yellow,
            MemoryPressureLevel::Red => Self::Red,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSystemTelemetry {
    pub memory_pressure: FfiMemoryPressure,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub on_battery: bool,
    pub caffeinate_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCiRunState {
    Running,
    Success,
    Failure,
    Unknown,
}

impl From<CiRunState> for FfiCiRunState {
    fn from(value: CiRunState) -> Self {
        match value {
            CiRunState::Running => Self::Running,
            CiRunState::Success => Self::Success,
            CiRunState::Failure => Self::Failure,
            CiRunState::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCiRepoStatus {
    pub repo: String,
    pub workflow_name: String,
    pub branch: String,
    pub state: FfiCiRunState,
    pub html_url: Option<String>,
}

impl From<CiRepoStatus> for FfiCiRepoStatus {
    fn from(value: CiRepoStatus) -> Self {
        Self {
            repo: value.repo,
            workflow_name: value.workflow_name,
            branch: value.branch,
            state: value.state.into(),
            html_url: value.html_url,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDirtyFileEntry {
    pub name: String,
    pub path: String,
    pub status: String,
}

impl From<DirtyFileEntry> for FfiDirtyFileEntry {
    fn from(value: DirtyFileEntry) -> Self {
        Self {
            name: value.name,
            path: value.path,
            status: value.status,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiUnpushedCommitEntry {
    pub hash: String,
    pub message: String,
}

impl From<UnpushedCommitEntry> for FfiUnpushedCommitEntry {
    fn from(value: UnpushedCommitEntry) -> Self {
        Self {
            hash: value.hash,
            message: value.message,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitBranchStatus {
    pub name: String,
    pub is_current: bool,
    pub unpushed_commits: u32,
    pub unpushed_commit_items: Vec<FfiUnpushedCommitEntry>,
}

impl From<GitBranchStatus> for FfiGitBranchStatus {
    fn from(value: GitBranchStatus) -> Self {
        Self {
            name: value.name,
            is_current: value.is_current,
            unpushed_commits: value.unpushed_commits,
            unpushed_commit_items: value
                .unpushed_commit_items
                .into_iter()
                .map(Into::into)
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDirtyGitRepo {
    pub path: String,
    pub name: String,
    pub current_branch: String,
    pub uncommitted_files: u32,
    pub unpushed_commits: u32,
    pub dirty_files: Vec<FfiDirtyFileEntry>,
    pub unpushed_commit_items: Vec<FfiUnpushedCommitEntry>,
    pub branches: Vec<FfiGitBranchStatus>,
}

impl From<DirtyGitRepo> for FfiDirtyGitRepo {
    fn from(value: DirtyGitRepo) -> Self {
        Self {
            path: value.path,
            name: value.name,
            current_branch: value.current_branch,
            uncommitted_files: value.uncommitted_files,
            unpushed_commits: value.unpushed_commits,
            dirty_files: value.dirty_files.into_iter().map(Into::into).collect(),
            unpushed_commit_items: value
                .unpushed_commit_items
                .into_iter()
                .map(Into::into)
                .collect(),
            branches: value.branches.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPreset {
    pub name: String,
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAlertKind {
    ContainerCrashed,
    ContainerOomKilled,
    TunnelDropped,
    IdleContainerOnBattery,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAlert {
    pub id: String,
    pub kind: FfiAlertKind,
    pub title: String,
    pub body: String,
    pub container_id: Option<String>,
}

impl From<AlertEvent> for FfiAlert {
    fn from(value: AlertEvent) -> Self {
        let kind = match value.kind {
            AlertKind::ContainerCrashed { .. } => FfiAlertKind::ContainerCrashed,
            AlertKind::ContainerOomKilled { .. } => FfiAlertKind::ContainerOomKilled,
            AlertKind::TunnelDropped { .. } => FfiAlertKind::TunnelDropped,
            AlertKind::IdleContainerOnBattery { .. } => FfiAlertKind::IdleContainerOnBattery,
        };
        Self {
            id: value.id,
            kind,
            title: value.title,
            body: value.body,
            container_id: value.container_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitCiConfig {
    pub github_repos: Vec<String>,
    pub scan_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiUiSnapshot {
    pub status_text: String,
    pub status_level: FfiStatusLevel,
    pub docker_available: bool,
    pub running_containers: u32,
    pub unhealthy_containers: u32,
    pub compose_stacks: Vec<FfiComposeStack>,
    pub standalone_containers: Vec<FfiContainer>,
    pub ports: Vec<FfiPortProcess>,
    pub tunnels: Vec<FfiTunnel>,
    pub databases: Vec<FfiDbHealth>,
    pub llm_models: Vec<FfiLlmModel>,
    pub active_build: Option<FfiBuildTimer>,
    pub decoded_clip: Option<FfiDecodedClip>,
    pub telemetry: FfiSystemTelemetry,
    pub ci_statuses: Vec<FfiCiRepoStatus>,
    pub dirty_repos: Vec<FfiDirtyGitRepo>,
    pub presets: Vec<FfiPreset>,
    pub terminal_app: String,
    pub global_hotkey: String,
    pub launch_at_login: bool,
    pub github_pat_configured: bool,
    pub hud_expanded: bool,
    pub version: String,
}

impl From<AppSnapshot> for FfiUiSnapshot {
    fn from(value: AppSnapshot) -> Self {
        Self {
            status_text: value.status_text,
            status_level: value.status_level.into(),
            docker_available: value.docker_available,
            running_containers: value.running_containers,
            unhealthy_containers: value.unhealthy_containers,
            compose_stacks: value.compose_stacks.into_iter().map(Into::into).collect(),
            standalone_containers: value
                .standalone_containers
                .into_iter()
                .map(Into::into)
                .collect(),
            ports: value.ports.into_iter().map(Into::into).collect(),
            tunnels: value.tunnels.into_iter().map(Into::into).collect(),
            databases: value.databases.into_iter().map(Into::into).collect(),
            llm_models: value.llm_models.into_iter().map(Into::into).collect(),
            active_build: value.active_build.map(Into::into),
            decoded_clip: value.decoded_clip.map(Into::into),
            telemetry: FfiSystemTelemetry {
                memory_pressure: value.telemetry.memory_pressure.into(),
                swap_used_bytes: value.telemetry.swap_used_bytes,
                swap_total_bytes: value.telemetry.swap_total_bytes,
                on_battery: value.telemetry.on_battery,
                caffeinate_active: value.telemetry.caffeinate_active,
            },
            ci_statuses: value.ci_statuses.into_iter().map(Into::into).collect(),
            dirty_repos: value.dirty_repos.into_iter().map(Into::into).collect(),
            presets: value
                .presets
                .into_iter()
                .map(|(name, targets)| FfiPreset { name, targets })
                .collect(),
            terminal_app: value.terminal_app,
            global_hotkey: value.global_hotkey,
            launch_at_login: value.launch_at_login,
            github_pat_configured: value.github_pat_configured,
            hud_expanded: value.hud_expanded,
            version: value.version,
        }
    }
}

#[uniffi::export(callback_interface)]
pub trait StateListener: Send + Sync {
    fn on_state_changed(&self, snapshot: FfiUiSnapshot);
    fn on_alert(&self, alert: FfiAlert);
}

enum ListenerEvent {
    Snapshot(Box<FfiUiSnapshot>),
    Alert(FfiAlert),
}

#[derive(uniffi::Object)]
pub struct RunlineCore {
    runtime: Option<Runtime>,
    service: Arc<RunlineService>,
    cancel_token: CancellationToken,
    _log_guard: Option<WorkerGuard>,
}

impl RunlineCore {
    fn rt(&self) -> Result<&Runtime, FfiError> {
        self.runtime
            .as_ref()
            .ok_or_else(|| FfiError::OperationFailed {
                reason: "RunlineCore runtime has shut down".to_string(),
            })
    }
}

#[uniffi::export]
impl RunlineCore {
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, FfiError> {
        Self::new_with_options(None, None, true)
    }

    pub fn get_snapshot(&self) -> FfiUiSnapshot {
        let Some(rt) = self.runtime.as_ref() else {
            return AppSnapshot::default().into();
        };
        rt.block_on(self.service.snapshot()).into()
    }

    pub fn register_listener(&self, listener: Box<dyn StateListener>) {
        let Some(rt) = self.runtime.as_ref() else {
            return;
        };
        let listener: Arc<dyn StateListener> = Arc::from(listener);
        let current = self.get_snapshot();

        let (evt_tx, mut evt_rx) = tokio::sync::mpsc::channel::<ListenerEvent>(128);
        let dispatch_listener = Arc::clone(&listener);
        if let Err(err) = std::thread::Builder::new()
            .name("runline-ffi-listener".to_string())
            .spawn(move || {
                while let Some(evt) = evt_rx.blocking_recv() {
                    match evt {
                        ListenerEvent::Snapshot(snap) => dispatch_listener.on_state_changed(*snap),
                        ListenerEvent::Alert(alert) => dispatch_listener.on_alert(alert),
                    }
                }
            })
        {
            tracing::warn!(error = %err, "failed to spawn FFI listener dispatch thread");
            return;
        }

        let _ = evt_tx.try_send(ListenerEvent::Snapshot(Box::new(current)));

        let state_tx = evt_tx.clone();
        self.service
            .spawn_state_forwarder(rt.handle(), move |snapshot| {
                let _ = state_tx.try_send(ListenerEvent::Snapshot(Box::new(snapshot.into())));
            });

        self.service
            .spawn_alert_forwarder(rt.handle(), move |alert| {
                let _ = evt_tx.try_send(ListenerEvent::Alert(alert.into()));
            });
    }

    pub fn send_test_pulse(&self, message: String, level: FfiStatusLevel) -> FfiUiSnapshot {
        let Some(rt) = self.runtime.as_ref() else {
            return AppSnapshot::default().into();
        };
        rt.block_on(self.service.record_ping(message, level.into()))
            .into()
    }

    pub fn set_hud_expanded(&self, expanded: bool) -> FfiUiSnapshot {
        let Some(rt) = self.runtime.as_ref() else {
            return AppSnapshot::default().into();
        };
        rt.block_on(self.service.set_hud_expanded(expanded)).into()
    }

    pub fn refresh_now(&self) -> FfiUiSnapshot {
        let Some(rt) = self.runtime.as_ref() else {
            return AppSnapshot::default().into();
        };
        let expanded = rt.block_on(self.service.snapshot()).hud_expanded;
        rt.block_on(self.service.refresh_all(expanded));
        self.get_snapshot()
    }

    pub fn container_action(
        &self,
        container_id: String,
        action: FfiContainerAction,
    ) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.container_action(&container_id, action.into()))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn remove_container(&self, container_id: String, force: bool) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.remove_container(&container_id, force))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn stack_action(
        &self,
        project: String,
        action: FfiContainerAction,
    ) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.stack_action(&project, action.into()))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn remove_stack(&self, project: String, force: bool) -> Result<u32, FfiError> {
        self.rt()?
            .block_on(self.service.remove_stack(&project, force))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn prune_unused(&self) -> Result<u64, FfiError> {
        self.rt()?
            .block_on(self.service.prune_unused())
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn get_docker_resource_settings(&self) -> Result<FfiDockerResourceSettings, FfiError> {
        self.rt()?
            .block_on(self.service.get_docker_resource_settings())
            .map(Into::into)
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn update_docker_resource_settings(
        &self,
        update: FfiDockerResourceUpdate,
    ) -> Result<FfiDockerResourceSettings, FfiError> {
        self.rt()?
            .block_on(self.service.update_docker_resource_settings(update.into()))
            .map(Into::into)
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn update_container_resources(
        &self,
        container_id: String,
        cpu_cores: f64,
        memory_mb: u64,
    ) -> Result<(), FfiError> {
        self.rt()?
            .block_on(
                self.service
                    .update_container_resources(&container_id, cpu_cores, memory_mb),
            )
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn prune_build_cache(&self) -> Result<u64, FfiError> {
        self.rt()?
            .block_on(self.service.prune_build_cache())
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn control_docker_desktop(&self, action: FfiContainerAction) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.control_docker_desktop(action.into()))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn fetch_container_logs(
        &self,
        container_id: String,
        tail_lines: u32,
    ) -> Result<Vec<String>, FfiError> {
        self.rt()?
            .block_on(
                self.service
                    .fetch_container_logs(&container_id, usize::try_from(tail_lines).unwrap_or(50)),
            )
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn open_container_shell(&self, container_id: String) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.open_container_shell(&container_id))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn open_container_logs_terminal(&self, container_id: String) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.open_container_logs_terminal(&container_id))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn kill_port(&self, pid: u32, force: bool) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.kill_port(pid, force))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn get_database_uri(&self, kind: FfiDatabaseKind) -> Result<String, FfiError> {
        self.rt()?
            .block_on(self.service.get_database_uri(kind.into()))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn flush_redis(&self, host: String, port: u16) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.flush_redis(&host, port))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn unload_llm(&self, provider: FfiLlmProvider, model_name: String) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.unload_llm(provider.into(), &model_name))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn inspect_clipboard(&self, text: String) -> FfiUiSnapshot {
        let Some(rt) = self.runtime.as_ref() else {
            return AppSnapshot::default().into();
        };
        rt.block_on(self.service.inspect_clipboard(&text)).into()
    }

    pub fn dismiss_decoded_clip(&self) -> FfiUiSnapshot {
        let Some(rt) = self.runtime.as_ref() else {
            return AppSnapshot::default().into();
        };
        rt.block_on(self.service.dismiss_decoded_clip()).into()
    }

    pub fn set_manual_caffeinate(&self, active: bool) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.set_manual_caffeinate(active))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn notify_system_wake(&self) {
        if let Some(rt) = self.runtime.as_ref() {
            rt.block_on(self.service.notify_system_wake());
        }
    }

    pub fn run_preset(&self, preset_name: String, start: bool) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.run_preset(&preset_name, start))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn save_github_pat(&self, token: String) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.save_github_pat(&token))
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn delete_github_pat(&self) -> Result<(), FfiError> {
        self.rt()?
            .block_on(self.service.delete_github_pat())
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn get_git_ci_config(&self) -> FfiGitCiConfig {
        let Some(rt) = self.runtime.as_ref() else {
            return FfiGitCiConfig {
                github_repos: Vec::new(),
                scan_dirs: Vec::new(),
            };
        };
        let (github_repos, scan_dirs) = rt.block_on(self.service.get_git_ci_config());
        FfiGitCiConfig {
            github_repos,
            scan_dirs,
        }
    }

    pub fn update_git_ci_config(
        &self,
        github_repos: Vec<String>,
        scan_dirs: Vec<String>,
    ) -> Result<FfiUiSnapshot, FfiError> {
        self.rt()?
            .block_on(self.service.update_git_ci_config(github_repos, scan_dirs))
            .map(Into::into)
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn set_launch_at_login(&self, enabled: bool) -> Result<FfiUiSnapshot, FfiError> {
        self.rt()?
            .block_on(self.service.set_launch_at_login(enabled))
            .map(Into::into)
            .map_err(|err| FfiError::OperationFailed {
                reason: err.to_string(),
            })
    }

    pub fn shutdown(&self) {
        tracing::info!("RunlineCore shutdown requested");
        self.service.shutdown();
        self.cancel_token.cancel();
    }
}

impl RunlineCore {
    pub(crate) fn new_with_options(
        config_path: Option<PathBuf>,
        log_dir: Option<PathBuf>,
        start_background: bool,
    ) -> Result<Arc<Self>, FfiError> {
        let log_guard = init_logging(log_dir).map_err(|err| FfiError::InitFailed {
            reason: err.to_string(),
        })?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("runline-core")
            .enable_all()
            .build()
            .map_err(|err| FfiError::InitFailed {
                reason: format!("tokio runtime init failed: {err}"),
            })?;

        let cancel_token = CancellationToken::new();
        let config_port: Arc<dyn ConfigPort> = match config_path {
            Some(path) => Arc::new(FsConfigLoader::with_path(path)),
            None => Arc::new(FsConfigLoader::default_user_config()),
        };
        let loaded_cfg = config_port
            .load_config()
            .map_err(|err| FfiError::InitFailed {
                reason: err.to_string(),
            })?;

        let secrets: Arc<dyn SecretStorePort> =
            Arc::new(CachedSecretStore::new(Arc::new(KeyringSecretStore)));

        let ports = ServicePorts {
            config: config_port,
            docker: Arc::new(BollardDockerAdapter::new()),
            ports: Arc::new(MacOsPortScannerAdapter),
            databases: Arc::new(TcpWireDbProbeAdapter::new(Arc::clone(&secrets))),
            llm: Arc::new(HttpLocalLlmAdapter::default()),
            cicd: Arc::new(GitHubActionsAdapter::new(Arc::clone(&secrets))),
            git: Arc::new(Git2ScannerAdapter),
            decoder: Arc::new(PureClipboardDecoder),
            telemetry: Arc::new(MacOsTelemetryAdapter::default()),
            terminal: Arc::new(AppleScriptTerminalLauncher::new(
                loaded_cfg.general.terminal.clone(),
            )),
            secrets,
            launch_agent: Arc::new(MacOsLaunchAgentAdapter::default_user_agent()),
        };

        let service = RunlineService::new_with_config(ports, loaded_cfg, cancel_token.clone())
            .map_err(|err| FfiError::InitFailed {
                reason: err.to_string(),
            })?;

        if start_background {
            service.start_background_tasks(runtime.handle());
            start_ipc_server(&runtime, Arc::clone(&service), cancel_token.clone());
        }

        tracing::info!("RunlineCore initialized via UniFFI");

        Ok(Arc::new(Self {
            runtime: Some(runtime),
            service,
            cancel_token,
            _log_guard: log_guard,
        }))
    }
}

fn start_ipc_server(
    runtime: &Runtime,
    service: Arc<RunlineService>,
    cancel_token: CancellationToken,
) {
    let socket_path = default_socket_path(current_uid());
    let (ipc_tx, mut ipc_rx) = tokio::sync::mpsc::channel(64);
    let server_cancel = cancel_token.clone();

    runtime.spawn(async move {
        if let Err(err) =
            UnixSocketIpcServer::bind_and_serve(socket_path, server_cancel, ipc_tx).await
        {
            tracing::warn!(error = %err, "Unix socket IPC server stopped with error");
        }
    });

    let msg_handle = runtime.handle().clone();
    runtime.spawn(async move {
        loop {
            tokio::select! {
                _ = cancel_token.cancelled() => break,
                maybe_msg = ipc_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            service.process_ipc_message(&msg_handle, msg).await;
                        }
                        None => break,
                    }
                }
            }
        }
    });
}

impl Drop for RunlineCore {
    fn drop(&mut self) {
        self.cancel_token.cancel();
        if let Some(rt) = self.runtime.take() {
            if tokio::runtime::Handle::try_current().is_ok() {
                rt.shutdown_background();
            } else {
                rt.shutdown_timeout(Duration::from_secs(2));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::{FfiAlert, FfiStatusLevel, FfiUiSnapshot, RunlineCore, StateListener};

    struct RecordingListener {
        events: Arc<Mutex<Vec<FfiUiSnapshot>>>,
    }

    impl StateListener for RecordingListener {
        fn on_state_changed(&self, snapshot: FfiUiSnapshot) {
            if let Ok(mut guard) = self.events.lock() {
                guard.push(snapshot);
            }
        }

        fn on_alert(&self, _alert: FfiAlert) {}
    }

    #[test]
    fn core_initializes_notifies_listener_and_shuts_down() -> Result<(), Box<dyn std::error::Error>>
    {
        let tmp_root =
            std::env::temp_dir().join(format!("runline-ffi-test-{}", std::process::id()));
        let cfg_path = tmp_root.join("config.toml");
        let log_dir = tmp_root.join("logs");

        let core = RunlineCore::new_with_options(Some(cfg_path), Some(log_dir), false)?;
        let initial = core.get_snapshot();
        assert!(!initial.status_text.is_empty());
        assert!(!initial.version.is_empty());

        let events = Arc::new(Mutex::new(Vec::new()));
        core.register_listener(Box::new(RecordingListener {
            events: Arc::clone(&events),
        }));

        let updated = core.send_test_pulse("FFI Ready".to_string(), FfiStatusLevel::Ok);
        assert_eq!(updated.status_text, "FFI Ready");

        std::thread::sleep(Duration::from_millis(50));
        let recorded = events
            .lock()
            .map_err(|e| format!("mutex poisoned: {e}"))?
            .clone();
        assert!(recorded.iter().any(|s| s.status_text == "FFI Ready"));

        let decoded = core.inspect_clipboard("cnVubGluZS1vaw==".to_string());
        assert!(decoded.decoded_clip.is_some());

        core.shutdown();
        let _ = std::fs::remove_dir_all(&tmp_root);
        Ok(())
    }

    #[test]
    fn listener_can_reenter_runline_core_synchronously_without_tokio_panic(
    ) -> Result<(), Box<dyn std::error::Error>> {
        struct ReentrantListener {
            core: Arc<RunlineCore>,
            called: Arc<Mutex<bool>>,
        }

        impl StateListener for ReentrantListener {
            fn on_state_changed(&self, _snapshot: FfiUiSnapshot) {
                let _ = self.core.get_snapshot();
                if let Ok(mut guard) = self.called.lock() {
                    *guard = true;
                }
            }

            fn on_alert(&self, _alert: FfiAlert) {}
        }

        let tmp_root =
            std::env::temp_dir().join(format!("runline-ffi-reentrant-{}", std::process::id()));
        let core = RunlineCore::new_with_options(
            Some(tmp_root.join("config.toml")),
            Some(tmp_root.join("logs")),
            false,
        )?;
        let called = Arc::new(Mutex::new(false));
        core.register_listener(Box::new(ReentrantListener {
            core: Arc::clone(&core),
            called: Arc::clone(&called),
        }));
        let _ = core.send_test_pulse("Reentrant".to_string(), FfiStatusLevel::Ok);
        std::thread::sleep(Duration::from_millis(80));
        assert!(*called.lock().map_err(|e| format!("{e}"))?);

        core.shutdown();
        let _ = std::fs::remove_dir_all(&tmp_root);
        Ok(())
    }
}
