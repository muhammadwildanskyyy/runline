use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use runline_domain::config::PortsConfig;
use runline_domain::entities::{ActiveTunnel, KillSignal, PortProcess, TunnelKind};
use runline_domain::ports::PortScannerPort;
use runline_domain::{DomainError, DomainResult};
use tokio::process::Command;

const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(4);

/// Parsed raw `lsof` listening port entry `(port, pid, process_name)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawListenEntry {
    pub port: u16,
    pub pid: u32,
    pub process_name: String,
}

/// Pure parser for `lsof -nP -iTCP -sTCP:LISTEN -F pcn` output.
pub fn parse_lsof_listen_output(raw: &str, filter: &PortsConfig) -> Vec<RawListenEntry> {
    let mut current_pid: Option<u32> = None;
    let mut current_cmd: Option<String> = None;
    let mut seen: BTreeSet<(u16, u32)> = BTreeSet::new();
    let mut results = Vec::new();

    for line in raw.lines() {
        if let Some(pid_str) = line.strip_prefix('p') {
            current_pid = pid_str.trim().parse::<u32>().ok();
            current_cmd = None;
        } else if let Some(cmd_str) = line.strip_prefix('c') {
            current_cmd = Some(cmd_str.trim().to_string());
        } else if let Some(name_str) = line.strip_prefix('n') {
            if let Some(port) = extract_port_from_lsof_name(name_str) {
                if !filter.matches_port(port) {
                    continue;
                }
                if let Some(pid) = current_pid {
                    if seen.insert((port, pid)) {
                        results.push(RawListenEntry {
                            port,
                            pid,
                            process_name: current_cmd
                                .clone()
                                .unwrap_or_else(|| "unknown".to_string()),
                        });
                    }
                }
            }
        }
    }

    results.sort_by_key(|entry| (entry.port, entry.pid));
    results
}

fn extract_port_from_lsof_name(name_field: &str) -> Option<u16> {
    let clean = name_field.split_whitespace().next().unwrap_or(name_field);
    let (_, port_str) = clean.rsplit_once(':')?;
    port_str.trim().parse::<u16>().ok()
}

/// Pure parser for `lsof -a -d cwd -p <pids> -F pn` mapping `pid -> folder basename`.
pub fn parse_lsof_cwd_output(raw: &str) -> BTreeMap<u32, String> {
    let mut map = BTreeMap::new();
    let mut current_pid: Option<u32> = None;

    for line in raw.lines() {
        if let Some(pid_str) = line.strip_prefix('p') {
            current_pid = pid_str.trim().parse::<u32>().ok();
        } else if let Some(path_str) = line.strip_prefix('n') {
            if let Some(pid) = current_pid {
                let path = Path::new(path_str.trim());
                if let Some(folder) = path.file_name().and_then(|n| n.to_str()) {
                    if !folder.is_empty() {
                        map.insert(pid, folder.to_string());
                    }
                }
            }
        }
    }

    map
}

/// Pure parser for `ps -o pid=,args= -p <pids>`.
pub fn parse_ps_args_output(raw: &str) -> BTreeMap<u32, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(pid_str) = parts.next() else {
            continue;
        };
        let Some(args) = parts.next() else {
            continue;
        };
        if let Ok(pid) = pid_str.trim().parse::<u32>() {
            map.insert(pid, args.trim().to_string());
        }
    }
    map
}

