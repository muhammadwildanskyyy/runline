use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use runline_adapters::{
    current_uid, default_socket_path, send_ipc_message, BollardDockerAdapter, FsConfigLoader,
    KeyringSecretStore, GITHUB_KEYCHAIN_ACCOUNT, GITHUB_KEYCHAIN_SERVICE,
};
use runline_domain::entities::{ContainerState, IpcMessage};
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
        #[arg(long)]
        command: String,
        #[arg(long)]
        cwd: Option<String>,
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
    /// Reads GitHub PAT from stdin (or --token) and stores it in macOS Keychain.
    SetGithubPat {
        #[arg(long)]
        token: Option<String>,
    },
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
            let daemon_running = socket_path.exists();
            println!("Runline v{}", env!("CARGO_PKG_VERSION"));
            println!("Config path : {}", loader.path().display());
            println!(
                "IPC socket  : {} (active: {})",
                socket_path.display(),
                daemon_running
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
                HookAction::Start { id, command, cwd } => IpcMessage::CommandStarted {
                    id,
                    command,
                    cwd,
                    started_at_epoch_ms: current_epoch_ms(),
                },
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
            SecretAction::SetGithubPat { token } => {
                let raw_token = match token {
                    Some(t) => t,
                    None => {
                        let mut buf = String::new();
                        std::io::stdin()
                            .read_to_string(&mut buf)
                            .context("failed to read GitHub PAT from stdin")?;
                        buf
                    }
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

fn emit_zsh_init_script() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "runline".to_string());
    format!(
        r#"# Runline zsh integration — add `eval "$(runline init zsh)"` to ~/.zshrc
zmodload zsh/datetime 2>/dev/null
autoload -Uz add-zsh-hook

typeset -g __RUNLINE_BIN="{exe}"
typeset -g __RUNLINE_CMD_ID=""
typeset -g __RUNLINE_CMD_START=0

__runline_preexec() {{
  [[ -o interactive ]] || return
  local cmd="$1"
  __RUNLINE_CMD_START="${{EPOCHSECONDS:-$(date +%s)}}"
  __RUNLINE_CMD_ID="$$-${{__RUNLINE_CMD_START}}-${{RANDOM}}"
  ( "$__RUNLINE_BIN" hook start --id "$__RUNLINE_CMD_ID" --command "$cmd" --cwd "$PWD" >/dev/null 2>&1 & )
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
