use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};

/// Root configuration loaded from `~/.config/runline/config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub general: GeneralConfig,
    pub docker: DockerConfig,
    pub ports: PortsConfig,
    pub databases: DatabasesConfig,
    pub llm: LlmConfig,
    pub git: GitConfig,
    pub cicd: CiCdConfig,
    pub presets: BTreeMap<String, Vec<String>>,
}

impl AppConfig {
    /// Parses a TOML configuration document, filling omitted fields with safe defaults,
    /// and validates structural invariants.
    pub fn from_toml_str(raw: &str) -> DomainResult<Self> {
        let parsed: Self = toml::from_str(raw)
            .map_err(|err| DomainError::Config(format!("failed to parse config.toml: {err}")))?;
        parsed.validate()?;
        Ok(parsed)
    }

    /// Validates configuration invariants (such as non-inverted port ranges and GitHub slugs).
    pub fn validate(&self) -> DomainResult<()> {
        for range in &self.ports.ranges {
            if range[0] > range[1] {
                return Err(DomainError::Config(format!(
                    "invalid port range [{}, {}]: start exceeds end",
                    range[0], range[1]
                )));
            }
        }
        for repo in &self.cicd.github.repos {
            validate_github_repo_slug(repo)?;
        }
        Ok(())
    }
}

/// Validates a strict `owner/repo` GitHub repository slug.
/// Rejects path traversal (`.`, `..`), extra path segments, query/fragment delimiters,
/// and characters outside `[A-Za-z0-9._-]`.
pub fn validate_github_repo_slug(raw: &str) -> DomainResult<String> {
    let trimmed = raw.trim();
    let mut parts = trimmed.split('/');
    let (Some(owner), Some(repo), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(DomainError::Config(format!(
            "invalid GitHub repo '{raw}', expected owner/repo"
        )));
    };

    if !is_valid_slug_segment(owner) || !is_valid_slug_segment(repo) {
        return Err(DomainError::Config(format!(
            "invalid GitHub repo '{raw}', expected owner/repo with [A-Za-z0-9._-] characters"
        )));
    }

    Ok(format!("{owner}/{repo}"))
}

fn is_valid_slug_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 100
        && segment != "."
        && segment != ".."
        && segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub terminal: String,
    pub global_hotkey: String,
    pub command_timer_threshold_secs: u64,
    pub idle_container_battery_hours: u64,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            terminal: "iterm2".to_string(),
            global_hotkey: "Cmd+Shift+D".to_string(),
            command_timer_threshold_secs: 10,
            idle_container_battery_hours: 2,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockerConfig {
    pub colima_home: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortsConfig {
    pub ranges: Vec<[u16; 2]>,
    pub include: Vec<u16>,
    pub exclude: Vec<u16>,
}

impl Default for PortsConfig {
    fn default() -> Self {
        Self {
            ranges: vec![[3000, 9000]],
            include: vec![5432, 6379, 27017],
            exclude: Vec::new(),
        }
    }
}

impl PortsConfig {
    /// Returns `true` when `port` is not excluded and falls within `include` or any configured range.
    pub fn matches_port(&self, port: u16) -> bool {
        if self.exclude.contains(&port) {
            return false;
        }
        if self.include.contains(&port) {
            return true;
        }
        self.ranges
            .iter()
            .any(|range| port >= range[0] && port <= range[1])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabasesConfig {
    pub postgres: DatabaseEndpointConfig,
    pub redis: DatabaseEndpointConfig,
    pub mongodb: DatabaseEndpointConfig,
}

impl Default for DatabasesConfig {
    fn default() -> Self {
        Self {
            postgres: DatabaseEndpointConfig {
                enabled: true,
                host: "127.0.0.1".to_string(),
                port: 5432,
            },
            redis: DatabaseEndpointConfig {
                enabled: true,
                host: "127.0.0.1".to_string(),
                port: 6379,
            },
            mongodb: DatabaseEndpointConfig {
                enabled: true,
                host: "127.0.0.1".to_string(),
                port: 27017,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseEndpointConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
}

impl Default for DatabaseEndpointConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "127.0.0.1".to_string(),
            port: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    pub ollama_url: String,
    pub lm_studio_url: String,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            ollama_url: "http://127.0.0.1:11434".to_string(),
            lm_studio_url: "http://127.0.0.1:1234".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitConfig {
    pub scan_dirs: Vec<String>,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            scan_dirs: vec!["~/projects".to_string()],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CiCdConfig {
    pub github: GitHubCiConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitHubCiConfig {
    pub enabled: bool,
    pub repos: Vec<String>,
}
