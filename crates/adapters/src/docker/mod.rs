use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub mod colima;
pub mod settings;

use async_trait::async_trait;
use bollard::models::{
    ContainerStatsResponse, ContainerSummary, EventMessageTypeEnum, PortSummary,
};
use bollard::query_parameters::{
    EventsOptionsBuilder, ListContainersOptionsBuilder, LogsOptionsBuilder,
    PruneImagesOptionsBuilder, RemoveContainerOptionsBuilder, RestartContainerOptionsBuilder,
    StartContainerOptionsBuilder, StatsOptionsBuilder, StopContainerOptionsBuilder,
};
use bollard::{Docker, API_DEFAULT_VERSION};
use futures_util::future::join_all;
use futures_util::StreamExt;
use runline_domain::entities::{
    Container, ContainerAction, ContainerHealth, ContainerState, ContainerStats,
    DockerResourceSettings, DockerResourceUpdate, PortBinding,
};
use runline_domain::ports::{DockerDaemonEvent, DockerEventSink, DockerPort};
use runline_domain::{DomainError, DomainResult};

use crate::error::AdapterError;

/// Resolves Docker socket candidates in priority order:
/// 1. `$DOCKER_HOST` (if `unix://` or filesystem path)
/// 2. Active Docker CLI context (`~/.docker/config.json` -> `~/.docker/contexts/meta/*/meta.json`)
/// 3. `~/.docker/run/docker.sock` (Docker Desktop)
/// 4. `/var/run/docker.sock` (Standard system / Docker Desktop symlink)
/// 5. `~/.orbstack/run/docker.sock`, `~/.colima/default/docker.sock`, `~/.config/colima/default/docker.sock`, `~/.rd/docker.sock`
pub fn resolve_docker_socket_candidates(
    docker_host_env: Option<&str>,
    home_dir: Option<&Path>,
) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(raw) = docker_host_env {
        if let Some(sock) = extract_unix_socket_path(raw) {
            candidates.push(sock);
        }
    }
    if let Some(home) = home_dir {
        if let Some(ctx_sock) = resolve_docker_context_socket(home) {
            candidates.push(ctx_sock);
        }
        candidates.push(
            home.join(".docker")
                .join("run")
                .join("docker.sock")
                .display()
                .to_string(),
        );
    }
    candidates.push("/var/run/docker.sock".to_string());

    if let Some(home) = home_dir {
        for rel in [
            ".orbstack/run/docker.sock",
            ".colima/default/docker.sock",
            ".config/colima/default/docker.sock",
            ".rd/docker.sock",
        ] {
            candidates.push(home.join(rel).display().to_string());
        }
    }

    let mut deduped = Vec::new();
    let mut seen = BTreeSet::new();
    for item in candidates {
        if seen.insert(item.clone()) {
            deduped.push(item);
        }
    }
    deduped
}

fn extract_unix_socket_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(stripped) = trimmed.strip_prefix("unix://") {
        if !stripped.is_empty() {
            return Some(stripped.to_string());
        }
    } else if trimmed.starts_with('/') {
        return Some(trimmed.to_string());
    }
    None
}

pub fn resolve_docker_context_socket(home_dir: &Path) -> Option<String> {
    let config_path = home_dir.join(".docker").join("config.json");
    let config_raw = std::fs::read_to_string(config_path).ok()?;
    let config_val: serde_json::Value = serde_json::from_str(&config_raw).ok()?;
    let current_ctx = config_val.get("currentContext")?.as_str()?.trim();
    if current_ctx.is_empty() || current_ctx == "default" {
        return None;
    }

    let meta_root = home_dir.join(".docker").join("contexts").join("meta");
    let entries = std::fs::read_dir(meta_root).ok()?;
    for entry in entries.flatten() {
        let meta_file = entry.path().join("meta.json");
        let Ok(meta_raw) = std::fs::read_to_string(meta_file) else {
            continue;
        };
        let Ok(meta_val) = serde_json::from_str::<serde_json::Value>(&meta_raw) else {
            continue;
        };
        if meta_val.get("Name").and_then(serde_json::Value::as_str) != Some(current_ctx) {
            continue;
        }
        if let Some(host) = meta_val
            .pointer("/Endpoints/docker/Host")
            .and_then(serde_json::Value::as_str)
        {
            if let Some(sock) = extract_unix_socket_path(host) {
                return Some(sock);
            }
        }
    }
    None
}

