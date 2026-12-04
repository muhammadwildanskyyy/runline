use thiserror::Error;

/// Canonical typed domain error across Runline.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("docker error: {0}")]
    Docker(String),
    #[error("port scanner error: {0}")]
    PortScanner(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("llm error: {0}")]
    Llm(String),
    #[error("ci/cd error: {0}")]
    CiCd(String),
    #[error("git error: {0}")]
    Git(String),
    #[error("ipc error: {0}")]
    Ipc(String),
    #[error("telemetry error: {0}")]
    Telemetry(String),
    #[error("terminal launcher error: {0}")]
    Terminal(String),
    #[error("secret store error: {0}")]
    SecretStore(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("unsupported operation: {0}")]
    Unsupported(String),
}

pub type DomainResult<T> = Result<T, DomainError>;
