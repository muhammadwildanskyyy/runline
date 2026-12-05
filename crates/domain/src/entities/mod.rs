pub mod alert;
pub mod build_timer;
pub mod container;
pub mod database;
pub mod decoder;
pub mod docker_settings;
pub mod llm;
pub mod port_process;
pub mod snapshot;
pub mod telemetry;

pub use alert::{AlertEvent, AlertKind};
pub use build_timer::{redact_sensitive_command, BannerPing, BuildStatus, BuildTimer, IpcMessage};
pub use container::{
    evaluate_idle_battery_containers, group_containers_by_compose, ComposeStack, Container,
    ContainerAction, ContainerHealth, ContainerState, ContainerStats, ExitClassification,
    PortBinding,
};
pub use database::{sanitize_database_uri, DatabaseKind, DbHealth};
pub use decoder::{DecodedClip, DecodedKind};
pub use docker_settings::{
    DockerDaemonSettings, DockerDiskUsage, DockerResourceSettings, DockerResourceUpdate,
    DockerRuntimeKind,
};
pub use llm::{LlmModel, LlmProvider};
pub use port_process::{ActiveTunnel, KillSignal, PortProcess, TunnelKind};
pub use snapshot::AppSnapshot;
pub use telemetry::{
    CiRepoStatus, CiRunState, DirtyFileEntry, DirtyGitRepo, GitBranchStatus, MemoryPressureLevel,
    SystemTelemetry, UnpushedCommitEntry,
};

/// High-level indicator severity shared across Notch HUD, Menu Bar, and CLI pings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusLevel {
    #[default]
    Ok,
    Warn,
    Error,
}
