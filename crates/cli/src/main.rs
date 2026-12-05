use std::io::{IsTerminal, Read};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use runline_adapters::{
    current_uid, default_socket_path, send_ipc_message, BollardDockerAdapter, FsConfigLoader,
    KeyringSecretStore, GITHUB_KEYCHAIN_ACCOUNT, GITHUB_KEYCHAIN_SERVICE,
};
use runline_domain::entities::{redact_sensitive_command, ContainerState, IpcMessage};
use runline_domain::ports::{ConfigPort, DockerPort, SecretStorePort};

#[derive(Debug, Parser)]
#[command(
    name = "runline",
    version,
    about = "Runline macOS Developer Notch HUD & CLI companion"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Show active Runline configuration and IPC socket status.
    Status,
    /// Emit lightweight shell integration hooks (eval "$(runline init zsh)").
    Init {
        #[arg(value_enum, default_value_t = ShellKind::Zsh)]
        shell: ShellKind,
    },
    /// Internal shell lifecycle hooks invoked by zsh preexec/precmd.
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },
    /// Send a transient notification pulse to the Runline Notch HUD.
    Ping {
        message: String,
        #[arg(long, value_enum, default_value_t = PingStatus::Ok)]
        status: PingStatus,
    },
    /// Manage credentials stored securely in macOS Keychain.
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
}

#[derive(Debug, Subcommand)]
enum HookAction {
    Start {
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "")]
        command: String,
        #[arg(long)]
        cwd: Option<String>,
        /// Read command text from stdin instead of argv so commands never appear in `ps`.
        #[arg(long, default_value_t = false)]
        stdin: bool,
    },
    Finish {
        #[arg(long)]
        id: String,
        #[arg(long)]
        exit_code: i32,
        #[arg(long)]
        duration: u64,
    },
}

#[derive(Debug, Subcommand)]
enum SecretAction {
    /// Reads GitHub PAT from a masked terminal prompt or piped stdin and stores it in macOS Keychain.
    SetGithubPat,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ShellKind {
    Zsh,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PingStatus {
    Ok,
    Warn,
    Error,
}

impl PingStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let loader = FsConfigLoader::default_user_config();
    let socket_path = default_socket_path(current_uid());

    match cli.command.unwrap_or(Commands::Status) {
        Commands::Status => {
            let config = loader
                .load_config()
                .context("failed to load Runline configuration")?;
            let daemon_running = is_socket_reachable(&socket_path).await;
            let socket_state = if daemon_running {
                "true"
            } else if socket_path.exists() {
                "false (stale socket)"
            } else {
                "false"
            };
            println!("Runline v{}", env!("CARGO_PKG_VERSION"));
            println!("Config path : {}", loader.path().display());
            println!(
                "IPC socket  : {} (active: {})",
                socket_path.display(),
                socket_state
            );
            let docker = BollardDockerAdapter::new();
            if docker.is_available().await {
                match docker.list_containers(false).await {
                    Ok(containers) => {
                        let running = containers
                            .iter()
                            .filter(|c| c.state == ContainerState::Running)
                            .count();
                        println!(
                            "Docker      : connected ({running} running, {} total)",
                            containers.len()
                        );
                    }
                    Err(err) => {
                        println!("Docker      : error listing containers ({err})");
                    }
                }
            } else {
                println!("Docker      : offline / unreachable");
            }
            println!("Terminal    : {}", config.general.terminal);
            println!("Hotkey      : {}", config.general.global_hotkey);
            println!("Port ranges : {:?}", config.ports.ranges);
            println!(
                "Build alert : >={}s",
                config.general.command_timer_threshold_secs
            );
        }
        Commands::Init {
            shell: ShellKind::Zsh,
        } => {
            println!("{}", emit_zsh_init_script());
        }
        Commands::Hook { action } => {
            let msg = match action {
                HookAction::Start {
                    id,
                    command,
                    cwd,
                    stdin,
                } => {
                    let raw_command = if stdin {
                        let mut buf = String::new();
                        let _ = std::io::stdin().take(4096).read_to_string(&mut buf);
                        buf
                    } else {
                        command
                    };
                    IpcMessage::CommandStarted {
                        id,
                        command: redact_sensitive_command(&raw_command),
                        cwd,
                        started_at_epoch_ms: current_epoch_ms(),
                    }
                }
                HookAction::Finish {
                    id,
                    exit_code,
                    duration,
                } => IpcMessage::CommandFinished {
                    id,
                    exit_code,
                    duration_secs: duration,
                },
            };
            // Silently ignore absent daemon so interactive shell prompts never fail.
            if socket_path.exists() {
                let _ = send_ipc_message(&socket_path, &msg).await;
            }
        }
        Commands::Ping { message, status } => {
            let msg = IpcMessage::CustomPing {
                message,
                level: status.as_str().to_string(),
            };
            send_ipc_message(&socket_path, &msg)
                .await
                .with_context(|| {
                    format!(
                        "failed to reach Runline HUD daemon at {} (is Runline.app running?)",
                        socket_path.display()
                    )
                })?;
        }
        Commands::Secret { action } => match action {
            SecretAction::SetGithubPat => {
                let raw_token = if std::io::stdin().is_terminal() {
                    read_secret_from_tty()
                        .context("failed to read GitHub PAT from terminal prompt")?
                } else {
                    let mut buf = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buf)
                        .context("failed to read GitHub PAT from stdin")?;
                    buf
                };
                let trimmed = raw_token.trim();
                anyhow::ensure!(!trimmed.is_empty(), "GitHub PAT cannot be empty");
                KeyringSecretStore
                    .set_secret(GITHUB_KEYCHAIN_SERVICE, GITHUB_KEYCHAIN_ACCOUNT, trimmed)
                    .context("failed to store GitHub PAT in macOS Keychain")?;
                println!("Saved GitHub PAT to macOS Keychain ({GITHUB_KEYCHAIN_SERVICE}).");
            }
        },
    }

