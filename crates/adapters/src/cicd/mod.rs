use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use runline_domain::entities::{CiRepoStatus, CiRunState};
use runline_domain::ports::{CiProviderPort, SecretStorePort};
use runline_domain::{validate_github_repo_slug, DomainError, DomainResult};
use serde::Deserialize;

pub const GITHUB_KEYCHAIN_SERVICE: &str = "com.runline.github";
pub const GITHUB_KEYCHAIN_ACCOUNT: &str = "pat";

/// macOS Keychain secret store backed by `keyring` (`apple-native-keyring-store`).
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringSecretStore;

impl SecretStorePort for KeyringSecretStore {
    fn get_secret(&self, service: &str, account: &str) -> DomainResult<Option<String>> {
        let entry = keyring::Entry::new(service, account).map_err(|err| {
            DomainError::SecretStore(format!("keychain entry init failed: {err}"))
        })?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(DomainError::SecretStore(format!(
                "keychain read failed for {service}/{account}: {err}"
            ))),
        }
    }

    fn set_secret(&self, service: &str, account: &str, secret: &str) -> DomainResult<()> {
        let entry = keyring::Entry::new(service, account).map_err(|err| {
            DomainError::SecretStore(format!("keychain entry init failed: {err}"))
        })?;
        entry.set_password(secret).map_err(|err| {
            DomainError::SecretStore(format!(
                "keychain write failed for {service}/{account}: {err}"
            ))
        })
    }

    fn delete_secret(&self, service: &str, account: &str) -> DomainResult<()> {
        let entry = keyring::Entry::new(service, account).map_err(|err| {
            DomainError::SecretStore(format!("keychain entry init failed: {err}"))
        })?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(DomainError::SecretStore(format!(
                "keychain delete failed for {service}/{account}: {err}"
            ))),
        }
    }
}

/// In-memory caching wrapper around a `SecretStorePort` (e.g. `KeyringSecretStore`) so
/// background pollers do not repeatedly invoke macOS Keychain IPC every polling cycle.
pub struct CachedSecretStore {
    inner: Arc<dyn SecretStorePort>,
    cache: RwLock<HashMap<(String, String), Option<String>>>,
}

impl CachedSecretStore {
    pub fn new(inner: Arc<dyn SecretStorePort>) -> Self {
        Self {
            inner,
            cache: RwLock::new(HashMap::new()),
        }
    }

    pub fn invalidate(&self, service: &str, account: &str) {
        if let Ok(mut guard) = self.cache.write() {
            guard.remove(&(service.to_string(), account.to_string()));
        }
    }
}

