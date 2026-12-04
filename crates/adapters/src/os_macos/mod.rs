pub mod launch_agent;
pub mod ports;
pub mod telemetry;
pub mod terminal;

pub use launch_agent::{generate_launch_agent_plist, MacOsLaunchAgentAdapter};
pub use ports::{
    parse_lsof_cwd_output, parse_lsof_listen_output, parse_ps_args_output, parse_ps_tunnels_output,
    MacOsPortScannerAdapter, RawListenEntry,
};
pub use telemetry::MacOsTelemetryAdapter;
pub use terminal::{escape_applescript_string, AppleScriptTerminalLauncher};

pub type NoopPortScannerAdapter = MacOsPortScannerAdapter;
pub type NoopTelemetryAdapter = MacOsTelemetryAdapter;
pub type Iterm2LauncherStub = AppleScriptTerminalLauncher;
