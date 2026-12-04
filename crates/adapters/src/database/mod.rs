use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use runline_domain::config::DatabasesConfig;
use runline_domain::entities::{DatabaseKind, DbHealth};
use runline_domain::ports::{DbProbePort, SecretStorePort};
use runline_domain::{DomainError, DomainResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const PROBE_TIMEOUT: Duration = Duration::from_millis(800);
const DB_KEYCHAIN_SERVICE: &str = "com.runline.database";

/// Wire-protocol database health & latency probe adapter for PostgreSQL, Redis, and MongoDB.
pub struct TcpWireDbProbeAdapter {
    secrets: Arc<dyn SecretStorePort>,
}

impl TcpWireDbProbeAdapter {
    pub fn new(secrets: Arc<dyn SecretStorePort>) -> Self {
        Self { secrets }
    }

    fn resolve_uri(&self, kind: DatabaseKind, host: &str, port: u16) -> String {
        let account = match kind {
            DatabaseKind::Postgres => "postgres",
            DatabaseKind::Redis => "redis",
            DatabaseKind::MongoDb => "mongodb",
        };
        self.secrets
            .get_secret(DB_KEYCHAIN_SERVICE, account)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| kind.default_uri(host, port))
    }

    async fn probe_postgres(&self, host: &str, port: u16) -> DbHealth {
        let uri = self.resolve_uri(DatabaseKind::Postgres, host, port);
        let addr = format!("{host}:{port}");
        let start = Instant::now();

        let result = tokio::time::timeout(PROBE_TIMEOUT, async {
            let mut stream = TcpStream::connect(&addr).await?;
            // PostgreSQL SSLRequest message (length=8, code=80877103)
            let ssl_req: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];
            stream.write_all(&ssl_req).await?;
            let mut resp = [0_u8; 1];
            stream.read_exact(&mut resp).await?;
            Ok::<u8, std::io::Error>(resp[0])
        })
        .await;

        let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(0);
        match result {
            Ok(Ok(b'S' | b'N')) => DbHealth {
                kind: DatabaseKind::Postgres,
                host: host.to_string(),
                port,
                reachable: true,
                latency_ms: Some(latency_ms),
                message: Some("PostgreSQL ready".to_string()),
                connection_uri: uri,
            },
            Ok(Ok(other)) => DbHealth {
                kind: DatabaseKind::Postgres,
                host: host.to_string(),
                port,
                reachable: true,
                latency_ms: Some(latency_ms),
                message: Some(format!("unexpected handshake byte 0x{other:02x}")),
                connection_uri: uri,
            },
            Ok(Err(err)) => DbHealth {
                kind: DatabaseKind::Postgres,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some(err.to_string()),
                connection_uri: uri,
            },
            Err(_) => DbHealth {
                kind: DatabaseKind::Postgres,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some("timeout".to_string()),
                connection_uri: uri,
            },
        }
    }

    async fn probe_redis(&self, host: &str, port: u16) -> DbHealth {
        let uri = self.resolve_uri(DatabaseKind::Redis, host, port);
        let addr = format!("{host}:{port}");
        let start = Instant::now();

        let result = tokio::time::timeout(PROBE_TIMEOUT, async {
            let mut stream = TcpStream::connect(&addr).await?;
            stream.write_all(b"*1\r\n$4\r\nPING\r\n").await?;
            let mut buf = [0_u8; 64];
            let n = stream.read(&mut buf).await?;
            Ok::<String, std::io::Error>(String::from_utf8_lossy(&buf[..n]).trim().to_string())
        })
        .await;

        let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(0);
        match result {
            Ok(Ok(reply)) if reply.starts_with("+PONG") || reply.starts_with("-NOAUTH") => {
                DbHealth {
                    kind: DatabaseKind::Redis,
                    host: host.to_string(),
                    port,
                    reachable: true,
                    latency_ms: Some(latency_ms),
                    message: Some(if reply.starts_with("-NOAUTH") {
                        "Redis auth required".to_string()
                    } else {
                        "PONG".to_string()
                    }),
                    connection_uri: uri,
                }
            }
            Ok(Ok(reply)) => DbHealth {
                kind: DatabaseKind::Redis,
                host: host.to_string(),
                port,
                reachable: !reply.is_empty(),
                latency_ms: Some(latency_ms),
                message: Some(reply),
                connection_uri: uri,
            },
            Ok(Err(err)) => DbHealth {
                kind: DatabaseKind::Redis,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some(err.to_string()),
                connection_uri: uri,
            },
            Err(_) => DbHealth {
                kind: DatabaseKind::Redis,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some("timeout".to_string()),
                connection_uri: uri,
            },
        }
    }

    async fn probe_mongodb(&self, host: &str, port: u16) -> DbHealth {
        let uri = self.resolve_uri(DatabaseKind::MongoDb, host, port);
        let addr = format!("{host}:{port}");
        let start = Instant::now();

        let result = tokio::time::timeout(PROBE_TIMEOUT, async {
            let mut stream = TcpStream::connect(&addr).await?;
            let frame = build_mongo_hello_op_msg();
            stream.write_all(&frame).await?;
            let mut header = [0_u8; 16];
            stream.read_exact(&mut header).await?;
            let op_code = i32::from_le_bytes([header[12], header[13], header[14], header[15]]);
            Ok::<i32, std::io::Error>(op_code)
        })
        .await;

        let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(0);
        match result {
            Ok(Ok(2013)) => DbHealth {
                kind: DatabaseKind::MongoDb,
                host: host.to_string(),
                port,
                reachable: true,
                latency_ms: Some(latency_ms),
                message: Some("MongoDB OP_MSG OK".to_string()),
                connection_uri: uri,
            },
            Ok(Ok(code)) => DbHealth {
                kind: DatabaseKind::MongoDb,
                host: host.to_string(),
                port,
                reachable: true,
                latency_ms: Some(latency_ms),
                message: Some(format!("MongoDB opCode {code}")),
                connection_uri: uri,
            },
            Ok(Err(err)) => DbHealth {
                kind: DatabaseKind::MongoDb,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some(err.to_string()),
                connection_uri: uri,
            },
            Err(_) => DbHealth {
                kind: DatabaseKind::MongoDb,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some("timeout".to_string()),
                connection_uri: uri,
            },
        }
    }
}