/// Pure parser for `ps -axo pid=,comm=,args=` detecting SSH, kubectl, ngrok, and cloudflared tunnels.
pub fn parse_ps_tunnels_output(raw: &str) -> Vec<ActiveTunnel> {
    let mut tunnels = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut split = trimmed.splitn(2, char::is_whitespace);
        let Some(pid_str) = split.next() else {
            continue;
        };
        let Ok(pid) = pid_str.trim().parse::<u32>() else {
            continue;
        };
        let rest = split.next().unwrap_or_default().trim();
        let mut cmd_split = rest.splitn(2, char::is_whitespace);
        let comm = cmd_split.next().unwrap_or_default();
        let args = cmd_split.next().unwrap_or(rest).trim();

        let comm_base = Path::new(comm)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(comm)
            .to_ascii_lowercase();

        if comm_base == "ssh" && contains_flag(args, "-L") {
            let (local_port, target) = parse_ssh_local_forward(args);
            tunnels.push(ActiveTunnel {
                pid,
                kind: TunnelKind::SshLocalForward,
                target,
                local_port,
                alive: true,
            });
        } else if comm_base == "kubectl" && args.contains("port-forward") {
            let (local_port, target) = parse_kubectl_forward(args);
            tunnels.push(ActiveTunnel {
                pid,
                kind: TunnelKind::KubectlPortForward,
                target,
                local_port,
                alive: true,
            });
        } else if comm_base == "ngrok" && (args.contains("http") || args.contains("tcp")) {
            let local_port = extract_trailing_port(args);
            tunnels.push(ActiveTunnel {
                pid,
                kind: TunnelKind::Ngrok,
                target: args.to_string(),
                local_port,
                alive: true,
            });
        } else if comm_base == "cloudflared" && args.contains("tunnel") {
            let local_port = extract_url_port(args);
            tunnels.push(ActiveTunnel {
                pid,
                kind: TunnelKind::Cloudflared,
                target: args.to_string(),
                local_port,
                alive: true,
            });
        }
    }

    tunnels.sort_by_key(|t| t.pid);
    tunnels
}

fn contains_flag(args: &str, flag: &str) -> bool {
    args.split_whitespace()
        .any(|tok| tok == flag || tok.starts_with(flag))
}

fn parse_ssh_local_forward(args: &str) -> (Option<u16>, String) {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    for (idx, tok) in tokens.iter().enumerate() {
        let spec = if *tok == "-L" {
            tokens.get(idx + 1).copied()
        } else {
            tok.strip_prefix("-L").filter(|&rest| !rest.is_empty())
        };
        if let Some(forward) = spec {
            let parts: Vec<&str> = forward.split(':').collect();
            let local_port = match parts.as_slice() {
                [port_str, _, _] => port_str.parse::<u16>().ok(),
                [_, port_str, _, _] => port_str.parse::<u16>().ok(),
                _ => None,
            };
            return (local_port, forward.to_string());
        }
    }
    (None, args.to_string())
}

fn parse_kubectl_forward(args: &str) -> (Option<u16>, String) {
    for tok in args.split_whitespace() {
        if let Some((left, right)) = tok.split_once(':') {
            if let (Ok(local_port), Ok(_remote)) = (left.parse::<u16>(), right.parse::<u16>()) {
                return (Some(local_port), args.to_string());
            }
        }
    }
    (None, args.to_string())
}

fn extract_trailing_port(args: &str) -> Option<u16> {
    for tok in args.split_whitespace().rev() {
        if let Ok(port) = tok.parse::<u16>() {
            return Some(port);
        }
        if let Some((_, port_str)) = tok.rsplit_once(':') {
            if let Ok(port) = port_str.parse::<u16>() {
                return Some(port);
            }
        }
    }
    None
}

fn extract_url_port(args: &str) -> Option<u16> {
    for tok in args.split_whitespace() {
        if tok.contains("localhost:") || tok.contains("127.0.0.1:") {
            if let Some((_, right)) = tok.rsplit_once(':') {
                let digits: String = right.chars().take_while(char::is_ascii_digit).collect();
                if let Ok(port) = digits.parse::<u16>() {
                    return Some(port);
                }
            }
        }
    }
    None
}

/// Native macOS port, CWD project attribution, tunnel, and signal adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacOsPortScannerAdapter;