    Ok(())
}

#[allow(unsafe_code)]
fn read_secret_from_tty() -> Result<String> {
    use std::io::{BufRead, Write};
    use std::os::fd::AsRawFd;

    let stdin = std::io::stdin();
    let fd = stdin.as_raw_fd();
    let mut stderr = std::io::stderr();
    write!(stderr, "Enter GitHub PAT (input hidden): ")?;
    stderr.flush()?;

    // SAFETY: `fd` is stdin's valid file descriptor verified to be a TTY.
    let orig = unsafe {
        let mut term: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut term) != 0 {
            anyhow::bail!("failed to read terminal attributes");
        }
        term
    };

    struct EchoRestore {
        fd: libc::c_int,
        orig: libc::termios,
    }
    impl Drop for EchoRestore {
        fn drop(&mut self) {
            // SAFETY: `self.orig` was returned by `tcgetattr(self.fd, ...)`.
            unsafe {
                let _ = libc::tcsetattr(self.fd, libc::TCSANOW, &self.orig);
            }
        }
    }

    let mut no_echo = orig;
    no_echo.c_lflag &= !libc::ECHO;
    // SAFETY: `no_echo` is a valid copy of `orig` with ECHO cleared.
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &no_echo) } != 0 {
        anyhow::bail!("failed to disable terminal echo");
    }
    let _guard = EchoRestore { fd, orig };

    let mut line = String::new();
    stdin.lock().read_line(&mut line)?;
    writeln!(stderr)?;
    Ok(line)
}

fn shell_single_quote(input: &str) -> String {
    format!("'{}'", input.replace('\'', "'\\''"))
}

fn emit_zsh_init_script() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "runline".to_string());
    emit_zsh_init_script_for_path(&exe)
}

