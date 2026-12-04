use runline_domain::DomainError;
use thiserror::Error;

/// Typed errors produced by the Runline application service layer.
#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("domain error: {0}")]
    Domain(#[from] DomainError),
    #[error("logging setup failed at {path}: {source}")]
    LoggingIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
}
