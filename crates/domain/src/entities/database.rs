use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatabaseKind {
    Postgres,
    Redis,
    MongoDb,
}

impl DatabaseKind {
    pub fn default_uri(self, host: &str, port: u16) -> String {
        match self {
            Self::Postgres => format!("postgresql://{host}:{port}"),
            Self::Redis => format!("redis://{host}:{port}"),
            Self::MongoDb => format!("mongodb://{host}:{port}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbHealth {
    pub kind: DatabaseKind,
    pub host: String,
    pub port: u16,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub message: Option<String>,
    /// Sanitized display URI (never contains embedded credentials or query parameters).
    pub connection_uri: String,
    /// `true` when a custom URI/credential entry exists in macOS Keychain for this database.
    pub has_saved_uri: bool,
}

/// Strips any embedded `user:pass@` userinfo, query parameters, and fragments from a database URI
/// so secrets stored in Keychain never enter `AppSnapshot` or FFI broadcasts.
pub fn sanitize_database_uri(
    raw: &str,
    fallback_kind: DatabaseKind,
    host: &str,
    port: u16,
) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback_kind.default_uri(host, port);
    }

    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return fallback_kind.default_uri(host, port);
    };
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return fallback_kind.default_uri(host, port);
    }

    let before_query = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path_suffix) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx..]),
        None => (before_query, ""),
    };
    let clean_host = match authority.rsplit_once('@') {
        Some((_, host_part)) => host_part,
        None => authority,
    };
    if clean_host.trim().is_empty() {
        return fallback_kind.default_uri(host, port);
    }

    format!("{scheme}://{clean_host}{path_suffix}")
}
