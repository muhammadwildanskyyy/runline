use std::path::PathBuf;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

use crate::error::ServiceError;

/// Resolves the macOS log directory `~/Library/Logs/Runline`.
pub fn default_log_dir() -> PathBuf {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home_dir) => home_dir.join("Library").join("Logs").join("Runline"),
        None => std::env::temp_dir().join("RunlineLogs"),
    }
}

/// Initializes structured daily rotating file logging (`~/Library/Logs/Runline/runline.log.*`).
///
/// Uses `try_init()` so repeated initializations (for example inside tests) never panic.
pub fn init_logging(custom_log_dir: Option<PathBuf>) -> Result<Option<WorkerGuard>, ServiceError> {
    let log_dir = custom_log_dir.unwrap_or_else(default_log_dir);
    std::fs::create_dir_all(&log_dir).map_err(|source| ServiceError::LoggingIo {
        path: log_dir.display().to_string(),
        source,
    })?;

    let file_appender = tracing_appender::rolling::daily(&log_dir, "runline.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let subscriber = tracing_subscriber::registry().with(env_filter).with(
        fmt::layer()
            .with_ansi(false)
            .with_target(true)
            .with_writer(non_blocking),
    );

    if subscriber.try_init().is_ok() {
        tracing::info!(log_dir = %log_dir.display(), "Runline rotating file logger initialized");
        Ok(Some(guard))
    } else {
        Ok(None)
    }
}
