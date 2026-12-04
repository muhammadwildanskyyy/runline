use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MemoryPressureLevel {
    #[default]
    Green,
    Yellow,
    Red,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SystemTelemetry {
    pub memory_pressure: MemoryPressureLevel,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub on_battery: bool,
    pub caffeinate_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CiRunState {
    Running,
    Success,
    Failure,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiRepoStatus {
    pub repo: String,
    pub workflow_name: String,
    pub branch: String,
    pub state: CiRunState,
    pub html_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyFileEntry {
    pub name: String,
    pub path: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnpushedCommitEntry {
    pub hash: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitBranchStatus {
    pub name: String,
    pub is_current: bool,
    pub unpushed_commits: u32,
    pub unpushed_commit_items: Vec<UnpushedCommitEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyGitRepo {
    pub path: String,
    pub name: String,
    pub current_branch: String,
    pub uncommitted_files: u32,
    pub unpushed_commits: u32,
    pub dirty_files: Vec<DirtyFileEntry>,
    pub unpushed_commit_items: Vec<UnpushedCommitEntry>,
    pub branches: Vec<GitBranchStatus>,
}
