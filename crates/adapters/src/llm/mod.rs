use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use runline_domain::config::LlmConfig;
use runline_domain::entities::{LlmModel, LlmProvider};
use runline_domain::ports::LlmPort;
use runline_domain::{DomainError, DomainResult};
use serde::Deserialize;
use tokio::process::Command;

const LMS_TIMEOUT: Duration = Duration::from_secs(4);

pub(crate) fn validate_model_name(model_name: &str) -> DomainResult<&str> {
    let trimmed = model_name.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.chars().any(char::is_control) {
        return Err(DomainError::InvalidInput(format!(
            "invalid LLM model name '{model_name}'"
        )));
    }
    Ok(trimmed)
}

/// Local LLM adapter supporting Ollama (`/api/ps` + `keep_alive: 0`) and LM Studio (`lms` CLI / API).
#[derive(Debug, Clone)]
pub struct HttpLocalLlmAdapter {
    client: reqwest::Client,
}

impl Default for HttpLocalLlmAdapter {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(1500))
            .build()
            .unwrap_or_default();
        Self { client }
    }
}

#[derive(Debug, Deserialize)]
struct OllamaPsResponse {
    #[serde(default)]
    models: Vec<OllamaModelEntry>,
}

#[derive(Debug, Deserialize)]
struct OllamaModelEntry {
    name: String,
    #[serde(default)]
    size_vram: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct LmStudioV0ModelsResponse {
    #[serde(default)]
    data: Vec<LmStudioModelEntry>,
}

#[derive(Debug, Deserialize)]
struct LmStudioModelEntry {
    id: String,
    #[serde(default)]
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LmsCliEntry {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    identifier: Option<String>,
    #[serde(default, rename = "modelKey")]
    model_key: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default, rename = "sizeBytes")]
    size_bytes: Option<u64>,
}

pub(crate) fn parse_lms_ps_json(bytes: &[u8]) -> Vec<LlmModel> {
    let Ok(entries) = serde_json::from_slice::<Vec<LmsCliEntry>>(bytes) else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter_map(|e| {
            let name = e.identifier.or(e.id).or(e.model_key).or(e.path)?;
            Some(LlmModel {
                provider: LlmProvider::LmStudio,
                name,
                size_vram_bytes: e.size_bytes,
            })
        })
        .collect()
}

fn find_lms_cli() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let user_lms = home.join(".lmstudio").join("bin").join("lms");
        if user_lms.exists() {
            return user_lms;
        }
    }
    for candidate in ["/opt/homebrew/bin/lms", "/usr/local/bin/lms"] {
        let path = PathBuf::from(candidate);
        if path.exists() {
            return path;
        }
    }
    PathBuf::from("lms")
}

impl HttpLocalLlmAdapter {
    async fn fetch_ollama(&self, base_url: &str) -> Vec<LlmModel> {
        let url = format!("{}/api/ps", base_url.trim_end_matches('/'));
        let Ok(resp) = self.client.get(&url).send().await else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(parsed) = resp.json::<OllamaPsResponse>().await else {
            return Vec::new();
        };
        parsed
            .models
            .into_iter()
            .map(|m| LlmModel {
                provider: LlmProvider::Ollama,
                name: m.name,
                size_vram_bytes: m.size_vram,
            })
            .collect()
    }

    async fn fetch_lm_studio(&self, base_url: &str) -> Vec<LlmModel> {
        let lms_bin = find_lms_cli();
        let mut cmd = Command::new(&lms_bin);
        cmd.args(["ps", "--json"]).kill_on_drop(true);
        if let Ok(Ok(output)) = tokio::time::timeout(LMS_TIMEOUT, cmd.output()).await {
            if output.status.success() {
                let models = parse_lms_ps_json(&output.stdout);
                if !models.is_empty() {
                    return models;
                }
            }
        }

        let url = format!("{}/api/v0/models", base_url.trim_end_matches('/'));
        let Ok(resp) = self.client.get(&url).send().await else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(parsed) = resp.json::<LmStudioV0ModelsResponse>().await else {
            return Vec::new();
        };
        parsed
            .data
            .into_iter()
            .filter(|m| m.state.as_deref() == Some("loaded"))
            .map(|m| LlmModel {
                provider: LlmProvider::LmStudio,
                name: m.id,
                size_vram_bytes: None,
            })
            .collect()
    }
}

#[async_trait]
impl LlmPort for HttpLocalLlmAdapter {
    async fn list_loaded_models(&self, config: &LlmConfig) -> DomainResult<Vec<LlmModel>> {
        let (mut ollama, lm_studio) = tokio::join!(
            self.fetch_ollama(&config.ollama_url),
            self.fetch_lm_studio(&config.lm_studio_url)
        );
        ollama.extend(lm_studio);
        Ok(ollama)
    }

    async fn unload_model(
        &self,
        config: &LlmConfig,
        provider: LlmProvider,
        model_name: &str,
    ) -> DomainResult<()> {
        let safe_model = validate_model_name(model_name)?;
        match provider {
            LlmProvider::Ollama => {
                let url = format!("{}/api/generate", config.ollama_url.trim_end_matches('/'));
                let body = serde_json::json!({
                    "model": safe_model,
                    "keep_alive": 0
                });
                let resp = self
                    .client
                    .post(&url)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|err| {
                        DomainError::Llm(format!("Ollama unload request failed: {err}"))
                    })?;
                if !resp.status().is_success() {
                    return Err(DomainError::Llm(format!(
                        "Ollama unload returned HTTP {}",
                        resp.status()
                    )));
                }
                Ok(())
            }
            LlmProvider::LmStudio => {
                let lms_bin = find_lms_cli();
                let mut cmd = Command::new(&lms_bin);
                cmd.args(["unload", safe_model]).kill_on_drop(true);
                let output = tokio::time::timeout(LMS_TIMEOUT, cmd.output())
                    .await
                    .map_err(|_| DomainError::Llm("`lms unload` timed out".to_string()))?
                    .map_err(|err| {
                        DomainError::Llm(format!("failed to execute `lms unload`: {err}"))
                    })?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    return Err(DomainError::Llm(format!(
                        "`lms unload {safe_model}` failed: {stderr}"
                    )));
                }
                Ok(())
            }
        }
    }
}