const MAX_FETCH_LOG_LINES: usize = 500;
const MAX_FETCH_LOG_BYTES: usize = 1024 * 1024;
const FETCH_LOG_TIMEOUT: Duration = Duration::from_secs(5);

/// Bollard-backed Docker Engine adapter with socket auto-detection, client caching,
/// compose grouping metadata, lazy stats streaming, log tailing, and live event streaming.
#[derive(Debug, Default, Clone)]
pub struct BollardDockerAdapter {
    explicit_socket: Option<String>,
    cached_client: Arc<tokio::sync::Mutex<Option<Docker>>>,
}

impl BollardDockerAdapter {
    pub fn new() -> Self {
        Self {
            explicit_socket: None,
            cached_client: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    pub fn with_socket(socket_path: impl Into<String>) -> Self {
        Self {
            explicit_socket: Some(socket_path.into()),
            cached_client: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    async fn invalidate_cached_client(&self) {
        let mut guard = self.cached_client.lock().await;
        *guard = None;
    }

    async fn resolve_existing_candidates(&self) -> Vec<String> {
        let explicit = self.explicit_socket.clone();
        tokio::task::spawn_blocking(move || {
            let candidates = match explicit {
                Some(path) => vec![path],
                None => {
                    let docker_host = std::env::var("DOCKER_HOST").ok();
                    let home = std::env::var_os("HOME").map(PathBuf::from);
                    let mut list =
                        resolve_docker_socket_candidates(docker_host.as_deref(), home.as_deref());
                    if let Some(ref home_dir) = home {
                        let colima_home = colima::resolve_colima_home(home_dir);
                        let profile = colima::resolve_colima_profile(home_dir);
                        let sock = colima::colima_socket_path(&colima_home, &profile)
                            .display()
                            .to_string();
                        if !list.contains(&sock) {
                            list.insert(0, sock);
                        }
                    }
                    if let Ok(colima_home) = std::env::var("COLIMA_HOME") {
                        let trimmed = colima_home.trim();
                        if !trimmed.is_empty() {
                            let sock = PathBuf::from(trimmed)
                                .join("default")
                                .join("docker.sock")
                                .display()
                                .to_string();
                            if !list.contains(&sock) {
                                list.insert(0, sock);
                            }
                        }
                    }
                    list
                }
            };
            candidates
                .into_iter()
                .filter(|p| Path::new(p).exists())
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    async fn connect(&self) -> Result<Docker, AdapterError> {
        {
            let guard = self.cached_client.lock().await;
            if let Some(client) = guard.as_ref() {
                return Ok(client.clone());
            }
        }

        let candidates = self.resolve_existing_candidates().await;
        if candidates.is_empty() {
            return Err(AdapterError::Docker(
                "no existing Docker socket found".to_string(),
            ));
        }

        let mut last_err = "no Docker socket candidates available".to_string();
        for socket_path in candidates {
            match Docker::connect_with_unix(&socket_path, 15, API_DEFAULT_VERSION) {
                Ok(raw_client) => {
                    // Negotiate API version dynamically so daemons older than API_DEFAULT_VERSION
                    // (e.g. Docker 28 / API 1.48 vs Bollard default 1.57) never reject requests.
                    match tokio::time::timeout(
                        Duration::from_secs(3),
                        raw_client.negotiate_version(),
                    )
                    .await
                    {
                        Ok(Ok(negotiated)) => {
                            let mut guard = self.cached_client.lock().await;
                            *guard = Some(negotiated.clone());
                            return Ok(negotiated);
                        }
                        Ok(Err(err)) => {
                            last_err =
                                format!("version negotiation failed on {socket_path}: {err}");
                        }
                        Err(_) => {
                            last_err = format!("version negotiation timed out on {socket_path}");
                        }
                    }
                }
                Err(err) => {
                    last_err = format!("connect failed on {socket_path}: {err}");
                }
            }
        }

        Err(AdapterError::Docker(last_err))
    }

    async fn list_stack_container_ids(client: &Docker, project: &str) -> DomainResult<Vec<String>> {
        let mut filters = HashMap::new();
        filters.insert(
            "label".to_string(),
            vec![format!("com.docker.compose.project={project}")],
        );
        let options = ListContainersOptionsBuilder::default()
            .all(true)
            .filters(&filters)
            .build();
        let summaries = client
            .list_containers(Some(options))
            .await
            .map_err(|err| DomainError::Docker(format!("stack lookup failed: {err}")))?;

        let ids: Vec<String> = summaries.into_iter().filter_map(|c| c.id).collect();
        if ids.is_empty() {
            return Err(DomainError::Docker(format!(
                "no containers found for compose stack '{project}'"
            )));
        }
        Ok(ids)
    }

    async fn fetch_one_shot_stats(client: &Docker, id: &str) -> Option<ContainerStats> {
        let options = StatsOptionsBuilder::default()
            .stream(false)
            .one_shot(true)
            .build();
        let mut stream = client.stats(id, Some(options));
        let item = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .ok()??;
        let stats = item.ok()?;
        Some(compute_container_stats(&stats))
    }
}

#[async_trait]
impl DockerPort for BollardDockerAdapter {
    async fn is_available(&self) -> bool {
        let Ok(client) = self.connect().await else {
            return false;
        };
        if matches!(
            tokio::time::timeout(Duration::from_secs(2), client.ping()).await,
            Ok(Ok(_))
        ) {
            return true;
        }
        self.invalidate_cached_client().await;
        let Ok(reconnected) = self.connect().await else {
            return false;
        };
        matches!(
            tokio::time::timeout(Duration::from_secs(2), reconnected.ping()).await,
            Ok(Ok(_))
        )
    }

    async fn list_containers(&self, include_stats: bool) -> DomainResult<Vec<Container>> {
        let client = self.connect().await?;
        let options = ListContainersOptionsBuilder::default().all(true).build();
        let summaries = match client.list_containers(Some(options)).await {
            Ok(list) => list,
            Err(err) => {
                self.invalidate_cached_client().await;
                return Err(AdapterError::Docker(format!("list_containers failed: {err}")).into());
            }
        };

        let mut containers: Vec<Container> =
            summaries.into_iter().map(map_container_summary).collect();

        if include_stats {
            let running_indices: Vec<(usize, String)> = containers
                .iter()
                .enumerate()
                .filter(|(_, c)| c.state == ContainerState::Running)
                .map(|(idx, c)| (idx, c.id.clone()))
                .collect();

            let stats_futures = running_indices
                .iter()
                .map(|(_, id)| Self::fetch_one_shot_stats(&client, id));
            let results = join_all(stats_futures).await;

            for ((idx, _), maybe_stats) in running_indices.into_iter().zip(results) {
                if let Some(slot) = containers.get_mut(idx) {
                    slot.stats = maybe_stats;
                }
            }
        }

        Ok(containers)
    }

    async fn perform_action(
        &self,
        container_id: &str,
        action: ContainerAction,
    ) -> DomainResult<()> {
        let client = self.connect().await?;
        let res = match action {
            ContainerAction::Start => client
                .start_container(
                    container_id,
                    None::<bollard::query_parameters::StartContainerOptions>,
                )
                .await
                .map(|_| ()),
            ContainerAction::Stop => {
                let opts = StopContainerOptionsBuilder::default().t(10).build();
                client
                    .stop_container(container_id, Some(opts))
                    .await
                    .map(|_| ())
            }
            ContainerAction::Restart => {
                let opts = RestartContainerOptionsBuilder::default().t(10).build();
                client
                    .restart_container(container_id, Some(opts))
                    .await
                    .map(|_| ())
            }
            ContainerAction::Pause => client.pause_container(container_id).await.map(|_| ()),
            ContainerAction::Unpause => client.unpause_container(container_id).await.map(|_| ()),
        };
        res.map_err(|err| {
            DomainError::Docker(format!(
                "failed to {action:?} container {container_id}: {err}"
            ))
        })
    }

    async fn remove_container(&self, container_id: &str, force: bool) -> DomainResult<()> {
        let client = self.connect().await?;
        let opts = RemoveContainerOptionsBuilder::default()
            .force(force)
            .build();
        client
            .remove_container(container_id, Some(opts))
            .await
            .map_err(|err| {
                DomainError::Docker(format!("failed to remove container {container_id}: {err}"))
            })
    }

    async fn stack_action(&self, project: &str, action: ContainerAction) -> DomainResult<()> {
        let client = self.connect().await?;
        let ids = Self::list_stack_container_ids(&client, project).await?;

        for id in ids {
            match action {
                ContainerAction::Start => client
                    .start_container(&id, Some(StartContainerOptionsBuilder::default().build()))
                    .await
                    .map(|_| ()),
                ContainerAction::Stop => client
                    .stop_container(
                        &id,
                        Some(StopContainerOptionsBuilder::default().t(10).build()),
                    )
                    .await
                    .map(|_| ()),
                ContainerAction::Restart => client
                    .restart_container(
                        &id,
                        Some(RestartContainerOptionsBuilder::default().t(10).build()),
                    )
                    .await
                    .map(|_| ()),
                ContainerAction::Pause => client.pause_container(&id).await.map(|_| ()),
                ContainerAction::Unpause => client.unpause_container(&id).await.map(|_| ()),
            }
            .map_err(|err| {
                DomainError::Docker(format!("stack {project} {action:?} failed on {id}: {err}"))
            })?;
        }

        Ok(())
    }

    async fn remove_stack(&self, project: &str, force: bool) -> DomainResult<u32> {
        let client = self.connect().await?;
        let ids = Self::list_stack_container_ids(&client, project).await?;
        let mut removed = 0_u32;
        for id in ids {
            let opts = RemoveContainerOptionsBuilder::default()
                .force(force)
                .build();
            client
                .remove_container(&id, Some(opts))
                .await
                .map_err(|err| {
                    DomainError::Docker(format!(
                        "failed removing container {id} in stack '{project}': {err}"
                    ))
                })?;
            removed = removed.saturating_add(1);
        }
        Ok(removed)
    }

    async fn prune_unused(&self) -> DomainResult<u64> {
        let client = self.connect().await?;
        let container_res = client
            .prune_containers(None)
            .await
            .map_err(|err| DomainError::Docker(format!("prune_containers failed: {err}")))?;
        let mut filters = HashMap::new();
        filters.insert("dangling".to_string(), vec!["true".to_string()]);
        let image_opts = PruneImagesOptionsBuilder::default()
            .filters(&filters)
            .build();
        let image_res = client
            .prune_images(Some(image_opts))
            .await
            .map_err(|err| DomainError::Docker(format!("prune_images failed: {err}")))?;

        let c_bytes = u64::try_from(container_res.space_reclaimed.unwrap_or(0).max(0)).unwrap_or(0);
        let i_bytes = u64::try_from(image_res.space_reclaimed.unwrap_or(0).max(0)).unwrap_or(0);
        Ok(c_bytes.saturating_add(i_bytes))
    }

    async fn fetch_logs(&self, container_id: &str, tail_lines: usize) -> DomainResult<Vec<String>> {
        let client = self.connect().await?;
        let bounded_tail = tail_lines.clamp(1, MAX_FETCH_LOG_LINES);
        let tail = bounded_tail.to_string();
        let options = LogsOptionsBuilder::default()
            .stdout(true)
            .stderr(true)
            .tail(&tail)
            .build();
        let mut stream = client.logs(container_id, Some(options));
        let mut lines = Vec::new();
        let mut total_bytes: usize = 0;

        let collect_fut = async {
            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(output) => {
                        let raw = output.to_string();
                        for line in raw.lines() {
                            let trimmed = line.trim_end();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if lines.len() >= bounded_tail
                                || total_bytes.saturating_add(trimmed.len()) > MAX_FETCH_LOG_BYTES
                            {
                                return Ok(());
                            }
                            total_bytes = total_bytes.saturating_add(trimmed.len());
                            lines.push(trimmed.to_string());
                        }
                    }
                    Err(err) => {
                        return Err(DomainError::Docker(format!(
                            "log stream failed for {container_id}: {err}"
                        )));
                    }
                }
            }
            Ok(())
        };

        match tokio::time::timeout(FETCH_LOG_TIMEOUT, collect_fut).await {
            Ok(Ok(())) => Ok(lines),
            Ok(Err(err)) => {
                self.invalidate_cached_client().await;
                Err(err)
            }
            Err(_) => {
                if lines.is_empty() {
                    Err(DomainError::Docker(format!(
                        "log stream timed out for {container_id}"
                    )))
                } else {
                    Ok(lines)
                }
            }
        }
    }

    async fn watch_events(&self, sink: Box<dyn DockerEventSink>) -> DomainResult<()> {
        let client = self.connect().await?;
        sink.on_event(DockerDaemonEvent::ContainerChanged);
        let options = EventsOptionsBuilder::default().build();
        let mut stream = client.events(Some(options));
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => {
                    if event.typ != Some(EventMessageTypeEnum::CONTAINER) {
                        continue;
                    }
                    let action = event.action.as_deref().unwrap_or_default();
                    if action == "die" {
                        let attrs = event.actor.as_ref().and_then(|a| a.attributes.as_ref());
                        let container_id = event
                            .actor
                            .as_ref()
                            .and_then(|a| a.id.clone())
                            .unwrap_or_default();
                        let container_name = attrs
                            .and_then(|m| m.get("name"))
                            .cloned()
                            .unwrap_or_else(|| container_id.chars().take(12).collect());
                        let exit_code = attrs
                            .and_then(|m| m.get("exitCode"))
                            .and_then(|s| s.parse::<i64>().ok())
                            .unwrap_or(1);

                        sink.on_event(DockerDaemonEvent::ContainerDied {
                            container_id,
                            container_name,
                            exit_code,
                        });
                    } else if matches!(
                        action,
                        "start"
                            | "stop"
                            | "pause"
                            | "unpause"
                            | "restart"
                            | "create"
                            | "destroy"
                            | "rename"
                            | "health_status: healthy"
                            | "health_status: unhealthy"
                    ) || action.starts_with("health_status")
                    {
                        sink.on_event(DockerDaemonEvent::ContainerChanged);
                    }
                }
                Err(err) => {
                    self.invalidate_cached_client().await;
                    return Err(DomainError::Docker(format!(
                        "docker event stream error: {err}"
                    )));
                }
            }
        }
        self.invalidate_cached_client().await;
        Ok(())
    }

    async fn get_resource_settings(&self) -> DomainResult<DockerResourceSettings> {
        let client = self.connect().await.ok();
        Ok(settings::collect_resource_settings(client.as_ref()).await)
    }

    async fn update_resource_settings(
        &self,
        update: &DockerResourceUpdate,
    ) -> DomainResult<DockerResourceSettings> {
        let update_clone = update.clone();
        tokio::task::spawn_blocking(move || {
            settings::apply_resource_settings_to_disk(&update_clone)
        })
        .await
        .map_err(|err| DomainError::Docker(format!("settings write task failed: {err}")))??;

        self.invalidate_cached_client().await;
        let client = self.connect().await.ok();
        Ok(settings::collect_resource_settings(client.as_ref()).await)
    }

    async fn update_container_resources(
        &self,
        container_id: &str,
        cpu_cores: f64,
        memory_mb: u64,
    ) -> DomainResult<()> {
        let client = self.connect().await?;
        settings::update_container_resource_limits(&client, container_id, cpu_cores, memory_mb)
            .await
    }

    async fn prune_build_cache(&self) -> DomainResult<u64> {
        let client = self.connect().await?;
        settings::prune_docker_build_cache(&client).await
    }

    async fn control_docker_desktop(&self, action: ContainerAction) -> DomainResult<()> {
        let res = tokio::task::spawn_blocking(move || settings::control_docker_desktop_cli(action))
            .await
            .map_err(|err| DomainError::Docker(format!("docker desktop task failed: {err}")))?;
        self.invalidate_cached_client().await;
        res
    }
}

fn map_container_summary(summary: ContainerSummary) -> Container {
    let id = summary.id.unwrap_or_default();
    let short_id: String = id.chars().take(12).collect();
    let raw_name = summary
        .names
        .and_then(|names| names.into_iter().next())
        .unwrap_or_else(|| short_id.clone());
    let name = raw_name.trim_start_matches('/').to_string();
    let image = summary.image.unwrap_or_else(|| "unknown".to_string());
    let state = parse_container_state(summary.state.as_ref().map(|s| s.as_ref()));
    let health = parse_container_health(summary.status.as_deref());
    let compose_project = summary
        .labels
        .as_ref()
        .and_then(|labels| labels.get("com.docker.compose.project"))
        .cloned();
    let ports = extract_port_bindings(summary.ports.as_deref());

    Container {
        id,
        short_id,
        name,
        image,
        state,
        health,
        compose_project,
        ports,
        stats: None,
    }
}

pub fn parse_container_state(raw: Option<&str>) -> ContainerState {
    match raw.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("running") => ContainerState::Running,
        Some("paused") => ContainerState::Paused,
        Some("restarting") => ContainerState::Restarting,
        Some("exited") => ContainerState::Exited,
        Some("dead") => ContainerState::Dead,
        Some("created") => ContainerState::Created,
        _ => ContainerState::Unknown,
    }
}

pub fn parse_container_health(status: Option<&str>) -> ContainerHealth {
    let text = status.unwrap_or_default().to_ascii_lowercase();
    if text.contains("(unhealthy)") {
        ContainerHealth::Unhealthy
    } else if text.contains("(healthy)") {
        ContainerHealth::Healthy
    } else if text.contains("health: starting") {
        ContainerHealth::Starting
    } else {
        ContainerHealth::None
    }
}

pub fn extract_port_bindings(raw_ports: Option<&[PortSummary]>) -> Vec<PortBinding> {
    let Some(ports) = raw_ports else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut bindings = Vec::new();

    for port in ports {
        let Some(host_port) = port.public_port else {
            continue;
        };
        let protocol = port
            .typ
            .as_ref()
            .map(|t| t.as_ref().to_ascii_lowercase())
            .unwrap_or_else(|| "tcp".to_string());
        let host_ip = port.ip.clone().unwrap_or_else(|| "127.0.0.1".to_string());
        let key = (host_port, port.private_port, protocol.clone());
        if seen.insert(key) {
            bindings.push(PortBinding {
                host_ip,
                host_port,
                container_port: port.private_port,
                protocol,
            });
        }
    }

    bindings.sort_by_key(|b| b.host_port);
    bindings
}

pub fn compute_container_stats(stats: &ContainerStatsResponse) -> ContainerStats {
    let cpu_stats = stats.cpu_stats.as_ref();
    let precpu_stats = stats.precpu_stats.as_ref();

    let cpu_total = cpu_stats
        .and_then(|c| c.cpu_usage.as_ref())
        .and_then(|u| u.total_usage)
        .unwrap_or(0);
    let precpu_total = precpu_stats
        .and_then(|c| c.cpu_usage.as_ref())
        .and_then(|u| u.total_usage)
        .unwrap_or(0);

    let system_cpu = cpu_stats.and_then(|c| c.system_cpu_usage).unwrap_or(0);
    let presystem_cpu = precpu_stats.and_then(|c| c.system_cpu_usage).unwrap_or(0);

    let cpu_delta = cpu_total.saturating_sub(precpu_total) as f64;
    let system_delta = system_cpu.saturating_sub(presystem_cpu) as f64;

    let online_cpus = cpu_stats
        .and_then(|c| c.online_cpus)
        .map(|n| n as f64)
        .or_else(|| {
            cpu_stats
                .and_then(|c| c.cpu_usage.as_ref())
                .and_then(|u| u.percpu_usage.as_ref())
                .map(|v| v.len() as f64)
        })
        .unwrap_or(1.0)
        .max(1.0);

    let cpu_percent = if system_delta > 0.0 && cpu_delta >= 0.0 {
        (cpu_delta / system_delta) * online_cpus * 100.0
    } else {
        0.0
    };

    let mem_stats = stats.memory_stats.as_ref();
    let raw_usage = mem_stats.and_then(|m| m.usage).unwrap_or(0);
    let cache = mem_stats
        .and_then(|m| m.stats.as_ref())
        .and_then(|s| s.get("inactive_file").or_else(|| s.get("cache")))
        .copied()
        .unwrap_or(0);
    let memory_bytes = raw_usage.saturating_sub(cache);
    let memory_limit_bytes = mem_stats.and_then(|m| m.limit).unwrap_or(0);

    let (net_rx_bytes, net_tx_bytes) = stats
        .networks
        .as_ref()
        .map(|nets| {
            nets.values().fold((0_u64, 0_u64), |(rx, tx), n| {
                (
                    rx.saturating_add(n.rx_bytes.unwrap_or(0)),
                    tx.saturating_add(n.tx_bytes.unwrap_or(0)),
                )
            })
        })
        .unwrap_or((0, 0));

    let (block_read_bytes, block_write_bytes) = stats
        .blkio_stats
        .as_ref()
        .and_then(|b| b.io_service_bytes_recursive.as_ref())
        .map(|entries| {
            entries.iter().fold((0_u64, 0_u64), |(r, w), entry| {
                let op = entry.op.as_deref().unwrap_or_default();
                let val = entry.value.unwrap_or(0);
                if op.eq_ignore_ascii_case("read") {
                    (r.saturating_add(val), w)
                } else if op.eq_ignore_ascii_case("write") {
                    (r, w.saturating_add(val))
                } else {
                    (r, w)
                }
            })
        })
        .unwrap_or((0, 0));

    let pids = stats
        .pids_stats
        .as_ref()
        .and_then(|p| p.current)
        .unwrap_or(0);

    ContainerStats {
        cpu_percent,
        memory_bytes,
        memory_limit_bytes,
        net_rx_bytes,
        net_tx_bytes,
        block_read_bytes,
        block_write_bytes,
        pids,
    }
}
