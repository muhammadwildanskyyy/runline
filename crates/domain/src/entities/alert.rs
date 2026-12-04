use super::TunnelKind;

/// Domain-level alert triggers surfaced as native macOS notifications or HUD banners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertKind {
    ContainerCrashed {
        container_id: String,
        container_name: String,
        exit_code: i64,
    },
    ContainerOomKilled {
        container_id: String,
        container_name: String,
    },
    TunnelDropped {
        kind: TunnelKind,
        target: String,
    },
    IdleContainerOnBattery {
        container_name: String,
        idle_hours: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertEvent {
    pub id: String,
    pub kind: AlertKind,
    pub title: String,
    pub body: String,
    pub container_id: Option<String>,
}