/// Builds a MongoDB `OP_MSG` (opCode 2013) frame with `{"hello": 1, "$db": "admin"}`.
pub fn build_mongo_hello_op_msg() -> Vec<u8> {
    // BSON doc: {"hello": int32(1), "$db": "admin"}
    let mut doc = Vec::new();
    doc.extend_from_slice(&[0_u8; 4]); // placeholder length
    doc.push(0x10); // int32
    doc.extend_from_slice(b"hello\0");
    doc.extend_from_slice(&1_i32.to_le_bytes());
    doc.push(0x02); // utf8 string
    doc.extend_from_slice(b"$db\0");
    doc.extend_from_slice(&6_i32.to_le_bytes()); // "admin\0" len
    doc.extend_from_slice(b"admin\0");
    doc.push(0x00);
    let doc_len = i32::try_from(doc.len()).unwrap_or(0).to_le_bytes();
    doc[0..4].copy_from_slice(&doc_len);

    let total_len = i32::try_from(16 + 4 + 1 + doc.len()).unwrap_or(0);
    let mut frame = Vec::with_capacity(usize::try_from(total_len).unwrap_or(64));
    frame.extend_from_slice(&total_len.to_le_bytes()); // messageLength
    frame.extend_from_slice(&1_i32.to_le_bytes()); // requestID
    frame.extend_from_slice(&0_i32.to_le_bytes()); // responseTo
    frame.extend_from_slice(&2013_i32.to_le_bytes()); // OP_MSG
    frame.extend_from_slice(&0_u32.to_le_bytes()); // flagBits
    frame.push(0x00); // section kind 0 (body)
    frame.extend_from_slice(&doc);
    frame
}

#[async_trait]
impl DbProbePort for TcpWireDbProbeAdapter {
    async fn probe_all(&self, config: &DatabasesConfig) -> DomainResult<Vec<DbHealth>> {
        let pg_fut = async {
            if config.postgres.enabled {
                Some(
                    self.probe_postgres(&config.postgres.host, config.postgres.port)
                        .await,
                )
            } else {
                None
            }
        };
        let redis_fut = async {
            if config.redis.enabled {
                Some(
                    self.probe_redis(&config.redis.host, config.redis.port)
                        .await,
                )
            } else {
                None
            }
        };
        let mongo_fut = async {
            if config.mongodb.enabled {
                Some(
                    self.probe_mongodb(&config.mongodb.host, config.mongodb.port)
                        .await,
                )
            } else {
                None
            }
        };

        let (pg, redis, mongo) = tokio::join!(pg_fut, redis_fut, mongo_fut);
        Ok([pg, redis, mongo].into_iter().flatten().collect())
    }

    async fn flush_redis(&self, host: &str, port: u16) -> DomainResult<()> {
        let addr = format!("{host}:{port}");
        let password = self
            .secrets
            .get_secret("com.runline.redis", "password")
            .ok()
            .flatten();

        let reply = tokio::time::timeout(Duration::from_secs(2), async {
            let mut stream = TcpStream::connect(&addr).await?;
            if let Some(pw) = password {
                let cmd = format!("*2\r\n$4\r\nAUTH\r\n${}\r\n{}\r\n", pw.len(), pw);
                stream.write_all(cmd.as_bytes()).await?;
                let mut auth_buf = [0_u8; 128];
                let _ = stream.read(&mut auth_buf).await?;
            }
            stream.write_all(b"*1\r\n$8\r\nFLUSHALL\r\n").await?;
            let mut buf = [0_u8; 128];
            let n = stream.read(&mut buf).await?;
            Ok::<String, std::io::Error>(String::from_utf8_lossy(&buf[..n]).trim().to_string())
        })
        .await
        .map_err(|_| DomainError::Database("Redis FLUSHALL timed out".to_string()))?
        .map_err(|err| DomainError::Database(format!("Redis FLUSHALL failed: {err}")))?;

        if !reply.starts_with("+OK") {
            return Err(DomainError::Database(format!(
                "Redis FLUSHALL rejected: {reply}"
            )));
        }
        Ok(())
    }
}
