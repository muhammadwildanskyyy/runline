use async_trait::async_trait;

use crate::config::{AppConfig, DatabasesConfig, GitConfig, LlmConfig, PortsConfig};
use crate::entities::{
    ActiveTunnel, CiRepoStatus, Container, ContainerAction, DatabaseKind, DbHealth, DecodedClip,
    DirtyGitRepo, DockerResourceSettings, DockerResourceUpdate, KillSignal, LlmModel, LlmProvider,
    PortProcess, SystemTelemetry,
};
use crate::error::DomainResult;

/// Events emitted by the Docker daemon stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerDaemonEvent {
    ContainerChanged,
    ContainerDied {
        container_id: String,
        container_name: String,
        exit_code: i64,
    },
}

/// Sink trait used by `DockerPort::watch_events` so `domain` remains runtime-agnostic (zero `tokio`).
pub trait DockerEventSink: Send + Sync {
    fn on_event(&self, event: DockerDaemonEvent);
}

/// Loads and saves user configuration (`config.toml`) with built-in safe defaults.
pub trait ConfigPort: Send + Sync {
    fn load_config(&self) -> DomainResult<AppConfig>;
    fn save_config(&self, _config: &AppConfig) -> DomainResult<()> {
        Ok(())
    }
}

/// Docker container lifecycle, logs, events, and discovery port.
#[async_trait]
pub trait DockerPort: Send + Sync {
    async fn is_available(&self) -> bool;
    async fn list_containers(&self, include_stats: bool) -> DomainResult<Vec<Container>>;
    async fn perform_action(&self, container_id: &str, action: ContainerAction)
        -> DomainResult<()>;
    async fn remove_container(&self, container_id: &str, force: bool) -> DomainResult<()>;
    async fn stack_action(&self, project: &str, action: ContainerAction) -> DomainResult<()>;
    async fn remove_stack(&self, project: &str, force: bool) -> DomainResult<u32>;
    async fn prune_unused(&self) -> DomainResult<u64>;
    async fn fetch_logs(&self, container_id: &str, tail_lines: usize) -> DomainResult<Vec<String>>;
    async fn watch_events(&self, sink: Box<dyn DockerEventSink>) -> DomainResult<()>;
    async fn get_resource_settings(&self) -> DomainResult<DockerResourceSettings>;
    async fn update_resource_settings(
        &self,
        update: &DockerResourceUpdate,
    ) -> DomainResult<DockerResourceSettings>;
    async fn update_container_resources(
        &self,
        container_id: &str,
        cpu_cores: f64,
        memory_mb: u64,
    ) -> DomainResult<()>;
    async fn prune_build_cache(&self) -> DomainResult<u64>;
    async fn control_docker_desktop(&self, action: ContainerAction) -> DomainResult<()>;
}

/// Local TCP LISTEN socket, tunnel, and process termination port.
#[async_trait]
pub trait PortScannerPort: Send + Sync {
    async fn scan_listening_ports(&self, filter: &PortsConfig) -> DomainResult<Vec<PortProcess>>;
    async fn scan_tunnels(&self) -> DomainResult<Vec<ActiveTunnel>>;
    async fn kill_process(&self, pid: u32, signal: KillSignal) -> DomainResult<()>;
}

/// Database & cache health probe port.
#[async_trait]
pub trait DbProbePort: Send + Sync {
    async fn probe_all(&self, config: &DatabasesConfig) -> DomainResult<Vec<DbHealth>>;
    async fn get_connection_uri(
        &self,
        config: &DatabasesConfig,
        kind: DatabaseKind,
    ) -> DomainResult<String>;
    async fn flush_redis(&self, host: &str, port: u16) -> DomainResult<()>;
}

/// Local LLM runtime inspection and model unload port.
#[async_trait]
pub trait LlmPort: Send + Sync {
    async fn list_loaded_models(&self, config: &LlmConfig) -> DomainResult<Vec<LlmModel>>;
    async fn unload_model(
        &self,
        config: &LlmConfig,
        provider: LlmProvider,
        model_name: &str,
    ) -> DomainResult<()>;
}

/// CI/CD workflow status provider port (e.g. GitHub Actions).
#[async_trait]
pub trait CiProviderPort: Send + Sync {
    async fn fetch_repo_statuses(&self, repos: &[String]) -> DomainResult<Vec<CiRepoStatus>>;
}

/// Local Git repository scanner for uncommitted changes / unpushed commits.
#[async_trait]
pub trait GitScannerPort: Send + Sync {
    async fn scan_dirty_repos(&self, config: &GitConfig) -> DomainResult<Vec<DirtyGitRepo>>;
}

/// Pure text decoder for clipboard dev artifacts (JWT, timestamp, Base64, URL, JSON).
pub trait ClipboardDecoderPort: Send + Sync {
    fn decode_text(&self, input: &str) -> Option<DecodedClip>;
}

/// Native macOS memory pressure, swap, battery, and caffeinate power assertion port.
#[async_trait]
pub trait SystemTelemetryPort: Send + Sync {
    async fn read_telemetry(&self) -> DomainResult<SystemTelemetry>;
    async fn set_caffeinate(&self, active: bool, reason: &str) -> DomainResult<()>;
}

/// Launches interactive shell or log commands inside a configured terminal app (default: iTerm2).
#[async_trait]
pub trait TerminalLauncher: Send + Sync {
    async fn open_command_tab(&self, command: &str) -> DomainResult<()>;
}

/// Secure secret storage port (macOS Keychain via `keyring`).
pub trait SecretStorePort: Send + Sync {
    fn get_secret(&self, service: &str, account: &str) -> DomainResult<Option<String>>;
    fn set_secret(&self, service: &str, account: &str, secret: &str) -> DomainResult<()>;
    fn delete_secret(&self, _service: &str, _account: &str) -> DomainResult<()> {
        Ok(())
    }
}

/// Installs/removes the silent background `LaunchAgent` plist.
pub trait LaunchAgentPort: Send + Sync {
    fn is_enabled(&self) -> bool;
    fn set_enabled(&self, enabled: bool) -> DomainResult<()>;
}
