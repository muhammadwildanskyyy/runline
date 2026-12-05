pub mod error;
pub mod logging;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use runline_domain::entities::{
    ActiveTunnel, AlertEvent, AlertKind, BannerPing, BuildStatus, BuildTimer, CiRunState,
    ContainerAction, ContainerState, DatabaseKind, DockerResourceSettings, DockerResourceUpdate,
    IpcMessage, KillSignal, LlmProvider,
};
use runline_domain::ports::{
    CiProviderPort, ClipboardDecoderPort, ConfigPort, DbProbePort, DockerDaemonEvent,
    DockerEventSink, DockerPort, GitScannerPort, LaunchAgentPort, LlmPort, PortScannerPort,
    SecretStorePort, SystemTelemetryPort, TerminalLauncher,
};
use runline_domain::{
    evaluate_idle_battery_containers, group_containers_by_compose, redact_sensitive_command,
    validate_github_repo_slug, AppConfig, AppSnapshot, DomainError, DomainResult,
    ExitClassification, StatusLevel,
};
use tokio::sync::{broadcast, Mutex, Notify, RwLock};
use tokio_util::sync::CancellationToken;

pub use error::ServiceError;
pub use logging::{default_log_dir, init_logging};

const BROADCAST_CAPACITY: usize = 64;
const GITHUB_SERVICE: &str = "com.runline.github";
const GITHUB_ACCOUNT: &str = "pat";

/// Dependency injection bundle for `RunlineService`.
pub struct ServicePorts {
    pub config: Arc<dyn ConfigPort>,
    pub docker: Arc<dyn DockerPort>,
    pub ports: Arc<dyn PortScannerPort>,
    pub databases: Arc<dyn DbProbePort>,
    pub llm: Arc<dyn LlmPort>,
    pub cicd: Arc<dyn CiProviderPort>,
    pub git: Arc<dyn GitScannerPort>,
    pub decoder: Arc<dyn ClipboardDecoderPort>,
    pub telemetry: Arc<dyn SystemTelemetryPort>,
    pub terminal: Arc<dyn TerminalLauncher>,
    pub secrets: Arc<dyn SecretStorePort>,
    pub launch_agent: Arc<dyn LaunchAgentPort>,
}

/// Canonical application state protected by `tokio::sync::RwLock`.
#[derive(Debug, Clone)]
pub struct AppState {
    pub config: AppConfig,
    pub snapshot: AppSnapshot,
    pub previous_tunnels: Vec<ActiveTunnel>,
    pub idle_since_secs: BTreeMap<String, u64>,
    pub alerted_idle_ids: BTreeSet<String>,
    pub manual_caffeinate: bool,
    pub build_caffeinate: bool,
    pub build_generation: u64,
    pub ping_generation: u64,
}

struct ServiceDockerEventSink {
    tx: tokio::sync::mpsc::Sender<DockerDaemonEvent>,
}

impl DockerEventSink for ServiceDockerEventSink {
    fn on_event(&self, event: DockerDaemonEvent) {
        let _ = self.tx.try_send(event);
    }
}

/// Core application service orchestrating adapters, event streams, timers, and UI broadcasts.
pub struct RunlineService {
    ports: ServicePorts,
    state: RwLock<AppState>,
    config_write_lock: Mutex<()>,
    tx: broadcast::Sender<AppSnapshot>,
    alert_tx: broadcast::Sender<AlertEvent>,
    expand_notify: Notify,
    cancel_token: CancellationToken,
}

impl RunlineService {
    /// Initializes `RunlineService` by loading configuration from `ports.config` and building the initial snapshot.
    pub fn new(
        ports: ServicePorts,
        cancel_token: CancellationToken,
    ) -> Result<Arc<Self>, ServiceError> {
        let config = ports.config.load_config()?;
        Self::new_with_config(ports, config, cancel_token)
    }

    /// Initializes `RunlineService` with an already-loaded `AppConfig` to avoid duplicate startup disk I/O.
    pub fn new_with_config(
        ports: ServicePorts,
        config: AppConfig,
        cancel_token: CancellationToken,
    ) -> Result<Arc<Self>, ServiceError> {
        let version = env!("CARGO_PKG_VERSION").to_string();
        let launch_at_login = ports.launch_agent.is_enabled();
        let github_pat_configured = ports
            .secrets
            .get_secret(GITHUB_SERVICE, GITHUB_ACCOUNT)
            .ok()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty());

        let presets: Vec<(String, Vec<String>)> = config
            .presets
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let initial_snapshot = AppSnapshot {
            status_text: format!("Runline v{version} • Ready ({})", config.general.terminal),
            status_level: StatusLevel::Ok,
            presets,
            terminal_app: config.general.terminal.clone(),
            global_hotkey: config.general.global_hotkey.clone(),
            launch_at_login,
            github_pat_configured,
            version,
            ..AppSnapshot::default()
        };

        let (tx, _rx) = broadcast::channel(BROADCAST_CAPACITY);
        let (alert_tx, _alert_rx) = broadcast::channel(BROADCAST_CAPACITY);

        let state = RwLock::new(AppState {
            config,
            snapshot: initial_snapshot,
            previous_tunnels: Vec::new(),
            idle_since_secs: BTreeMap::new(),
            alerted_idle_ids: BTreeSet::new(),
            manual_caffeinate: false,
            build_caffeinate: false,
            build_generation: 0,
            ping_generation: 0,
        });

