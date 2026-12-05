use serde::{Deserialize, Serialize};

use super::StatusLevel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuildStatus {
    Running,
    Succeeded,
    Failed { exit_code: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildTimer {
    pub id: String,
    pub command: String,
    pub cwd: Option<String>,
    pub started_at_epoch_ms: u64,
    pub elapsed_secs: u64,
    pub status: BuildStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerPing {
    pub message: String,
    pub level: StatusLevel,
    pub timestamp_epoch_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    CommandStarted {
        id: String,
        command: String,
        cwd: Option<String>,
        started_at_epoch_ms: u64,
    },
    CommandFinished {
        id: String,
        exit_code: i32,
        duration_secs: u64,
    },
    CustomPing {
        message: String,
        level: String,
    },
}

/// Redacts common secret patterns (inline env vars, bearer/basic headers, URI passwords,
/// sensitive CLI flags, and known token prefixes) from shell commands before storing or displaying them.
pub fn redact_sensitive_command(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() >= 2 {
        let bin_name = tokens[0].rsplit('/').next().unwrap_or(tokens[0]);
        if bin_name == "runline" && tokens[1] == "secret" {
            return "runline secret [REDACTED]".to_string();
        }
    }

    let mut out = Vec::with_capacity(tokens.len());
    let mut redact_next = false;

    for tok in tokens {
        if redact_next {
            out.push("[REDACTED]".to_string());
            redact_next = false;
            continue;
        }

        let lower = tok.to_ascii_lowercase();

        if matches!(
            lower.as_str(),
            "--token"
                | "--password"
                | "--passwd"
                | "--secret"
                | "--api-key"
                | "--apikey"
                | "--auth"
                | "-p"
        ) {
            out.push(tok.to_string());
            redact_next = true;
            continue;
        }

        if matches!(lower.as_str(), "bearer" | "basic") {
            out.push(tok.to_string());
            redact_next = true;
            continue;
        }

        if let Some((flag, _val)) = tok.split_once('=') {
            let flag_lower = flag.to_ascii_lowercase();
            if is_sensitive_key(&flag_lower) {
                out.push(format!("{flag}=[REDACTED]"));
                continue;
            }
        }

        if lower.starts_with("authorization:") || lower.contains("authorization:") {
            out.push("Authorization:[REDACTED]".to_string());
            continue;
        }

        if let Some(redacted_uri) = redact_uri_userinfo(tok) {
            out.push(redacted_uri);
            continue;
        }

        if looks_like_secret_token(tok) {
            out.push("[REDACTED]".to_string());
            continue;
        }

        out.push(tok.to_string());
    }

    out.join(" ")
}

fn is_sensitive_key(key_lower: &str) -> bool {
    let clean = key_lower.trim_start_matches('-');
    [
        "token",
        "secret",
        "password",
        "passwd",
        "api_key",
        "api-key",
        "apikey",
        "private_key",
        "private-key",
        "credential",
        "pat",
        "auth",
    ]
    .iter()
    .any(|needle| clean.contains(needle))
}

fn looks_like_secret_token(tok: &str) -> bool {
    let clean = tok.trim_matches(|c| matches!(c, '"' | '\'' | ',' | ';'));
    [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "sk-",
        "AKIA",
        "xoxb-",
        "xoxp-",
    ]
    .iter()
    .any(|prefix| clean.starts_with(prefix))
}

fn redact_uri_userinfo(tok: &str) -> Option<String> {
    let scheme_idx = tok.find("://")?;
    let after_scheme = &tok[scheme_idx + 3..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let (_, host_part) = authority.rsplit_once('@')?;
    let suffix = &after_scheme[authority_end..];
    Some(format!(
        "{}://[REDACTED]@{host_part}{suffix}",
        &tok[..scheme_idx]
    ))
}
