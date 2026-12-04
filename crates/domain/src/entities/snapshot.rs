use super::{
    ActiveTunnel, BannerPing, BuildTimer, CiRepoStatus, ComposeStack, Container, DbHealth,
    DecodedClip, DirtyGitRepo, LlmModel, PortProcess, StatusLevel, SystemTelemetry,
};

/// Canonical immutable UI snapshot published from `service` to `ffi`.
#[derive(Debug, Clone, PartialEq)]
pub struct AppSnapshot {
    pub status_text: String,
    pub status_level: StatusLevel,
    pub docker_available: bool,
    pub running_containers: u32,
    pub unhealthy_containers: u32,
    pub containers: Vec<Container>,
    pub compose_stacks: Vec<ComposeStack>,
    pub standalone_containers: Vec<Container>,
    pub ports: Vec<PortProcess>,
    pub tunnels: Vec<ActiveTunnel>,
    pub databases: Vec<DbHealth>,
    pub llm_models: Vec<LlmModel>,
    pub active_build: Option<BuildTimer>,
    pub latest_ping: Option<BannerPing>,
    pub decoded_clip: Option<DecodedClip>,
    pub telemetry: SystemTelemetry,
    pub ci_statuses: Vec<CiRepoStatus>,
    pub dirty_repos: Vec<DirtyGitRepo>,
    pub presets: Vec<(String, Vec<String>)>,
    pub terminal_app: String,
    pub global_hotkey: String,
    pub launch_at_login: bool,
    pub github_pat_configured: bool,
    pub hud_expanded: bool,
    pub version: String,
}

impl Default for AppSnapshot {
    fn default() -> Self {
        Self {
            status_text: "Runline initializing".to_string(),
            status_level: StatusLevel::Ok,
            docker_available: false,
            running_containers: 0,
            unhealthy_containers: 0,
            containers: Vec::new(),
            compose_stacks: Vec::new(),
            standalone_containers: Vec::new(),
            ports: Vec::new(),
            tunnels: Vec::new(),
            databases: Vec::new(),
            llm_models: Vec::new(),
            active_build: None,
            latest_ping: None,
            decoded_clip: None,
            telemetry: SystemTelemetry::default(),
            ci_statuses: Vec::new(),
            dirty_repos: Vec::new(),
            presets: Vec::new(),
            terminal_app: "iterm2".to_string(),
            global_hotkey: "Cmd+Shift+D".to_string(),
            launch_at_login: false,
            github_pat_configured: false,
            hud_expanded: false,
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}