        Ok(Arc::new(Self {
            ports,
            state,
            config_write_lock: Mutex::new(()),
            tx,
            alert_tx,
            expand_notify: Notify::new(),
            cancel_token,
        }))
    }

    pub async fn snapshot(&self) -> AppSnapshot {
        self.state.read().await.snapshot.clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AppSnapshot> {
        self.tx.subscribe()
    }

    pub fn subscribe_alerts(&self) -> broadcast::Receiver<AlertEvent> {
        self.alert_tx.subscribe()
    }

    /// Starts reactive Docker events, lazy expanded stats, and adaptive background pollers.
    pub fn start_background_tasks(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        self.spawn_initial_refresh(handle);
        self.spawn_docker_event_loop(handle);
        self.spawn_lazy_stats_loop(handle);
        self.spawn_adaptive_poll_loop(handle);
    }

    fn spawn_initial_refresh(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        let svc = Arc::clone(self);
        handle.spawn(async move {
            svc.refresh_all(false).await;
        });
    }

    fn spawn_docker_event_loop(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        let svc = Arc::clone(self);
        let cancel = self.cancel_token.clone();

        handle.spawn(async move {
            loop {
                if cancel.is_cancelled() {
                    break;
                }

                let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(32);
                let docker = Arc::clone(&svc.ports.docker);
                let watch_cancel = cancel.clone();

                let watcher = tokio::spawn(async move {
                    let sink = Box::new(ServiceDockerEventSink { tx: event_tx });
                    tokio::select! {
                        _ = watch_cancel.cancelled() => {}
                        res = docker.watch_events(sink) => {
                            if let Err(err) = res {
                                tracing::debug!(error = %err, "docker event stream ended");
                            }
                        }
                    }
                });

                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            watcher.abort();
                            return;
                        }
                        maybe_evt = event_rx.recv() => {
                            match maybe_evt {
                                Some(DockerDaemonEvent::ContainerChanged) => {
                                    let expanded = svc.state.read().await.snapshot.hud_expanded;
                                    svc.refresh_docker(expanded).await;
                                }
                                Some(DockerDaemonEvent::ContainerDied {
                                    container_id,
                                    container_name,
                                    exit_code,
                                }) => {
                                    svc.handle_container_died(container_id, container_name, exit_code).await;
                                    let expanded = svc.state.read().await.snapshot.hud_expanded;
                                    svc.refresh_docker(expanded).await;
                                }
                                None => break,
                            }
                        }
                    }
                }

                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
        });
    }

    fn spawn_lazy_stats_loop(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        let svc = Arc::clone(self);
        let cancel = self.cancel_token.clone();

        handle.spawn(async move {
            loop {
                let is_expanded = svc.state.read().await.snapshot.hud_expanded;
                if !is_expanded {
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = svc.expand_notify.notified() => continue,
                    }
                }

                svc.refresh_docker(true).await;

                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        });
    }

    fn spawn_adaptive_poll_loop(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        let svc = Arc::clone(self);
        let cancel = self.cancel_token.clone();

        handle.spawn(async move {
            let mut tick_count: u64 = 0;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                }
                tick_count = tick_count.saturating_add(1);

                if !svc.state.read().await.snapshot.hud_expanded {
                    svc.refresh_docker(false).await;
                }
                svc.refresh_ports_and_telemetry().await;
                if tick_count % 2 == 0 {
                    svc.refresh_databases_and_llms().await;
                }
                let (pat_configured, has_running_ci) = {
                    let guard = svc.state.read().await;
                    let running = guard
                        .snapshot
                        .ci_statuses
                        .iter()
                        .any(|s| s.state == CiRunState::Running);
                    (guard.snapshot.github_pat_configured, running)
                };
                let cicd_tick_mod = if pat_configured && has_running_ci {
                    1
                } else if pat_configured {
                    2
                } else {
                    4
                };
                if tick_count % cicd_tick_mod == 0 {
                    svc.refresh_git_and_cicd().await;
                }
            }
        });
    }

    pub async fn refresh_all(&self, include_stats: bool) {
        self.refresh_docker(include_stats).await;
        self.refresh_ports_and_telemetry().await;
        self.refresh_databases_and_llms().await;
        self.refresh_git_and_cicd().await;
    }

    pub async fn refresh_docker(&self, include_stats: bool) {
        let available = self.ports.docker.is_available().await;
        let containers = if available {
            match self.ports.docker.list_containers(include_stats).await {
                Ok(list) => list,
                Err(err) => {
                    tracing::warn!(error = %err, "failed to list Docker containers");
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };

        let running_count = u32::try_from(
            containers
                .iter()
                .filter(|c| c.state == ContainerState::Running)
                .count(),
        )
        .unwrap_or(u32::MAX);
        let unhealthy_count = u32::try_from(
            containers
                .iter()
                .filter(|c| {
                    c.health == runline_domain::entities::ContainerHealth::Unhealthy
                        || c.state == ContainerState::Restarting
                })
                .count(),
        )
        .unwrap_or(u32::MAX);

        let (compose_stacks, standalone_containers) = group_containers_by_compose(&containers);

        let mut maybe_idle_alerts = Vec::new();
        let next_snapshot = {
            let mut guard = self.state.write().await;
            let now_secs = current_epoch_secs();
            update_idle_tracking(&mut guard.idle_since_secs, &containers, now_secs);

            if guard.snapshot.telemetry.on_battery {
                let threshold_hours = guard.config.general.idle_container_battery_hours;
                let flagged = evaluate_idle_battery_containers(
                    &containers,
                    &guard.idle_since_secs,
                    now_secs,
                    threshold_hours,
                );
                for (name, hours) in flagged {
                    if guard.alerted_idle_ids.insert(name.clone()) {
                        maybe_idle_alerts.push(AlertEvent {
                            id: format!("idle-{name}"),
                            kind: AlertKind::IdleContainerOnBattery {
                                container_name: name.clone(),
                                idle_hours: hours,
                            },
                            title: "Idle Container on Battery".to_string(),
                            body: format!(
                                "Container '{name}' has been idle for {hours}h+ on battery."
                            ),
                            container_id: None,
                        });
                    }
                }
            } else {
                guard.alerted_idle_ids.clear();
            }

            let prev = guard.snapshot.clone();
            guard.snapshot.docker_available = available;
            guard.snapshot.running_containers = running_count;
            guard.snapshot.unhealthy_containers = unhealthy_count;
            guard.snapshot.containers = containers;
            guard.snapshot.compose_stacks = compose_stacks;
            guard.snapshot.standalone_containers = standalone_containers;
            recompute_summary_status(&mut guard.snapshot);

            if guard.snapshot != prev {
                Some(guard.snapshot.clone())
            } else {
                None
            }
        };

        for alert in maybe_idle_alerts {
            let _ = self.alert_tx.send(alert);
        }
        if let Some(snap) = next_snapshot {
            let _ = self.tx.send(snap);
        }
    }

    pub async fn refresh_ports_and_telemetry(&self) {
        let ports_cfg = self.state.read().await.config.ports.clone();
        let (ports_res, tunnels_res, telemetry_res) = tokio::join!(
            self.ports.ports.scan_listening_ports(&ports_cfg),
            self.ports.ports.scan_tunnels(),
            self.ports.telemetry.read_telemetry(),
        );

        let next_snapshot = {
            let mut guard = self.state.write().await;
            let prev = guard.snapshot.clone();

            if let Ok(ports) = ports_res {
                guard.snapshot.ports = ports;
            }
            if let Ok(tunnels) = tunnels_res {
                guard.previous_tunnels = tunnels.clone();
                guard.snapshot.tunnels = tunnels;
            }
            if let Ok(telemetry) = telemetry_res {
                guard.snapshot.telemetry = telemetry;
            }
            recompute_summary_status(&mut guard.snapshot);

            if guard.snapshot != prev {
                Some(guard.snapshot.clone())
            } else {
                None
            }
        };

        if let Some(snap) = next_snapshot {
            let _ = self.tx.send(snap);
        }
    }

    pub async fn refresh_databases_and_llms(&self) {
        let (db_cfg, llm_cfg) = {
            let guard = self.state.read().await;
            (guard.config.databases.clone(), guard.config.llm.clone())
        };
        let (db_res, llm_res) = tokio::join!(
            self.ports.databases.probe_all(&db_cfg),
            self.ports.llm.list_loaded_models(&llm_cfg),
        );

        let next_snapshot = {
            let mut guard = self.state.write().await;
            let prev = guard.snapshot.clone();
            if let Ok(dbs) = db_res {
                guard.snapshot.databases = dbs;
            }
            if let Ok(models) = llm_res {
                guard.snapshot.llm_models = models;
            }
            if guard.snapshot != prev {
                Some(guard.snapshot.clone())
            } else {
                None
            }
        };

        if let Some(snap) = next_snapshot {
            let _ = self.tx.send(snap);
        }
    }

    pub async fn refresh_git_and_cicd(&self) {
        let (git_cfg, cicd_cfg) = {
            let guard = self.state.read().await;
            (guard.config.git.clone(), guard.config.cicd.github.clone())
        };

        let git_fut = self.ports.git.scan_dirty_repos(&git_cfg);
        let ci_fut = async {
            if cicd_cfg.enabled && !cicd_cfg.repos.is_empty() {
                self.ports.cicd.fetch_repo_statuses(&cicd_cfg.repos).await
            } else {
                Ok(Vec::new())
            }
        };

        let (git_res, ci_res) = tokio::join!(git_fut, ci_fut);
        let secrets = Arc::clone(&self.ports.secrets);
        let pat_configured = tokio::task::spawn_blocking(move || {
            secrets
                .get_secret(GITHUB_SERVICE, GITHUB_ACCOUNT)
                .ok()
                .flatten()
                .is_some_and(|s| !s.trim().is_empty())
        })
        .await
        .unwrap_or(false);

        let next_snapshot = {
            let mut guard = self.state.write().await;
            let prev = guard.snapshot.clone();
            if let Ok(dirty) = git_res {
                guard.snapshot.dirty_repos = dirty;
            }
            if let Ok(ci) = ci_res {
                guard.snapshot.ci_statuses = ci;
            }
            guard.snapshot.github_pat_configured = pat_configured;
            recompute_summary_status(&mut guard.snapshot);

            if guard.snapshot != prev {
                Some(guard.snapshot.clone())
            } else {
                None
            }
        };

        if let Some(snap) = next_snapshot {
            let _ = self.tx.send(snap);
        }
    }

    async fn handle_container_died(
        &self,
        container_id: String,
        container_name: String,
        exit_code: i64,
    ) {
        match ExitClassification::from_exit_code(exit_code) {
            ExitClassification::CleanExit => {}
            ExitClassification::OomKilled => {
                let _ = self.alert_tx.send(AlertEvent {
                    id: format!("oom-{container_id}"),
                    kind: AlertKind::ContainerOomKilled {
                        container_id: container_id.clone(),
                        container_name: container_name.clone(),
                    },
                    title: format!("Container OOM Killed: {container_name}"),
                    body: "Exited with code 137 (Out Of Memory).".to_string(),
                    container_id: Some(container_id),
                });
            }
            ExitClassification::Crashed { exit_code } => {
                let _ = self.alert_tx.send(AlertEvent {
                    id: format!("crash-{container_id}-{exit_code}"),
                    kind: AlertKind::ContainerCrashed {
                        container_id: container_id.clone(),
                        container_name: container_name.clone(),
                        exit_code,
                    },
                    title: format!("Container Crashed: {container_name}"),
                    body: format!("Exited unexpectedly with exit code {exit_code}."),
                    container_id: Some(container_id),
                });
            }
        }
    }

    /// Processes NDJSON IPC events from the `zsh` hook or `runline ping`.
    pub async fn process_ipc_message(
        self: &Arc<Self>,
        handle: &tokio::runtime::Handle,
        msg: IpcMessage,
    ) {
        match msg {
            IpcMessage::CommandStarted {
                id,
                command,
                cwd,
                started_at_epoch_ms,
            } => {
                let sanitized_command = redact_sensitive_command(&command);
                let threshold_secs = self
                    .state
                    .read()
                    .await
                    .config
                    .general
                    .command_timer_threshold_secs;
                let generation = {
                    let mut guard = self.state.write().await;
                    guard.build_generation = guard.build_generation.saturating_add(1);
                    guard.snapshot.active_build = Some(BuildTimer {
                        id: id.clone(),
                        command: sanitized_command,
                        cwd,
                        started_at_epoch_ms,
                        elapsed_secs: 0,
                        status: BuildStatus::Running,
                    });
                    guard.build_generation
                };

                let svc = Arc::clone(self);
                let cancel = self.cancel_token.clone();
                handle.spawn(async move {
                    let mut elapsed: u64 = 0;
                    loop {
                        tokio::select! {
                            _ = cancel.cancelled() => break,
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        }
                        elapsed = elapsed.saturating_add(1);

                        let mut activate_caffeinate = false;
                        let broadcast_snap = {
                            let mut guard = svc.state.write().await;
                            if guard.build_generation != generation {
                                break;
                            }
                            let Some(build) = guard.snapshot.active_build.as_mut() else {
                                break;
                            };
                            if build.id != id || build.status != BuildStatus::Running {
                                break;
                            }
                            build.elapsed_secs = elapsed;
                            if elapsed >= threshold_secs {
                                if !guard.build_caffeinate {
                                    guard.build_caffeinate = true;
                                    activate_caffeinate = true;
                                }
                                Some(guard.snapshot.clone())
                            } else {
                                None
                            }
                        };

                        if activate_caffeinate {
                            let _ = svc
                                .ports
                                .telemetry
                                .set_caffeinate(true, "Runline active command")
                                .await;
                            if !svc.state.read().await.snapshot.hud_expanded {
                                svc.refresh_docker(false).await;
                            }
                            svc.refresh_ports_and_telemetry().await;
                        }
                        if let Some(snap) = broadcast_snap {
                            let _ = svc.tx.send(snap);
                        }
                    }
                });
            }
            IpcMessage::CommandFinished {
                id,
                exit_code,
                duration_secs,
            } => {
                let (threshold_secs, should_release_caffeinate, snap_to_send, generation) = {
                    let mut guard = self.state.write().await;
                    let threshold = guard.config.general.command_timer_threshold_secs;
                    let release = guard.build_caffeinate && !guard.manual_caffeinate;
                    guard.build_caffeinate = false;
                    guard.build_generation = guard.build_generation.saturating_add(1);
                    let generation = guard.build_generation;

                    let next = if let Some(build) = guard.snapshot.active_build.as_mut() {
                        if build.id == id {
                            build.elapsed_secs = duration_secs.max(build.elapsed_secs);
                            build.status = if exit_code == 0 {
                                BuildStatus::Succeeded
                            } else {
                                BuildStatus::Failed { exit_code }
                            };
                            if build.elapsed_secs >= threshold {
                                Some(guard.snapshot.clone())
                            } else {
                                guard.snapshot.active_build = None;
                                Some(guard.snapshot.clone())
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    (threshold, release, next, generation)
                };

                if should_release_caffeinate {
                    let _ = self.ports.telemetry.set_caffeinate(false, "").await;
                    self.refresh_ports_and_telemetry().await;
                }

                if let Some(snap) = snap_to_send {
                    let has_visible_flash = snap
                        .active_build
                        .as_ref()
                        .is_some_and(|b| b.elapsed_secs >= threshold_secs);
                    let _ = self.tx.send(snap);

                    if has_visible_flash {
                        let svc = Arc::clone(self);
                        let cancel = self.cancel_token.clone();
                        handle.spawn(async move {
                            tokio::select! {
                                _ = cancel.cancelled() => return,
                                _ = tokio::time::sleep(Duration::from_secs(6)) => {}
                            }
                            let cleared = {
                                let mut guard = svc.state.write().await;
                                if guard.build_generation == generation {
                                    guard.snapshot.active_build = None;
                                    Some(guard.snapshot.clone())
                                } else {
                                    None
                                }
                            };
                            if let Some(s) = cleared {
                                let _ = svc.tx.send(s);
                            }
                        });
                    }
                }
            }
            IpcMessage::CustomPing { message, level } => {
                let parsed_level = match level.to_ascii_lowercase().as_str() {
                    "warn" | "warning" => StatusLevel::Warn,
                    "error" | "err" => StatusLevel::Error,
                    _ => StatusLevel::Ok,
                };
                self.record_ping_with_auto_clear(handle, message, parsed_level)
                    .await;
            }
        }
    }

    pub async fn record_ping_with_auto_clear(
        self: &Arc<Self>,
        handle: &tokio::runtime::Handle,
        message: String,
        level: StatusLevel,
    ) {
        let generation = {
            let mut guard = self.state.write().await;
            guard.ping_generation = guard.ping_generation.saturating_add(1);
            let gen_id = guard.ping_generation;
            guard.snapshot.latest_ping = Some(BannerPing {
                message: message.clone(),
                level,
                timestamp_epoch_ms: current_epoch_ms(),
            });
            guard.snapshot.status_text = message;
            guard.snapshot.status_level = level;
            let _ = self.tx.send(guard.snapshot.clone());
            gen_id
        };

        let svc = Arc::clone(self);
        let cancel = self.cancel_token.clone();
        handle.spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(6)) => {}
            }
            let next = {
                let mut guard = svc.state.write().await;
                if guard.ping_generation == generation {
                    guard.snapshot.latest_ping = None;
                    recompute_summary_status(&mut guard.snapshot);
                    Some(guard.snapshot.clone())
                } else {
                    None
                }
            };
            if let Some(snap) = next {
                let _ = svc.tx.send(snap);
            }
        });
    }

    pub async fn record_ping(&self, message: String, level: StatusLevel) -> AppSnapshot {
        let timestamp_epoch_ms = current_epoch_ms();
        let updated = {
            let mut guard = self.state.write().await;
            guard.snapshot.status_text = message.clone();
            guard.snapshot.status_level = level;
            guard.snapshot.latest_ping = Some(BannerPing {
                message,
                level,
                timestamp_epoch_ms,
            });
            guard.snapshot.clone()
        };
        let _ = self.tx.send(updated.clone());
        updated
    }

    pub async fn set_hud_expanded(&self, expanded: bool) -> AppSnapshot {
        let updated = {
            let mut guard = self.state.write().await;
            if guard.snapshot.hud_expanded == expanded {
                return guard.snapshot.clone();
            }
            guard.snapshot.hud_expanded = expanded;
            guard.snapshot.clone()
        };
        if expanded {
            self.expand_notify.notify_one();
        }
        let _ = self.tx.send(updated.clone());
        updated
    }

    pub async fn container_action(
        &self,
        container_id: &str,
        action: ContainerAction,
    ) -> DomainResult<()> {
        let safe_id = validate_docker_identifier(container_id)?;
        self.ports.docker.perform_action(&safe_id, action).await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(())
    }

    pub async fn remove_container(&self, container_id: &str, force: bool) -> DomainResult<()> {
        let safe_id = validate_docker_identifier(container_id)?;
        self.ports.docker.remove_container(&safe_id, force).await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(())
    }

    pub async fn stack_action(&self, project: &str, action: ContainerAction) -> DomainResult<()> {
        let safe_project = validate_docker_identifier(project)?;
        self.ports
            .docker
            .stack_action(&safe_project, action)
            .await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(())
    }

    pub async fn remove_stack(&self, project: &str, force: bool) -> DomainResult<u32> {
        let safe_project = validate_docker_identifier(project)?;
        let removed = self.ports.docker.remove_stack(&safe_project, force).await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(removed)
    }

    pub async fn prune_unused(&self) -> DomainResult<u64> {
        let bytes = self.ports.docker.prune_unused().await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(bytes)
    }

    pub async fn get_docker_resource_settings(&self) -> DomainResult<DockerResourceSettings> {
        self.ports.docker.get_resource_settings().await
    }

    pub async fn update_docker_resource_settings(
        &self,
        update: DockerResourceUpdate,
    ) -> DomainResult<DockerResourceSettings> {
        let updated = self.ports.docker.update_resource_settings(&update).await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(updated)
    }

    pub async fn update_container_resources(
        &self,
        container_id: &str,
        cpu_cores: f64,
        memory_mb: u64,
    ) -> DomainResult<()> {
        let safe_id = validate_docker_identifier(container_id)?;
        self.ports
            .docker
            .update_container_resources(&safe_id, cpu_cores, memory_mb)
            .await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(())
    }

    pub async fn prune_build_cache(&self) -> DomainResult<u64> {
        self.ports.docker.prune_build_cache().await
    }

    pub async fn control_docker_desktop(&self, action: ContainerAction) -> DomainResult<()> {
        self.ports.docker.control_docker_desktop(action).await?;
        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(())
    }

    pub async fn fetch_container_logs(
        &self,
        container_id: &str,
        tail_lines: usize,
    ) -> DomainResult<Vec<String>> {
        let safe_id = validate_docker_identifier(container_id)?;
        self.ports.docker.fetch_logs(&safe_id, tail_lines).await
    }

    pub async fn open_container_shell(&self, container_id: &str) -> DomainResult<()> {
        let safe_id = validate_docker_identifier(container_id)?;
        let cmd = format!("docker exec -it {safe_id} sh");
        self.ports.terminal.open_command_tab(&cmd).await
    }

    pub async fn open_container_logs_terminal(&self, container_id: &str) -> DomainResult<()> {
        let safe_id = validate_docker_identifier(container_id)?;
        let cmd = format!("docker logs -f --tail 100 {safe_id}");
        self.ports.terminal.open_command_tab(&cmd).await
    }

    pub async fn kill_port(&self, pid: u32, force: bool) -> DomainResult<()> {
        let signal = if force {
            KillSignal::ForceKill
        } else {
            KillSignal::Terminate
        };
        self.ports.ports.kill_process(pid, signal).await?;
        tokio::time::sleep(Duration::from_millis(120)).await;
        self.refresh_ports_and_telemetry().await;
        Ok(())
    }

    pub async fn get_database_uri(&self, kind: DatabaseKind) -> DomainResult<String> {
        let db_cfg = self.state.read().await.config.databases.clone();
        self.ports.databases.get_connection_uri(&db_cfg, kind).await
    }

    pub async fn flush_redis(&self, host: &str, port: u16) -> DomainResult<()> {
        let redis_cfg = self.state.read().await.config.databases.redis.clone();
        if !redis_cfg.enabled || redis_cfg.host != host || redis_cfg.port != port {
            return Err(DomainError::InvalidInput(format!(
                "refusing Redis FLUSHALL for unconfigured endpoint {host}:{port}"
            )));
        }
        self.ports.databases.flush_redis(host, port).await?;
        self.refresh_databases_and_llms().await;
        Ok(())
    }

    pub async fn unload_llm(&self, provider: LlmProvider, model_name: &str) -> DomainResult<()> {
        let llm_cfg = self.state.read().await.config.llm.clone();
        self.ports
            .llm
            .unload_model(&llm_cfg, provider, model_name)
            .await?;
        self.refresh_databases_and_llms().await;
        Ok(())
    }

    pub async fn inspect_clipboard(&self, text: &str) -> AppSnapshot {
        let decoded = self.ports.decoder.decode_text(text);
        let updated = {
            let mut guard = self.state.write().await;
            guard.snapshot.decoded_clip = decoded;
            guard.snapshot.clone()
        };
        let _ = self.tx.send(updated.clone());
        updated
    }

    pub async fn dismiss_decoded_clip(&self) -> AppSnapshot {
        let updated = {
            let mut guard = self.state.write().await;
            guard.snapshot.decoded_clip = None;
            guard.snapshot.clone()
        };
        let _ = self.tx.send(updated.clone());
        updated
    }

    pub async fn set_manual_caffeinate(&self, active: bool) -> DomainResult<()> {
        self.ports
            .telemetry
            .set_caffeinate(active, "Runline manual caffeinate")
            .await?;
        {
            let mut guard = self.state.write().await;
            guard.manual_caffeinate = active;
        }
        self.refresh_ports_and_telemetry().await;
        Ok(())
    }

    /// Checks whether any previously tracked tunnels disappeared after macOS wake from sleep.
    pub async fn notify_system_wake(&self) {
        let prev_tunnels = self.state.read().await.previous_tunnels.clone();
        let Ok(current) = self.ports.ports.scan_tunnels().await else {
            return;
        };

        for prev in prev_tunnels {
            let still_alive = current
                .iter()
                .any(|cur| cur.kind == prev.kind && cur.target == prev.target);
            if !still_alive {
                let _ = self.alert_tx.send(AlertEvent {
                    id: format!("tunnel-drop-{}-{}", prev.pid, prev.target),
                    kind: AlertKind::TunnelDropped {
                        kind: prev.kind,
                        target: prev.target.clone(),
                    },
                    title: "Tunnel Dropped After Wake".to_string(),
                    body: format!("Tunnel '{}' is no longer active.", prev.target),
                    container_id: None,
                });
            }
        }

        self.refresh_ports_and_telemetry().await;
    }

    pub async fn run_preset(&self, preset_name: &str, start: bool) -> DomainResult<()> {
        let targets = {
            let guard = self.state.read().await;
            guard
                .config
                .presets
                .get(preset_name)
                .cloned()
                .ok_or_else(|| DomainError::Config(format!("unknown preset '{preset_name}'")))?
        };

        let action = if start {
            ContainerAction::Start
        } else {
            ContainerAction::Stop
        };

        let current_containers = self.state.read().await.snapshot.containers.clone();
        for target in targets {
            let is_stack = current_containers
                .iter()
                .any(|c| c.compose_project.as_deref() == Some(target.as_str()));
            if is_stack {
                self.ports.docker.stack_action(&target, action).await?;
            } else {
                self.ports.docker.perform_action(&target, action).await?;
            }
        }

        let expanded = self.state.read().await.snapshot.hud_expanded;
        self.refresh_docker(expanded).await;
        Ok(())
    }

    pub async fn save_github_pat(&self, token: &str) -> DomainResult<()> {
        let trimmed = token.trim().to_string();
        if trimmed.is_empty() {
            return Err(DomainError::InvalidInput(
                "GitHub PAT cannot be empty".to_string(),
            ));
        }
        let secrets = Arc::clone(&self.ports.secrets);
        tokio::task::spawn_blocking(move || {
            secrets.set_secret(GITHUB_SERVICE, GITHUB_ACCOUNT, &trimmed)
        })
        .await
        .map_err(|err| DomainError::SecretStore(format!("secret task failed: {err}")))??;
        self.refresh_git_and_cicd().await;
        Ok(())
    }

    pub async fn delete_github_pat(&self) -> DomainResult<()> {
        let secrets = Arc::clone(&self.ports.secrets);
        tokio::task::spawn_blocking(move || secrets.delete_secret(GITHUB_SERVICE, GITHUB_ACCOUNT))
            .await
            .map_err(|err| {
                DomainError::SecretStore(format!("secret delete task failed: {err}"))
            })??;
        self.refresh_git_and_cicd().await;
        Ok(())
    }

    pub async fn get_git_ci_config(&self) -> (Vec<String>, Vec<String>) {
        let guard = self.state.read().await;
        (
            guard.config.cicd.github.repos.clone(),
            guard.config.git.scan_dirs.clone(),
        )
    }

    pub async fn update_git_ci_config(
        &self,
        github_repos: Vec<String>,
        scan_dirs: Vec<String>,
    ) -> DomainResult<AppSnapshot> {
        let clean_repos = normalize_github_repos(github_repos)?;
        let clean_scan_dirs = normalize_unique_entries(scan_dirs);

        let _cfg_lock = self.config_write_lock.lock().await;
        let mut next_cfg = self.state.read().await.config.clone();
        next_cfg.cicd.github.repos = clean_repos;
        next_cfg.cicd.github.enabled = !next_cfg.cicd.github.repos.is_empty();
        next_cfg.git.scan_dirs = clean_scan_dirs;

        let cfg_port = Arc::clone(&self.ports.config);
        let cfg_to_save = next_cfg.clone();
        tokio::task::spawn_blocking(move || cfg_port.save_config(&cfg_to_save))
            .await
            .map_err(|err| DomainError::Config(format!("config save task failed: {err}")))??;

        {
            let mut guard = self.state.write().await;
            guard.config = next_cfg;
        }

        self.refresh_git_and_cicd().await;
        let snapshot = self.state.read().await.snapshot.clone();
        let _ = self.tx.send(snapshot.clone());
        Ok(snapshot)
    }

    pub async fn set_launch_at_login(&self, enabled: bool) -> DomainResult<AppSnapshot> {
        let launch_agent = Arc::clone(&self.ports.launch_agent);
        let actual = tokio::task::spawn_blocking(move || -> DomainResult<bool> {
            launch_agent.set_enabled(enabled)?;
            Ok(launch_agent.is_enabled())
        })
        .await
        .map_err(|err| DomainError::Telemetry(format!("launch agent task failed: {err}")))??;

        let updated = {
            let mut guard = self.state.write().await;
            guard.snapshot.launch_at_login = actual;
            guard.snapshot.clone()
        };
        let _ = self.tx.send(updated.clone());
        Ok(updated)
    }

    pub fn spawn_state_forwarder<F>(&self, handle: &tokio::runtime::Handle, mut on_change: F)
    where
        F: FnMut(AppSnapshot) + Send + 'static,
    {
        let mut rx = self.subscribe();
        let cancel = self.cancel_token.clone();

        handle.spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    recv = rx.recv() => {
                        match recv {
                            Ok(snapshot) => on_change(snapshot),
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                tracing::warn!(skipped, "state forwarder lagged");
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
    }

    pub fn spawn_alert_forwarder<F>(&self, handle: &tokio::runtime::Handle, mut on_alert: F)
    where
        F: FnMut(AlertEvent) + Send + 'static,
    {
        let mut rx = self.subscribe_alerts();
        let cancel = self.cancel_token.clone();

        handle.spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    recv = rx.recv() => {
                        match recv {
                            Ok(alert) => on_alert(alert),
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                tracing::warn!(skipped, "alert forwarder lagged");
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
    }

    pub fn shutdown(&self) {
        self.cancel_token.cancel();
    }
}

fn normalize_github_repos(items: Vec<String>) -> DomainResult<Vec<String>> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let stripped = trimmed
            .trim_start_matches("https://github.com/")
            .trim_start_matches("http://github.com/")
            .trim_start_matches("github.com/")
            .trim_matches('/');
        let without_git = stripped.strip_suffix(".git").unwrap_or(stripped);
        let normalized = validate_github_repo_slug(without_git).map_err(|_| {
            DomainError::InvalidInput(format!(
                "invalid GitHub repo '{trimmed}', expected owner/repo"
            ))
        })?;
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    Ok(out)
}

fn normalize_unique_entries(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim().to_string();
        if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
            out.push(trimmed);
        }
    }
    out
}

fn validate_docker_identifier(token: &str) -> DomainResult<String> {
    let trimmed = token.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(DomainError::InvalidInput(format!(
            "unsafe container or stack identifier '{token}'"
        )));
    }
    Ok(trimmed.to_string())
}

