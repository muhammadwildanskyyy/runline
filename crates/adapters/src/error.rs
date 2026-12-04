use runline_domain::DomainError;
use thiserror::Error;

/// Typed errors produced by concrete infrastructure adapters.
#[derive(Debug, Error)]
pub enum AdapterError {
    #[error("configuration I/O failure at {path}: {source}")]
    ConfigIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("configuration parse failure: {0}")]
    ConfigParse(#[from] DomainError),
    #[error("docker error: {0}")]
    Docker(String),
    #[error("port scanner error: {0}")]
    PortScanner(String),
    #[error("database probe error: {0}")]
    Database(String),
    #[error("llm runtime error: {0}")]
    Llm(String),
    #[error("ci/cd error: {0}")]
    CiCd(String),
    #[error("git scanner error: {0}")]
    Git(String),
    #[error("ipc error: {0}")]
    Ipc(String),
    #[error("telemetry error: {0}")]
    Telemetry(String),
    #[error("terminal launcher error: {0}")]
    Terminal(String),
    #[error("keychain secret error: {0}")]
    SecretStore(String),
    #[error("launch agent error: {0}")]
    LaunchAgent(String),
}

impl From<AdapterError> for DomainError {
    fn from(value: AdapterError) -> Self {
        match value {
            AdapterError::ConfigIo { path, source } => {
                DomainError::Config(format!("failed to read {path}: {source}"))
            }
            AdapterError::ConfigParse(err) => err,
            AdapterError::Docker(msg) => DomainError::Docker(msg),
            AdapterError::PortScanner(msg) => DomainError::PortScanner(msg),
            AdapterError::Database(msg) => DomainError::Database(msg),
            AdapterError::Llm(msg) => DomainError::Llm(msg),
            AdapterError::CiCd(msg) => DomainError::CiCd(msg),
            AdapterError::Git(msg) => DomainError::Git(msg),
            AdapterError::Ipc(msg) => DomainError::Ipc(msg),
            AdapterError::Telemetry(msg) => DomainError::Telemetry(msg),
            AdapterError::Terminal(msg) => DomainError::Terminal(msg),
            AdapterError::SecretStore(msg) => DomainError::SecretStore(msg),
            AdapterError::LaunchAgent(msg) => DomainError::Telemetry(msg),
        }
    }
}
