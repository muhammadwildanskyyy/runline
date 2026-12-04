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
