use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use runline_domain::ports::ConfigPort;
use runline_domain::{AppConfig, DomainError, DomainResult};

use crate::error::AdapterError;

/// Expands a leading `~` or `~/` path prefix using the provided home directory.
pub fn expand_tilde(input: &str, home: Option<&Path>) -> PathBuf {
    if input == "~" {
        if let Some(home_dir) = home {
            return home_dir.to_path_buf();
        }
    }
    if let Some(rest) = input.strip_prefix("~/") {
        if let Some(home_dir) = home {
            return home_dir.join(rest);
        }
    }
    PathBuf::from(input)
}

/// Resolves `$HOME/.config/runline/config.toml` without requiring external directory crates.
pub fn default_config_path() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home {
        Some(home_dir) => home_dir.join(".config").join("runline").join("config.toml"),
        None => PathBuf::from(".config/runline/config.toml"),
    }
}

/// Filesystem-backed `config.toml` loader implementing `ConfigPort`.
#[derive(Debug, Clone)]
pub struct FsConfigLoader {
    path: PathBuf,
}

impl FsConfigLoader {
    /// Creates a loader pointing to `~/.config/runline/config.toml`.
    pub fn default_user_config() -> Self {
        Self {
            path: default_config_path(),
        }
    }

    /// Creates a loader pointing to a specific path (useful for CLI flags and tests).
    pub fn with_path(path: PathBuf) -> Self {
        Self { path }
    }

    /// Returns the configured path to `config.toml`.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl ConfigPort for FsConfigLoader {
    fn load_config(&self) -> DomainResult<AppConfig> {
        match std::fs::read_to_string(&self.path) {
            Ok(contents) => AppConfig::from_toml_str(&contents),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                tracing::debug!(
                    path = %self.path.display(),
                    "config.toml not found; using built-in defaults"
                );
                Ok(AppConfig::default())
            }
            Err(err) => Err(AdapterError::ConfigIo {
                path: self.path.display().to_string(),
                source: err,
            }
            .into()),
        }
    }

    fn save_config(&self, config: &AppConfig) -> DomainResult<()> {
        config.validate()?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| AdapterError::ConfigIo {
                path: parent.display().to_string(),
                source: err,
            })?;
        }
        let encoded = toml::to_string_pretty(config).map_err(|err| {
            DomainError::Config(format!("failed to serialize config.toml: {err}"))
        })?;
        std::fs::write(&self.path, encoded).map_err(|err| AdapterError::ConfigIo {
            path: self.path.display().to_string(),
            source: err,
        })?;
        Ok(())
    }
}