fn update_idle_tracking(
    idle_since: &mut BTreeMap<String, u64>,
    containers: &[runline_domain::entities::Container],
    now_secs: u64,
) {
    let active_ids: BTreeSet<String> = containers.iter().map(|c| c.id.clone()).collect();
    idle_since.retain(|id, _| active_ids.contains(id));

    for container in containers {
        if container.state != ContainerState::Running {
            idle_since.remove(&container.id);
            continue;
        }
        if let Some(stats) = &container.stats {
            if stats.cpu_percent < 0.5 {
                idle_since.entry(container.id.clone()).or_insert(now_secs);
            } else {
                idle_since.remove(&container.id);
            }
        }
    }
}

fn recompute_summary_status(snapshot: &mut AppSnapshot) {
    if let Some(ping) = &snapshot.latest_ping {
        snapshot.status_text = ping.message.clone();
        snapshot.status_level = ping.level;
        return;
    }

    if snapshot.unhealthy_containers > 0 {
        snapshot.status_level = StatusLevel::Warn;
    } else if snapshot.telemetry.memory_pressure
        == runline_domain::entities::MemoryPressureLevel::Red
    {
        snapshot.status_level = StatusLevel::Error;
    } else if snapshot.telemetry.memory_pressure
        == runline_domain::entities::MemoryPressureLevel::Yellow
    {
        snapshot.status_level = StatusLevel::Warn;
    } else {
        snapshot.status_level = StatusLevel::Ok;
    }

    if snapshot.docker_available {
        if snapshot.unhealthy_containers > 0 {
            snapshot.status_text = format!(
                "{} running • {} unhealthy",
                snapshot.running_containers, snapshot.unhealthy_containers
            );
        } else {
            snapshot.status_text = format!(
                "{} containers • {} ports",
                snapshot.running_containers,
                snapshot.ports.len()
            );
        }
    } else {
        snapshot.status_text = format!("Runline • {} ports", snapshot.ports.len());
    }
}

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use runline_domain::config::{DatabasesConfig, GitConfig, LlmConfig, PortsConfig};
    use runline_domain::entities::{
        ActiveTunnel, CiRepoStatus, Container, ContainerAction, DatabaseKind, DbHealth,
        DecodedClip, DirtyGitRepo, DockerResourceSettings, DockerResourceUpdate, KillSignal,
        LlmModel, LlmProvider, PortProcess, SystemTelemetry, TunnelKind,
    };
    use runline_domain::ports::{
        CiProviderPort, ClipboardDecoderPort, ConfigPort, DbProbePort, DockerEventSink, DockerPort,
        GitScannerPort, LaunchAgentPort, LlmPort, PortScannerPort, SecretStorePort,
        SystemTelemetryPort, TerminalLauncher,
    };
    use runline_domain::{AppConfig, DomainResult, StatusLevel};
    use tokio_util::sync::CancellationToken;

    use super::{init_logging, RunlineService, ServicePorts};

    struct MockConfig(AppConfig);
    impl ConfigPort for MockConfig {
        fn load_config(&self) -> DomainResult<AppConfig> {
            Ok(self.0.clone())
        }
    }

    #[derive(Default)]
    struct MockDocker {
        actions: Mutex<Vec<(String, ContainerAction)>>,
    }
    #[async_trait]
    impl DockerPort for MockDocker {
        async fn is_available(&self) -> bool {
            true
        }
        async fn list_containers(&self, _include_stats: bool) -> DomainResult<Vec<Container>> {
            Ok(Vec::new())
        }
        async fn perform_action(&self, id: &str, action: ContainerAction) -> DomainResult<()> {
            if let Ok(mut guard) = self.actions.lock() {
                guard.push((id.to_string(), action));
            }
            Ok(())
        }
        async fn remove_container(&self, _id: &str, _force: bool) -> DomainResult<()> {
            Ok(())
        }
        async fn stack_action(&self, _project: &str, _action: ContainerAction) -> DomainResult<()> {
            Ok(())
        }
        async fn remove_stack(&self, _project: &str, _force: bool) -> DomainResult<u32> {
            Ok(0)
        }
        async fn prune_unused(&self) -> DomainResult<u64> {
            Ok(0)
        }
        async fn fetch_logs(&self, _id: &str, _tail: usize) -> DomainResult<Vec<String>> {
            Ok(Vec::new())
        }
        async fn watch_events(&self, _sink: Box<dyn DockerEventSink>) -> DomainResult<()> {
            Ok(())
        }
        async fn get_resource_settings(&self) -> DomainResult<DockerResourceSettings> {
            Ok(DockerResourceSettings::default())
        }
        async fn update_resource_settings(
            &self,
            _update: &DockerResourceUpdate,
        ) -> DomainResult<DockerResourceSettings> {
            Ok(DockerResourceSettings::default())
        }
        async fn update_container_resources(
            &self,
            _container_id: &str,
            _cpu_cores: f64,
            _memory_mb: u64,
        ) -> DomainResult<()> {
            Ok(())
        }
        async fn prune_build_cache(&self) -> DomainResult<u64> {
            Ok(0)
        }
        async fn control_docker_desktop(&self, _action: ContainerAction) -> DomainResult<()> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct MockPortScanner {
        tunnels: Mutex<Vec<ActiveTunnel>>,
    }
    #[async_trait]
    impl PortScannerPort for MockPortScanner {
        async fn scan_listening_ports(&self, _f: &PortsConfig) -> DomainResult<Vec<PortProcess>> {
            Ok(Vec::new())
        }
        async fn scan_tunnels(&self) -> DomainResult<Vec<ActiveTunnel>> {
            Ok(self.tunnels.lock().map(|g| g.clone()).unwrap_or_default())
        }
        async fn kill_process(&self, _pid: u32, _s: KillSignal) -> DomainResult<()> {
            Ok(())
        }
    }

    struct MockDb;
    #[async_trait]
    impl DbProbePort for MockDb {
        async fn probe_all(&self, _c: &DatabasesConfig) -> DomainResult<Vec<DbHealth>> {
            Ok(Vec::new())
        }
        async fn get_connection_uri(
            &self,
            c: &DatabasesConfig,
            kind: DatabaseKind,
        ) -> DomainResult<String> {
            let ep = match kind {
                DatabaseKind::Postgres => &c.postgres,
                DatabaseKind::Redis => &c.redis,
                DatabaseKind::MongoDb => &c.mongodb,
            };
            Ok(kind.default_uri(&ep.host, ep.port))
        }
        async fn flush_redis(&self, _h: &str, _p: u16) -> DomainResult<()> {
            Ok(())
        }
    }

    struct MockLlm;
    #[async_trait]
    impl LlmPort for MockLlm {
        async fn list_loaded_models(&self, _c: &LlmConfig) -> DomainResult<Vec<LlmModel>> {
            Ok(Vec::new())
        }
        async fn unload_model(
            &self,
            _c: &LlmConfig,
            _p: LlmProvider,
            _m: &str,
        ) -> DomainResult<()> {
            Ok(())
        }
    }

    struct MockCi;
    #[async_trait]
    impl CiProviderPort for MockCi {
        async fn fetch_repo_statuses(&self, _r: &[String]) -> DomainResult<Vec<CiRepoStatus>> {
            Ok(Vec::new())
        }
    }

    struct MockGit;
    #[async_trait]
    impl GitScannerPort for MockGit {
        async fn scan_dirty_repos(&self, _c: &GitConfig) -> DomainResult<Vec<DirtyGitRepo>> {
            Ok(Vec::new())
        }
    }

    struct MockDecoder;
    impl ClipboardDecoderPort for MockDecoder {
        fn decode_text(&self, _i: &str) -> Option<DecodedClip> {
            None
        }
    }

    #[derive(Default)]
    struct MockTelemetry {
        caffeinate_calls: Mutex<Vec<bool>>,
    }
    #[async_trait]
    impl SystemTelemetryPort for MockTelemetry {
        async fn read_telemetry(&self) -> DomainResult<SystemTelemetry> {
            Ok(SystemTelemetry::default())
        }
        async fn set_caffeinate(&self, active: bool, _reason: &str) -> DomainResult<()> {
            if let Ok(mut guard) = self.caffeinate_calls.lock() {
                guard.push(active);
            }
            Ok(())
        }
    }

    struct MockTerminal;
    #[async_trait]
    impl TerminalLauncher for MockTerminal {
        async fn open_command_tab(&self, _cmd: &str) -> DomainResult<()> {
            Ok(())
        }
    }

    struct MockSecrets;
    impl SecretStorePort for MockSecrets {
        fn get_secret(&self, _s: &str, _a: &str) -> DomainResult<Option<String>> {
            Ok(None)
        }
        fn set_secret(&self, _s: &str, _a: &str, _v: &str) -> DomainResult<()> {
            Ok(())
        }
    }

    struct MockLaunchAgent;
    impl LaunchAgentPort for MockLaunchAgent {
        fn is_enabled(&self) -> bool {
            false
        }
        fn set_enabled(&self, _e: bool) -> DomainResult<()> {
            Ok(())
        }
    }

    fn test_ports(
        cfg: AppConfig,
        docker: Arc<MockDocker>,
        scanner: Arc<MockPortScanner>,
        telemetry: Arc<MockTelemetry>,
    ) -> ServicePorts {
        ServicePorts {
            config: Arc::new(MockConfig(cfg)),
            docker,
            ports: scanner,
            databases: Arc::new(MockDb),
            llm: Arc::new(MockLlm),
            cicd: Arc::new(MockCi),
            git: Arc::new(MockGit),
            decoder: Arc::new(MockDecoder),
            telemetry,
            terminal: Arc::new(MockTerminal),
            secrets: Arc::new(MockSecrets),
            launch_agent: Arc::new(MockLaunchAgent),
        }
    }

    #[tokio::test]
    async fn presets_and_build_caffeinate_and_wake_tunnel_alerts_work(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut cfg = AppConfig::default();
        cfg.general.command_timer_threshold_secs = 1;
        cfg.presets.insert(
            "backend".to_string(),
            vec!["pg-dev".to_string(), "redis-dev".to_string()],
        );

        let docker = Arc::new(MockDocker::default());
        let scanner = Arc::new(MockPortScanner::default());
        if let Ok(mut guard) = scanner.tunnels.lock() {
            guard.push(ActiveTunnel {
                pid: 777,
                kind: TunnelKind::SshLocalForward,
                target: "5433:127.0.0.1:5432".to_string(),
                local_port: Some(5433),
                alive: true,
            });
        }
        let telemetry = Arc::new(MockTelemetry::default());

        let cancel = CancellationToken::new();
        let svc = RunlineService::new(
            test_ports(
                cfg,
                Arc::clone(&docker),
                Arc::clone(&scanner),
                Arc::clone(&telemetry),
            ),
            cancel.clone(),
        )?;

        // Preset execution
        svc.run_preset("backend", true).await?;
        let actions = docker.actions.lock().map_err(|e| format!("{e}"))?.clone();
        assert_eq!(
            actions,
            vec![
                ("pg-dev".to_string(), ContainerAction::Start),
                ("redis-dev".to_string(), ContainerAction::Start),
            ]
        );

        // Wake-from-sleep dropped tunnel alert
        svc.refresh_ports_and_telemetry().await;
        if let Ok(mut guard) = scanner.tunnels.lock() {
            guard.clear();
        }
        let mut alert_rx = svc.subscribe_alerts();
        svc.notify_system_wake().await;
        let alert = tokio::time::timeout(Duration::from_secs(1), alert_rx.recv()).await??;
        assert!(alert.title.contains("Tunnel Dropped"));

        // Long build triggers auto-caffeinate after threshold (1s) and releases on finish
        let handle = tokio::runtime::Handle::current();
        svc.process_ipc_message(
            &handle,
            runline_domain::entities::IpcMessage::CommandStarted {
                id: "b1".to_string(),
                command: "cargo build".to_string(),
                cwd: None,
                started_at_epoch_ms: 1000,
            },
        )
        .await;
        tokio::time::sleep(Duration::from_millis(1250)).await;
        svc.process_ipc_message(
            &handle,
            runline_domain::entities::IpcMessage::CommandFinished {
                id: "b1".to_string(),
                exit_code: 0,
                duration_secs: 2,
            },
        )
        .await;

        let caff = telemetry
            .caffeinate_calls
            .lock()
            .map_err(|e| format!("{e}"))?
            .clone();
        assert_eq!(caff, vec![true, false]);

        let ping_snap = svc.record_ping("OK".to_string(), StatusLevel::Ok).await;
        assert_eq!(ping_snap.status_text, "OK");

        svc.shutdown();
        assert!(cancel.is_cancelled());

        // Unconfigured Redis endpoint must be rejected by service flush_redis
        assert!(svc.flush_redis("10.0.0.9", 6379).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn out_of_order_command_finished_does_not_cancel_newer_active_build(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut cfg = AppConfig::default();
        cfg.general.command_timer_threshold_secs = 1;
        let cancel = CancellationToken::new();
        let svc = RunlineService::new(
            test_ports(
                cfg,
                Arc::new(MockDocker::default()),
                Arc::new(MockPortScanner::default()),
                Arc::new(MockTelemetry::default()),
            ),
            cancel.clone(),
        )?;

        let handle = tokio::runtime::Handle::current();
        svc.process_ipc_message(
            &handle,
            runline_domain::entities::IpcMessage::CommandStarted {
                id: "build-new".to_string(),
                command: "cargo build".to_string(),
                cwd: None,
                started_at_epoch_ms: 2000,
            },
        )
        .await;

        // Stale finish event for an older build must be ignored
        svc.process_ipc_message(
            &handle,
            runline_domain::entities::IpcMessage::CommandFinished {
                id: "build-old".to_string(),
                exit_code: 1,
                duration_secs: 5,
            },
        )
        .await;

        let snap = svc.snapshot().await;
        let active = snap
            .active_build
            .ok_or("active_build should still be present")?;
        assert_eq!(active.id, "build-new");
        assert_eq!(
            active.status,
            runline_domain::entities::BuildStatus::Running
        );

        svc.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn docker_actions_reject_invalid_container_and_stack_identifiers(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let cancel = CancellationToken::new();
        let svc = RunlineService::new(
            test_ports(
                AppConfig::default(),
                Arc::new(MockDocker::default()),
                Arc::new(MockPortScanner::default()),
                Arc::new(MockTelemetry::default()),
            ),
            cancel,
        )?;

        for bad in ["", "   ", "../evil", "foo/bar", "id?force=1", "a b"] {
            assert!(svc
                .container_action(bad, ContainerAction::Start)
                .await
                .is_err());
            assert!(svc.remove_container(bad, false).await.is_err());
            assert!(svc.stack_action(bad, ContainerAction::Stop).await.is_err());
            assert!(svc.remove_stack(bad, false).await.is_err());
            assert!(svc.update_container_resources(bad, 1.0, 256).await.is_err());
            assert!(svc.fetch_container_logs(bad, 20).await.is_err());
        }
        Ok(())
    }

    #[test]
    fn init_logging_creates_custom_dir_without_panicking() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = std::env::temp_dir().join(format!("runline-log-test-{}", std::process::id()));
        let _guard1 = init_logging(Some(dir.clone()))?;
        let _guard2 = init_logging(Some(dir.clone()))?;
        assert!(dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
