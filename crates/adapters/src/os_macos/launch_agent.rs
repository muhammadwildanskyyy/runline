use std::path::{Path, PathBuf};

use runline_domain::ports::LaunchAgentPort;
use runline_domain::{DomainError, DomainResult};

/// Generates the macOS `LaunchAgent` plist XML for `com.runline.agent`.
pub fn generate_launch_agent_plist(executable_path: &Path) -> String {
    let exe = xml_escape(&executable_path.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.runline.agent</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    )
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Manages `~/Library/LaunchAgents/com.runline.agent.plist`.
#[derive(Debug, Clone)]
pub struct MacOsLaunchAgentAdapter {
    plist_path: PathBuf,
    executable_path: PathBuf,
}

const INSTALLED_APP_EXECUTABLE: &str = "/Applications/Runline.app/Contents/MacOS/RunlineApp";

impl MacOsLaunchAgentAdapter {
    /// Builds the default user LaunchAgent adapter targeting `~/Library/LaunchAgents/com.runline.agent.plist`.
    ///
    /// When launched from a dev/staging build path outside `/Applications/Runline.app`, prefer the
    /// installed `/Applications/Runline.app` bundle executable if it exists so Login Items remain valid
    /// after temporary build directories move or get cleaned up.
    pub fn default_user_agent() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let plist_path = home
            .join("Library")
            .join("LaunchAgents")
            .join("com.runline.agent.plist");

        let installed = PathBuf::from(INSTALLED_APP_EXECUTABLE);
        let executable_path = match std::env::current_exe() {
            Ok(exe) => {
                let in_app_bundle = exe.starts_with("/Applications/Runline.app/");
                if !in_app_bundle && installed.exists() {
                    installed
                } else {
                    exe
                }
            }
            Err(_) => installed,
        };

        Self {
            plist_path,
            executable_path,
        }
    }

    pub fn with_paths(plist_path: PathBuf, executable_path: PathBuf) -> Self {
        Self {
            plist_path,
            executable_path,
        }
    }
}

impl LaunchAgentPort for MacOsLaunchAgentAdapter {
    fn is_enabled(&self) -> bool {
        self.plist_path.exists()
    }

    fn set_enabled(&self, enabled: bool) -> DomainResult<()> {
        if enabled {
            if let Some(parent) = self.plist_path.parent() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    DomainError::Telemetry(format!(
                        "failed to create LaunchAgents directory {}: {err}",
                        parent.display()
                    ))
                })?;
            }
            let xml = generate_launch_agent_plist(&self.executable_path);
            std::fs::write(&self.plist_path, xml).map_err(|err| {
                DomainError::Telemetry(format!(
                    "failed to write LaunchAgent plist {}: {err}",
                    self.plist_path.display()
                ))
            })?;
        } else if self.plist_path.exists() {
            std::fs::remove_file(&self.plist_path).map_err(|err| {
                DomainError::Telemetry(format!(
                    "failed to remove LaunchAgent plist {}: {err}",
                    self.plist_path.display()
                ))
            })?;
        }
        Ok(())
    }
}