#[async_trait]
impl PortScannerPort for MacOsPortScannerAdapter {
    async fn scan_listening_ports(&self, filter: &PortsConfig) -> DomainResult<Vec<PortProcess>> {
        let mut lsof_cmd = Command::new("/usr/sbin/lsof");
        lsof_cmd
            .args(["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"])
            .kill_on_drop(true);
        let output = tokio::time::timeout(SUBPROCESS_TIMEOUT, lsof_cmd.output())
            .await
            .map_err(|_| DomainError::PortScanner("lsof timed out".to_string()))?
            .map_err(|err| DomainError::PortScanner(format!("failed to execute lsof: {err}")))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let raw_entries = parse_lsof_listen_output(&stdout, filter);
        if raw_entries.is_empty() {
            return Ok(Vec::new());
        }

        let unique_pids: Vec<String> = raw_entries
            .iter()
            .map(|e| e.pid)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|pid| pid.to_string())
            .collect();
        let pid_csv = unique_pids.join(",");

        let mut cwd_cmd = Command::new("/usr/sbin/lsof");
        cwd_cmd
            .args(["-a", "-d", "cwd", "-p", &pid_csv, "-F", "pn"])
            .kill_on_drop(true);
        let mut ps_cmd = Command::new("/bin/ps");
        ps_cmd
            .args(["-o", "pid=,args=", "-p", &pid_csv])
            .kill_on_drop(true);

        let (cwd_out, ps_out) = tokio::join!(
            tokio::time::timeout(SUBPROCESS_TIMEOUT, cwd_cmd.output()),
            tokio::time::timeout(SUBPROCESS_TIMEOUT, ps_cmd.output()),
        );

        let cwd_map = match cwd_out {
            Ok(Ok(out)) => parse_lsof_cwd_output(&String::from_utf8_lossy(&out.stdout)),
            _ => BTreeMap::new(),
        };
        let args_map = match ps_out {
            Ok(Ok(out)) => parse_ps_args_output(&String::from_utf8_lossy(&out.stdout)),
            _ => BTreeMap::new(),
        };

        Ok(raw_entries
            .into_iter()
            .map(|entry| PortProcess {
                port: entry.port,
                pid: entry.pid,
                process_name: entry.process_name,
                project_folder: cwd_map.get(&entry.pid).cloned(),
                command_line: args_map.get(&entry.pid).cloned(),
            })
            .collect())
    }

    async fn scan_tunnels(&self) -> DomainResult<Vec<ActiveTunnel>> {
        let mut ps_cmd = Command::new("/bin/ps");
        ps_cmd.args(["-axo", "pid=,comm=,args="]).kill_on_drop(true);
        let output = tokio::time::timeout(SUBPROCESS_TIMEOUT, ps_cmd.output())
            .await
            .map_err(|_| DomainError::PortScanner("ps timed out".to_string()))?
            .map_err(|err| DomainError::PortScanner(format!("failed to execute ps: {err}")))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_ps_tunnels_output(&stdout))
    }

    async fn kill_process(&self, pid: u32, signal: KillSignal) -> DomainResult<()> {
        if pid <= 1 || pid == std::process::id() {
            return Err(DomainError::InvalidInput(format!(
                "refusing to signal protected pid {pid}"
            )));
        }
        let pid_t = libc::pid_t::try_from(pid).map_err(|_| {
            DomainError::InvalidInput(format!("pid {pid} out of range for libc::pid_t"))
        })?;
        let sig = match signal {
            KillSignal::Terminate => libc::SIGTERM,
            KillSignal::ForceKill => libc::SIGKILL,
        };

        let rc = send_posix_signal(pid_t, sig);
        if rc != 0 {
            let os_err = std::io::Error::last_os_error();
            return Err(DomainError::PortScanner(format!(
                "failed to signal pid {pid}: {os_err}"
            )));
        }
        Ok(())
    }
}

#[allow(unsafe_code)]
fn send_posix_signal(pid: libc::pid_t, sig: libc::c_int) -> libc::c_int {
    // SAFETY: `pid > 1` is validated by caller and `sig` is a valid POSIX signal constant (`SIGTERM` / `SIGKILL`).
    unsafe { libc::kill(pid, sig) }
}
