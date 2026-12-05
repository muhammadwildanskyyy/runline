use std::time::Duration;

use async_trait::async_trait;
use runline_domain::ports::TerminalLauncher;
use runline_domain::{DomainError, DomainResult};
use tokio::process::Command;

const OSASCRIPT_TIMEOUT: Duration = Duration::from_secs(5);

/// Escapes a command string for safe inclusion inside an AppleScript double-quoted string literal.
pub fn escape_applescript_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

/// Launches commands in iTerm2 (default) or Terminal.app via `osascript`.
#[derive(Debug, Clone)]
pub struct AppleScriptTerminalLauncher {
    terminal_name: String,
}

impl Default for AppleScriptTerminalLauncher {
    fn default() -> Self {
        Self {
            terminal_name: "iterm2".to_string(),
        }
    }
}

impl AppleScriptTerminalLauncher {
    pub fn new(terminal_name: impl Into<String>) -> Self {
        Self {
            terminal_name: terminal_name.into(),
        }
    }

    fn build_script(&self, command: &str) -> String {
        let escaped = escape_applescript_string(command);
        let lower = self.terminal_name.to_ascii_lowercase();
        if lower.contains("terminal") {
            format!(
                r#"tell application "Terminal"
    activate
    do script "{escaped}"
end tell"#
            )
        } else {
            format!(
                r#"tell application "iTerm"
    activate
    if (count of windows) is 0 then
        create window with default profile
        tell current session of current window
            write text "{escaped}"
        end tell
    else
        tell current window
            create tab with default profile
            tell current session
                write text "{escaped}"
            end tell
        end tell
    end if
end tell"#
            )
        }
    }
}

#[async_trait]
impl TerminalLauncher for AppleScriptTerminalLauncher {
    async fn open_command_tab(&self, command: &str) -> DomainResult<()> {
        let script = self.build_script(command);
        let mut cmd = Command::new("/usr/bin/osascript");
        cmd.arg("-e").arg(&script).kill_on_drop(true);
        let output = tokio::time::timeout(OSASCRIPT_TIMEOUT, cmd.output())
            .await
            .map_err(|_| DomainError::Terminal("osascript timed out".to_string()))?
            .map_err(|err| DomainError::Terminal(format!("failed to invoke osascript: {err}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(DomainError::Terminal(format!(
                "osascript exited with {}: {stderr}",
                output.status
            )));
        }
        Ok(())
    }
}