fn emit_zsh_init_script_for_path(exe_path: &str) -> String {
    let quoted_exe = shell_single_quote(exe_path);
    format!(
        r#"# Runline zsh integration — add `eval "$(runline init zsh)"` to ~/.zshrc
zmodload zsh/datetime 2>/dev/null
autoload -Uz add-zsh-hook

typeset -g __RUNLINE_BIN={quoted_exe}
typeset -g __RUNLINE_CMD_ID=""
typeset -g __RUNLINE_CMD_START=0

__runline_preexec() {{
  [[ -o interactive ]] || return
  local cmd="$1"
  __RUNLINE_CMD_START="${{EPOCHSECONDS:-$(date +%s)}}"
  __RUNLINE_CMD_ID="$$-${{__RUNLINE_CMD_START}}-${{RANDOM}}"
  ( printf '%s' "$cmd" | "$__RUNLINE_BIN" hook start --id "$__RUNLINE_CMD_ID" --cwd "$PWD" --stdin >/dev/null 2>&1 & )
}}

__runline_precmd() {{
  local exit_code=$?
  [[ -n "$__RUNLINE_CMD_ID" ]] || return
  local now="${{EPOCHSECONDS:-$(date +%s)}}"
  local duration=$(( now - __RUNLINE_CMD_START ))
  local cmd_id="$__RUNLINE_CMD_ID"
  __RUNLINE_CMD_ID=""
  ( "$__RUNLINE_BIN" hook finish --id "$cmd_id" --exit-code "$exit_code" --duration "$duration" >/dev/null 2>&1 & )
}}

add-zsh-hook preexec __runline_preexec
add-zsh-hook precmd __runline_precmd"#
    )
}

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

async fn is_socket_reachable(socket_path: &Path) -> bool {
    if !socket_path.exists() {
        return false;
    }
    matches!(
        tokio::time::timeout(
            Duration::from_millis(300),
            tokio::net::UnixStream::connect(socket_path),
        )
        .await,
        Ok(Ok(_))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_init_single_quotes_executable_path_and_avoids_argv_command() {
        let script = emit_zsh_init_script_for_path("/tmp/it's $(evil) `path`/runline");
        assert!(script.contains("typeset -g __RUNLINE_BIN='/tmp/it'\\''s $(evil) `path`/runline'"));
        assert!(script.contains("--stdin"));
        assert!(!script.contains("--command \"$cmd\""));

        let default_script = emit_zsh_init_script();
        assert!(default_script.contains("typeset -g __RUNLINE_BIN="));
        assert!(default_script.contains("add-zsh-hook preexec __runline_preexec"));
        assert!(default_script.contains("add-zsh-hook precmd __runline_precmd"));
    }

    #[test]
    fn cli_parses_supported_subcommands_cleanly() -> Result<()> {
        let default_cmd = Cli::try_parse_from(["runline"])?;
        assert!(default_cmd.command.is_none());

        let status = Cli::try_parse_from(["runline", "status"])?;
        assert!(matches!(status.command, Some(Commands::Status)));

        let init = Cli::try_parse_from(["runline", "init", "zsh"])?;
        assert!(matches!(
            init.command,
            Some(Commands::Init {
                shell: ShellKind::Zsh
            })
        ));

        let hook_start = Cli::try_parse_from([
            "runline", "hook", "start", "--id", "42-1", "--cwd", "/tmp", "--stdin",
        ])?;
        assert!(matches!(
            hook_start.command,
            Some(Commands::Hook {
                action: HookAction::Start { .. }
            })
        ));

        let ping = Cli::try_parse_from(["runline", "ping", "Build OK", "--status", "warn"])?;
        assert!(matches!(
            ping.command,
            Some(Commands::Ping {
                status: PingStatus::Warn,
                ..
            })
        ));

        assert!(Cli::try_parse_from(["runline", "nonexistent-subcommand"]).is_err());
        Ok(())
    }

    #[test]
    fn set_github_pat_rejects_plaintext_token_flag() {
        let parsed = Cli::try_parse_from([
            "runline",
            "secret",
            "set-github-pat",
            "--token",
            "ghp_secret",
        ]);
        assert!(parsed.is_err());

        let valid = Cli::try_parse_from(["runline", "secret", "set-github-pat"]);
        assert!(valid.is_ok());
    }

    #[tokio::test]
    async fn socket_reachability_distinguishes_live_and_stale_sockets() -> Result<()> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("runline-cli-sock-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root)?;

        let missing = root.join("missing.sock");
        assert!(!is_socket_reachable(&missing).await);

        let stale = root.join("stale.sock");
        std::fs::write(&stale, b"stale")?;
        assert!(!is_socket_reachable(&stale).await);

        let live = root.join("live.sock");
        let listener = tokio::net::UnixListener::bind(&live)?;
        assert!(is_socket_reachable(&live).await);
        drop(listener);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
