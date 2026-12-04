use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerState {
    Running,
    Paused,
    Restarting,
    Exited,
    Dead,
    Created,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerHealth {
    Healthy,
    Unhealthy,
    Starting,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerAction {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortBinding {
    pub host_ip: String,
    pub host_port: u16,
    pub container_port: u16,
    pub protocol: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainerStats {
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    pub memory_limit_bytes: u64,
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    pub block_read_bytes: u64,
    pub block_write_bytes: u64,
    pub pids: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Container {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub image: String,
    pub state: ContainerState,
    pub health: ContainerHealth,
    pub compose_project: Option<String>,
    pub ports: Vec<PortBinding>,
    pub stats: Option<ContainerStats>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComposeStack {
    pub project: String,
    pub containers: Vec<Container>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitClassification {
    CleanExit,
    OomKilled,
    Crashed { exit_code: i64 },
}

impl ExitClassification {
    /// Classifies container exit codes, explicitly tagging `137` as `OomKilled`.
    pub fn from_exit_code(exit_code: i64) -> Self {
        match exit_code {
            0 => Self::CleanExit,
            137 => Self::OomKilled,
            code => Self::Crashed { exit_code: code },
        }
    }
}

/// Groups containers by `com.docker.compose.project` (sorted alphabetically),
/// returning `(compose_stacks, standalone_containers)`.
pub fn group_containers_by_compose(
    containers: &[Container],
) -> (Vec<ComposeStack>, Vec<Container>) {
    let mut grouped: BTreeMap<String, Vec<Container>> = BTreeMap::new();
    let mut standalone = Vec::new();

    for container in containers {
        match &container.compose_project {
            Some(project) if !project.trim().is_empty() => {
                grouped
                    .entry(project.clone())
                    .or_default()
                    .push(container.clone());
            }
            _ => standalone.push(container.clone()),
        }
    }

    let stacks = grouped
        .into_iter()
        .map(|(project, mut items)| {
            items.sort_by(|a, b| a.name.cmp(&b.name));
            ComposeStack {
                project,
                containers: items,
            }
        })
        .collect();

    standalone.sort_by(|a, b| a.name.cmp(&b.name));
    (stacks, standalone)
}

/// Evaluates running containers whose idle duration (`cpu_percent < 0.5`) exceeds `threshold_hours`
/// while running on battery power. Returns `(container_name, idle_hours)` pairs.
pub fn evaluate_idle_battery_containers(
    containers: &[Container],
    idle_since_secs: &BTreeMap<String, u64>,
    now_secs: u64,
    threshold_hours: u64,
) -> Vec<(String, u64)> {
    let threshold_secs = threshold_hours.saturating_mul(3600);
    if threshold_secs == 0 {
        return Vec::new();
    }

    let mut flagged = Vec::new();
    for container in containers {
        if container.state != ContainerState::Running {
            continue;
        }
        let is_idle_cpu = container
            .stats
            .as_ref()
            .is_some_and(|stats| stats.cpu_percent < 0.5);
        if !is_idle_cpu {
            continue;
        }
        if let Some(started_idle) = idle_since_secs.get(&container.id) {
            let elapsed = now_secs.saturating_sub(*started_idle);
            if elapsed >= threshold_secs {
                flagged.push((container.name.clone(), elapsed / 3600));
            }
        }
    }
    flagged
}