impl SecretStorePort for CachedSecretStore {
    fn get_secret(&self, service: &str, account: &str) -> DomainResult<Option<String>> {
        let key = (service.to_string(), account.to_string());
        if let Ok(guard) = self.cache.read() {
            if let Some(cached) = guard.get(&key) {
                return Ok(cached.clone());
            }
        }
        let fetched = self.inner.get_secret(service, account)?;
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(key, fetched.clone());
        }
        Ok(fetched)
    }

    fn set_secret(&self, service: &str, account: &str, secret: &str) -> DomainResult<()> {
        self.inner.set_secret(service, account, secret)?;
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(
                (service.to_string(), account.to_string()),
                Some(secret.to_string()),
            );
        }
        Ok(())
    }

    fn delete_secret(&self, service: &str, account: &str) -> DomainResult<()> {
        self.inner.delete_secret(service, account)?;
        if let Ok(mut guard) = self.cache.write() {
            guard.insert((service.to_string(), account.to_string()), None);
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct GitHubRunsResponse {
    #[serde(default)]
    workflow_runs: Vec<GitHubWorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct GitHubWorkflowRun {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    head_branch: Option<String>,
    #[serde(default)]
    head_sha: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubDeployment {
    id: u64,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default, rename = "ref")]
    git_ref: Option<String>,
    #[serde(default)]
    environment: Option<String>,
    #[serde(default)]
    creator: Option<GitHubUser>,
}

#[derive(Debug, Deserialize)]
struct GitHubUser {
    #[serde(default)]
    login: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubDeploymentStatus {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    target_url: Option<String>,
    #[serde(default)]
    log_url: Option<String>,
    #[serde(default)]
    environment: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubCombinedStatus {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    statuses: Vec<GitHubCommitStatusItem>,
}

#[derive(Debug, Deserialize)]
struct GitHubCommitStatusItem {
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    target_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubCheckRunsResponse {
    #[serde(default)]
    check_runs: Vec<GitHubCheckRun>,
}

#[derive(Debug, Deserialize)]
struct GitHubCheckRun {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    details_url: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    app: Option<GitHubCheckApp>,
}

#[derive(Debug, Deserialize)]
struct GitHubCheckApp {
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Clone)]
struct DeploymentWithSha {
    status: CiRepoStatus,
    sha: Option<String>,
}

#[derive(Debug, Clone)]
struct ActionsRunWithSha {
    status: CiRepoStatus,
    head_sha: Option<String>,
    head_branch: String,
}

/// GitHub Actions & Deployments (e.g. Vercel) status adapter reading PAT strictly from macOS Keychain.
pub struct GitHubActionsAdapter {
    secrets: Arc<dyn SecretStorePort>,
    client: reqwest::Client,
}

impl GitHubActionsAdapter {
    pub fn new(secrets: Arc<dyn SecretStorePort>) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(15))
            // Keep pool idle timeout shorter than the 40s poll interval to avoid stale NAT/HTTP2 sockets.
            .pool_idle_timeout(Duration::from_secs(25))
            .tcp_keepalive(Duration::from_secs(15))
            .user_agent("Runline/0.1.0")
            .build()
            .unwrap_or_default();
        Self { secrets, client }
    }

    async fn send_github_get(&self, url: &str, pat: Option<&str>) -> Option<reqwest::Response> {
        let mut req = self
            .client
            .get(url)
            .header("Accept", "application/vnd.github+json");
        if let Some(token) = pat {
            if !token.trim().is_empty() {
                req = req.bearer_auth(token.trim());
            }
        }

        let retry_req = req.try_clone();
        match req.send().await {
            Ok(resp) => Some(resp),
            Err(first_err) => {
                tracing::debug!(url, error = %first_err, "GitHub API request failed; retrying once");
                if let Some(next_req) = retry_req {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    match next_req.send().await {
                        Ok(resp) => return Some(resp),
                        Err(retry_err) => {
                            tracing::warn!(url, error = %retry_err, "GitHub API retry failed");
                            return None;
                        }
                    }
                }
                tracing::warn!(url, error = %first_err, "GitHub API request failed");
                None
            }
        }
    }

    async fn fetch_latest_deployment(
        &self,
        repo: &str,
        pat: Option<&str>,
    ) -> Option<DeploymentWithSha> {
        let deps_url = format!("https://api.github.com/repos/{repo}/deployments?per_page=5");
        let resp = self.send_github_get(&deps_url, pat).await?;
        if !resp.status().is_success() {
            return None;
        }
        let mut deployments = resp.json::<Vec<GitHubDeployment>>().await.ok()?;
        if deployments.is_empty() {
            return None;
        }
        let vercel_idx = deployments.iter().position(|d| {
            d.creator
                .as_ref()
                .and_then(|c| c.login.as_deref())
                .is_some_and(|l| l.to_ascii_lowercase().contains("vercel"))
        });
        let dep = deployments.swap_remove(vercel_idx.unwrap_or(0));

        let statuses_url = format!(
            "https://api.github.com/repos/{repo}/deployments/{}/statuses?per_page=1",
            dep.id
        );
        let status_item = match self.send_github_get(&statuses_url, pat).await {
            Some(s_resp) if s_resp.status().is_success() => s_resp
                .json::<Vec<GitHubDeploymentStatus>>()
                .await
                .ok()
                .and_then(|list| list.into_iter().next()),
            _ => None,
        };

        let env = status_item
            .as_ref()
            .and_then(|s| s.environment.clone())
            .or(dep.environment)
            .unwrap_or_else(|| "Deploy".to_string());
        let is_vercel = dep
            .creator
            .and_then(|c| c.login)
            .is_some_and(|l| l.to_ascii_lowercase().contains("vercel"));
        let label = if is_vercel {
            format!("Vercel • {env}")
        } else {
            format!("Deploy • {env}")
        };

        let (state, html_url) = match status_item {
            Some(s) => (
                map_github_deployment_state(s.state.as_deref()),
                s.target_url.or(s.log_url),
            ),
            None => (CiRunState::Running, None),
        };

        Some(DeploymentWithSha {
            status: CiRepoStatus {
                repo: repo.to_string(),
                workflow_name: label,
                branch: dep.git_ref.unwrap_or_else(|| "main".to_string()),
                state,
                html_url,
            },
            sha: dep.sha,
        })
    }

    async fn fetch_commit_status(
        &self,
        repo: &str,
        commit_ref: &str,
        branch_hint: &str,
        pat: Option<&str>,
    ) -> Option<CiRepoStatus> {
        let url = format!("https://api.github.com/repos/{repo}/commits/{commit_ref}/status");
        let resp = self.send_github_get(&url, pat).await?;
        if !resp.status().is_success() {
            return None;
        }
        let combined = resp.json::<GitHubCombinedStatus>().await.ok()?;
        let fallback_state = combined.state.clone();
        let vercel_items: Vec<GitHubCommitStatusItem> = combined
            .statuses
            .iter()
            .filter(|item| {
                item.context
                    .as_deref()
                    .is_some_and(|c| c.to_ascii_lowercase().contains("vercel"))
                    || item
                        .target_url
                        .as_deref()
                        .is_some_and(|u| u.to_ascii_lowercase().contains("vercel.com"))
            })
            .map(|item| GitHubCommitStatusItem {
                context: item.context.clone(),
                state: item.state.clone(),
                target_url: item.target_url.clone(),
            })
            .collect();

        let chosen = if !vercel_items.is_empty() {
            pick_priority_commit_status(vercel_items)
        } else {
            combined.statuses.into_iter().next()
        }?;

        let state_raw = chosen.state.as_deref().or(fallback_state.as_deref());
        Some(CiRepoStatus {
            repo: repo.to_string(),
            workflow_name: chosen
                .context
                .unwrap_or_else(|| "Commit Status".to_string()),
            branch: branch_hint.to_string(),
            state: map_github_deployment_state(state_raw),
            html_url: chosen.target_url,
        })
    }

    async fn fetch_vercel_check_run(
        &self,
        repo: &str,
        commit_ref: &str,
        branch_hint: &str,
        pat: Option<&str>,
    ) -> Option<CiRepoStatus> {
        let url = format!(
            "https://api.github.com/repos/{repo}/commits/{commit_ref}/check-runs?per_page=20"
        );
        let resp = self.send_github_get(&url, pat).await?;
        if !resp.status().is_success() {
            return None;
        }
        let parsed = resp.json::<GitHubCheckRunsResponse>().await.ok()?;
        let vercel_checks: Vec<GitHubCheckRun> = parsed
            .check_runs
            .into_iter()
            .filter(|run| {
                run.app
                    .as_ref()
                    .and_then(|a| a.slug.as_deref())
                    .is_some_and(|s| s.to_ascii_lowercase().contains("vercel"))
                    || run
                        .app
                        .as_ref()
                        .and_then(|a| a.name.as_deref())
                        .is_some_and(|n| n.to_ascii_lowercase().contains("vercel"))
                    || run
                        .name
                        .as_deref()
                        .is_some_and(|n| n.to_ascii_lowercase().contains("vercel"))
                    || run
                        .details_url
                        .as_deref()
                        .is_some_and(|u| u.to_ascii_lowercase().contains("vercel.com"))
            })
            .collect();

        let chosen = pick_priority_check_run(vercel_checks)?;
        let state = map_github_run_state(chosen.status.as_deref(), chosen.conclusion.as_deref());
        Some(CiRepoStatus {
            repo: repo.to_string(),
            workflow_name: chosen.name.unwrap_or_else(|| "Vercel".to_string()),
            branch: branch_hint.to_string(),
            state,
            html_url: chosen.details_url.or(chosen.html_url),
        })
    }

    async fn fetch_actions_run(
        &self,
        repo: &str,
        pat: Option<&str>,
    ) -> Result<Option<ActionsRunWithSha>, Option<u16>> {
        let url = format!("https://api.github.com/repos/{repo}/actions/runs?per_page=1");
        let Some(resp) = self.send_github_get(&url, pat).await else {
            return Err(None);
        };
        if !resp.status().is_success() {
            return Err(Some(resp.status().as_u16()));
        }
        let Ok(parsed) = resp.json::<GitHubRunsResponse>().await else {
            return Ok(None);
        };
        Ok(parsed.workflow_runs.into_iter().next().map(|run| {
            let state = map_github_run_state(run.status.as_deref(), run.conclusion.as_deref());
            let branch = run.head_branch.unwrap_or_else(|| "main".to_string());
            ActionsRunWithSha {
                status: CiRepoStatus {
                    repo: repo.to_string(),
                    workflow_name: run.name.unwrap_or_else(|| "Workflow".to_string()),
                    branch: branch.clone(),
                    state,
                    html_url: run.html_url,
                },
                head_sha: run.head_sha,
                head_branch: branch,
            }
        }))
    }

    async fn fetch_single_repo(&self, repo: &str, pat: Option<&str>) -> Vec<CiRepoStatus> {
        let Ok(validated_repo) = validate_github_repo_slug(repo) else {
            return vec![CiRepoStatus {
                repo: repo.to_string(),
                workflow_name: "Invalid repository slug".to_string(),
                branch: "-".to_string(),
                state: CiRunState::Unknown,
                html_url: None,
            }];
        };
        let repo = validated_repo.as_str();

        let (actions_res, deployment_opt) = tokio::join!(
            self.fetch_actions_run(repo, pat),
            self.fetch_latest_deployment(repo, pat),
        );

        let (head_sha, branch_hint) = match &actions_res {
            Ok(Some(run)) => (
                run.head_sha
                    .as_deref()
                    .filter(|sha| is_valid_commit_ref(sha))
                    .map(str::to_string),
                run.head_branch.as_str(),
            ),
            _ => (None, "HEAD"),
        };
        let commit_ref = head_sha.as_deref().unwrap_or("HEAD");

        let (vercel_check_opt, commit_status_opt) = tokio::join!(
            self.fetch_vercel_check_run(repo, commit_ref, branch_hint, pat),
            self.fetch_commit_status(repo, commit_ref, branch_hint, pat),
        );

        let extra_status = select_extra_status(
            head_sha.as_deref(),
            deployment_opt,
            vercel_check_opt,
            commit_status_opt,
        );

        let mut results = Vec::new();
        match actions_res {
            Ok(Some(action_run)) => results.push(action_run.status),
            Ok(None) => {}
            Err(Some(http_code)) => {
                if let Some(status) = extra_status {
                    results.push(status);
                    return results;
                }
                results.push(CiRepoStatus {
                    repo: repo.to_string(),
                    workflow_name: format!("HTTP {http_code}"),
                    branch: "-".to_string(),
                    state: CiRunState::Unknown,
                    html_url: None,
                });
                return results;
            }
            Err(None) => {
                if let Some(status) = extra_status {
                    results.push(status);
                    return results;
                }
                results.push(CiRepoStatus {
                    repo: repo.to_string(),
                    workflow_name: "GitHub unreachable".to_string(),
                    branch: "-".to_string(),
                    state: CiRunState::Unknown,
                    html_url: None,
                });
                return results;
            }
        }

        if let Some(status) = extra_status {
            results.push(status);
        }

        if results.is_empty() {
            results.push(CiRepoStatus {
                repo: repo.to_string(),
                workflow_name: "No runs or deployments".to_string(),
                branch: "-".to_string(),
                state: CiRunState::Unknown,
                html_url: None,
            });
        }

        results
    }
}

fn state_priority(state: CiRunState) -> u8 {
    match state {
        CiRunState::Running => 3,
        CiRunState::Failure => 2,
        CiRunState::Success => 1,
        CiRunState::Unknown => 0,
    }
}

fn pick_priority_check_run(checks: Vec<GitHubCheckRun>) -> Option<GitHubCheckRun> {
    checks.into_iter().max_by_key(|c| {
        state_priority(map_github_run_state(
            c.status.as_deref(),
            c.conclusion.as_deref(),
        ))
    })
}

fn pick_priority_commit_status(
    statuses: Vec<GitHubCommitStatusItem>,
) -> Option<GitHubCommitStatusItem> {
    statuses
        .into_iter()
        .max_by_key(|s| state_priority(map_github_deployment_state(s.state.as_deref())))
}

fn select_extra_status(
    head_sha: Option<&str>,
    deployment: Option<DeploymentWithSha>,
    vercel_check_run: Option<CiRepoStatus>,
    commit_status: Option<CiRepoStatus>,
) -> Option<CiRepoStatus> {
    if let Some(check) = vercel_check_run.as_ref() {
        if check.state == CiRunState::Running {
            return vercel_check_run;
        }
    }
    if let Some(status) = commit_status.as_ref() {
        if status.state == CiRunState::Running {
            return commit_status;
        }
    }
    if let Some(dep) = deployment.as_ref() {
        if dep.status.state == CiRunState::Running {
            return deployment.map(|d| d.status);
        }
    }

    if let Some(dep) = deployment {
        let dep_is_stale = head_sha.is_some() && dep.sha.as_deref() != head_sha;
        if dep_is_stale {
            if vercel_check_run.is_some() {
                return vercel_check_run;
            }
            if commit_status.is_some() {
                return commit_status;
            }
        }
        if let Some(check) = vercel_check_run {
            if check.state == CiRunState::Failure && dep.status.state != CiRunState::Failure {
                return Some(check);
            }
        }
        return Some(dep.status);
    }

    vercel_check_run.or(commit_status)
}

pub fn is_valid_commit_ref(commit_ref: &str) -> bool {
    commit_ref == "HEAD"
        || ((7..=64).contains(&commit_ref.len())
            && commit_ref.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn map_github_run_state(status: Option<&str>, conclusion: Option<&str>) -> CiRunState {
    match status.unwrap_or_default() {
        "queued" | "in_progress" | "waiting" | "requested" | "pending" => CiRunState::Running,
        "completed" => match conclusion.unwrap_or_default() {
            "success" | "neutral" | "skipped" => CiRunState::Success,
            "failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure" => {
                CiRunState::Failure
            }
            _ => CiRunState::Unknown,
        },
        _ => CiRunState::Unknown,
    }
}

pub fn map_github_deployment_state(state: Option<&str>) -> CiRunState {
    match state
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "queued" | "in_progress" | "pending" | "waiting" => CiRunState::Running,
        "success" => CiRunState::Success,
        "failure" | "error" => CiRunState::Failure,
        _ => CiRunState::Unknown,
    }
}

#[async_trait]
impl CiProviderPort for GitHubActionsAdapter {
    async fn fetch_repo_statuses(&self, repos: &[String]) -> DomainResult<Vec<CiRepoStatus>> {
        if repos.is_empty() {
            return Ok(Vec::new());
        }
        let secrets = Arc::clone(&self.secrets);
        let pat = tokio::task::spawn_blocking(move || {
            secrets
                .get_secret(GITHUB_KEYCHAIN_SERVICE, GITHUB_KEYCHAIN_ACCOUNT)
                .ok()
                .flatten()
        })
        .await
        .ok()
        .flatten();

        let futures = repos
            .iter()
            .map(|repo| self.fetch_single_repo(repo, pat.as_deref()));
        Ok(join_all(futures).await.into_iter().flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(name: &str, state: CiRunState) -> CiRepoStatus {
        CiRepoStatus {
            repo: "owner/repo".to_string(),
            workflow_name: name.to_string(),
            branch: "main".to_string(),
            state,
            html_url: None,
        }
    }

    #[test]
    fn running_vercel_check_run_overrides_previous_success_deployment() {
        let old_dep = Some(DeploymentWithSha {
            status: status("Vercel • Production", CiRunState::Success),
            sha: Some("old-sha".to_string()),
        });
        let new_check = Some(status("Vercel", CiRunState::Running));

        let selected = select_extra_status(Some("new-sha"), old_dep, new_check, None);
        assert_eq!(
            selected.as_ref().map(|s| s.state),
            Some(CiRunState::Running)
        );
        assert_eq!(
            selected.as_ref().map(|s| s.workflow_name.as_str()),
            Some("Vercel")
        );
    }

    #[test]
    fn running_commit_status_overrides_previous_success_deployment() {
        let old_dep = Some(DeploymentWithSha {
            status: status("Vercel • Production", CiRunState::Success),
            sha: Some("old-sha".to_string()),
        });
        let commit_status = Some(status("Vercel", CiRunState::Running));

        let selected = select_extra_status(Some("new-sha"), old_dep, None, commit_status);
        assert_eq!(
            selected.as_ref().map(|s| s.state),
            Some(CiRunState::Running)
        );
    }

    #[test]
    fn matching_sha_deployment_keeps_environment_label_when_success() {
        let dep = Some(DeploymentWithSha {
            status: status("Vercel • Production", CiRunState::Success),
            sha: Some("new-sha".to_string()),
        });
        let check = Some(status("Vercel", CiRunState::Success));

        let selected = select_extra_status(Some("new-sha"), dep, check, None);
        assert_eq!(
            selected.as_ref().map(|s| s.state),
            Some(CiRunState::Success)
        );
        assert_eq!(
            selected.as_ref().map(|s| s.workflow_name.as_str()),
            Some("Vercel • Production")
        );
    }

    #[test]
    fn stale_deployment_yields_to_new_commit_check_run_failure() {
        let old_dep = Some(DeploymentWithSha {
            status: status("Vercel • Production", CiRunState::Success),
            sha: Some("old-sha".to_string()),
        });
        let check = Some(status("Vercel", CiRunState::Failure));

        let selected = select_extra_status(Some("new-sha"), old_dep, check, None);
        assert_eq!(
            selected.as_ref().map(|s| s.state),
            Some(CiRunState::Failure)
        );
    }

    #[test]
    fn commit_ref_validation_accepts_head_and_hex_shas_only() {
        assert!(is_valid_commit_ref("HEAD"));
        assert!(is_valid_commit_ref("abcdef1"));
        assert!(is_valid_commit_ref(
            "0123456789abcdef0123456789abcdef01234567"
        ));
        assert!(!is_valid_commit_ref("main?foo=bar"));
        assert!(!is_valid_commit_ref("../etc/passwd"));
        assert!(!is_valid_commit_ref("abc"));
        assert!(!is_valid_commit_ref("zzzzzzz"));
    }
}
