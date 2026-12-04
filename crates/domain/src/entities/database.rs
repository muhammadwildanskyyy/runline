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
    pub connection_uri: String,
}
