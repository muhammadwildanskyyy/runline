use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use percent_encoding::percent_decode_str;
use runline_domain::config::DatabasesConfig;
use runline_domain::entities::{sanitize_database_uri, DatabaseKind, DbHealth};
use runline_domain::ports::{DbProbePort, SecretStorePort};
use runline_domain::{DomainError, DomainResult};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

const PROBE_TIMEOUT: Duration = Duration::from_millis(800);
const DB_KEYCHAIN_SERVICE: &str = "com.runline.database";
const LEGACY_REDIS_KEYCHAIN_SERVICE: &str = "com.runline.redis";
const LEGACY_REDIS_KEYCHAIN_ACCOUNT: &str = "password";

/// Wire-protocol database health & latency probe adapter for PostgreSQL, Redis, and MongoDB.
pub struct TcpWireDbProbeAdapter {
    secrets: Arc<dyn SecretStorePort>,
}

impl TcpWireDbProbeAdapter {
    pub fn new(secrets: Arc<dyn SecretStorePort>) -> Self {
        Self { secrets }
    }

    fn keychain_account(kind: DatabaseKind) -> &'static str {
        match kind {
            DatabaseKind::Postgres => "postgres",
            DatabaseKind::Redis => "redis",
            DatabaseKind::MongoDb => "mongodb",
        }
    }

    async fn read_saved_uri_async(&self, kind: DatabaseKind) -> Option<String> {
        let secrets = Arc::clone(&self.secrets);
        tokio::task::spawn_blocking(move || {
            let account = Self::keychain_account(kind);
            secrets
                .get_secret(DB_KEYCHAIN_SERVICE, account)
                .ok()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .await
        .ok()
        .flatten()
    }

    async fn resolve_display_uri_async(
        &self,
        kind: DatabaseKind,
        host: &str,
        port: u16,
    ) -> (String, bool) {
        match self.read_saved_uri_async(kind).await {
            Some(saved) => (sanitize_database_uri(&saved, kind, host, port), true),
            None => (kind.default_uri(host, port), false),
        }
    }

    async fn resolve_full_uri_async(&self, kind: DatabaseKind, host: &str, port: u16) -> String {
        self.read_saved_uri_async(kind)
            .await
            .unwrap_or_else(|| kind.default_uri(host, port))
    }

    async fn resolve_redis_auth_async(&self) -> Option<(Option<String>, String)> {
        let secrets = Arc::clone(&self.secrets);
        tokio::task::spawn_blocking(move || {
            let saved = secrets
                .get_secret(
                    DB_KEYCHAIN_SERVICE,
                    Self::keychain_account(DatabaseKind::Redis),
                )
                .ok()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(uri) = saved {
                if let Some(creds) = extract_redis_credentials(&uri) {
                    return Some(creds);
                }
            }
            secrets
                .get_secret(LEGACY_REDIS_KEYCHAIN_SERVICE, LEGACY_REDIS_KEYCHAIN_ACCOUNT)
                .ok()
                .flatten()
                .map(|pw| pw.trim().to_string())
                .filter(|pw| !pw.is_empty())
                .map(|pw| (None, pw))
        })
        .await
        .ok()
        .flatten()
    }

    async fn probe_postgres(&self, host: &str, port: u16) -> DbHealth {
        let (uri, has_saved_uri) = self
            .resolve_display_uri_async(DatabaseKind::Postgres, host, port)
            .await;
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
                has_saved_uri,
            },
            Ok(Ok(other)) => DbHealth {
                kind: DatabaseKind::Postgres,
                host: host.to_string(),
                port,
                reachable: true,
                latency_ms: Some(latency_ms),
                message: Some(format!("unexpected handshake byte 0x{other:02x}")),
                connection_uri: uri,
                has_saved_uri,
            },
            Ok(Err(err)) => DbHealth {
                kind: DatabaseKind::Postgres,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some(err.to_string()),
                connection_uri: uri,
                has_saved_uri,
            },
            Err(_) => DbHealth {
                kind: DatabaseKind::Postgres,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some("timeout".to_string()),
                connection_uri: uri,
                has_saved_uri,
            },
        }
    }

    async fn probe_redis(&self, host: &str, port: u16) -> DbHealth {
        let (uri, has_saved_uri) = self
            .resolve_display_uri_async(DatabaseKind::Redis, host, port)
            .await;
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
                    has_saved_uri,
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
                has_saved_uri,
            },
            Ok(Err(err)) => DbHealth {
                kind: DatabaseKind::Redis,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some(err.to_string()),
                connection_uri: uri,
                has_saved_uri,
            },
            Err(_) => DbHealth {
                kind: DatabaseKind::Redis,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some("timeout".to_string()),
                connection_uri: uri,
                has_saved_uri,
            },
        }
    }

    async fn probe_mongodb(&self, host: &str, port: u16) -> DbHealth {
        let (uri, has_saved_uri) = self
            .resolve_display_uri_async(DatabaseKind::MongoDb, host, port)
            .await;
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
                has_saved_uri,
            },
            Ok(Ok(code)) => DbHealth {
                kind: DatabaseKind::MongoDb,
                host: host.to_string(),
                port,
                reachable: true,
                latency_ms: Some(latency_ms),
                message: Some(format!("MongoDB opCode {code}")),
                connection_uri: uri,
                has_saved_uri,
            },
            Ok(Err(err)) => DbHealth {
                kind: DatabaseKind::MongoDb,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some(err.to_string()),
                connection_uri: uri,
                has_saved_uri,
            },
            Err(_) => DbHealth {
                kind: DatabaseKind::MongoDb,
                host: host.to_string(),
                port,
                reachable: false,
                latency_ms: None,
                message: Some("timeout".to_string()),
                connection_uri: uri,
                has_saved_uri,
            },
        }
    }
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub(crate) fn extract_redis_credentials(uri: &str) -> Option<(Option<String>, String)> {
    let (_, rest) = uri.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (user_raw, pass_raw) = match userinfo.split_once(':') {
        Some((u, p)) => (Some(u), p),
        None => (None, userinfo),
    };
    let password = percent_decode_str(pass_raw)
        .decode_utf8()
        .ok()?
        .into_owned();
    if password.is_empty() {
        return None;
    }
    let username = match user_raw {
        Some(u) => {
            Some(percent_decode_str(u).decode_utf8().ok()?.into_owned()).filter(|s| !s.is_empty())
        }
        None => None,
    };
    Some((username, password))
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

    async fn get_connection_uri(
        &self,
        config: &DatabasesConfig,
        kind: DatabaseKind,
    ) -> DomainResult<String> {
        let ep = match kind {
            DatabaseKind::Postgres => &config.postgres,
            DatabaseKind::Redis => &config.redis,
            DatabaseKind::MongoDb => &config.mongodb,
        };
        Ok(self.resolve_full_uri_async(kind, &ep.host, ep.port).await)
    }

    async fn flush_redis(&self, host: &str, port: u16) -> DomainResult<()> {
        if !is_loopback_host(host) {
            return Err(DomainError::Database(format!(
                "refusing unencrypted Redis FLUSHALL on non-loopback host '{host}'"
            )));
        }

        let addr = format!("{host}:{port}");
        let auth = self.resolve_redis_auth_async().await;

        let reply = tokio::time::timeout(Duration::from_secs(2), async {
            let mut stream = TcpStream::connect(&addr).await?;
            flush_redis_over_stream(&mut stream, auth).await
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

pub(crate) async fn flush_redis_over_stream<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    auth: Option<(Option<String>, String)>,
) -> std::io::Result<String> {
    if let Some((maybe_user, pw)) = auth {
        let cmd = match maybe_user {
            Some(user) => format!(
                "*3\r\n$4\r\nAUTH\r\n${}\r\n{}\r\n${}\r\n{}\r\n",
                user.len(),
                user,
                pw.len(),
                pw
            ),
            None => format!("*2\r\n$4\r\nAUTH\r\n${}\r\n{}\r\n", pw.len(), pw),
        };
        stream.write_all(cmd.as_bytes()).await?;
        let mut auth_buf = [0_u8; 128];
        let auth_n = stream.read(&mut auth_buf).await?;
        let auth_reply = String::from_utf8_lossy(&auth_buf[..auth_n])
            .trim()
            .to_string();
        if !auth_reply.starts_with("+OK") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("Redis AUTH failed: {auth_reply}"),
            ));
        }
    }
    stream.write_all(b"*1\r\n$8\r\nFLUSHALL\r\n").await?;
    let mut buf = [0_u8; 128];
    let n = stream.read(&mut buf).await?;
    Ok(String::from_utf8_lossy(&buf[..n]).trim().to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    struct MemSecrets {
        entries: Mutex<HashMap<(String, String), String>>,
    }

    impl MemSecrets {
        fn with(items: Vec<(&str, &str, &str)>) -> Arc<Self> {
            let mut map = HashMap::new();
            for (s, a, v) in items {
                map.insert((s.to_string(), a.to_string()), v.to_string());
            }
            Arc::new(Self {
                entries: Mutex::new(map),
            })
        }
    }

    impl SecretStorePort for MemSecrets {
        fn get_secret(&self, service: &str, account: &str) -> DomainResult<Option<String>> {
            let guard = self
                .entries
                .lock()
                .map_err(|e| DomainError::SecretStore(e.to_string()))?;
            Ok(guard
                .get(&(service.to_string(), account.to_string()))
                .cloned())
        }

        fn set_secret(&self, service: &str, account: &str, secret: &str) -> DomainResult<()> {
            let mut guard = self
                .entries
                .lock()
                .map_err(|e| DomainError::SecretStore(e.to_string()))?;
            guard.insert(
                (service.to_string(), account.to_string()),
                secret.to_string(),
            );
            Ok(())
        }
    }

    #[tokio::test]
    async fn probe_sanitizes_uri_while_get_connection_uri_returns_full_secret() -> DomainResult<()>
    {
        let secrets = MemSecrets::with(vec![(
            DB_KEYCHAIN_SERVICE,
            "postgres",
            "postgresql://alice:s3cr3t_pw@127.0.0.1:59999/app?sslmode=disable",
        )]);
        let adapter = TcpWireDbProbeAdapter::new(secrets);
        let mut cfg = DatabasesConfig::default();
        cfg.postgres.port = 59999;
        cfg.redis.enabled = false;
        cfg.mongodb.enabled = false;

        let health = adapter.probe_all(&cfg).await?;
        assert_eq!(health.len(), 1);
        assert!(health[0].has_saved_uri);
        assert_eq!(health[0].connection_uri, "postgresql://127.0.0.1:59999/app");
        assert!(!health[0].connection_uri.contains("s3cr3t_pw"));

        let full = adapter
            .get_connection_uri(&cfg, DatabaseKind::Postgres)
            .await?;
        assert_eq!(
            full,
            "postgresql://alice:s3cr3t_pw@127.0.0.1:59999/app?sslmode=disable"
        );
        Ok(())
    }

    #[tokio::test]
    async fn flush_redis_rejects_non_loopback_and_aborts_when_auth_fails(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let secrets = MemSecrets::with(vec![(
            DB_KEYCHAIN_SERVICE,
            "redis",
            "redis://:wrong_pw@127.0.0.1:6379",
        )]);
        let adapter = TcpWireDbProbeAdapter::new(secrets);

        let remote_err = adapter.flush_redis("10.0.0.5", 6379).await;
        assert!(remote_err.is_err());

        let (mut client, mut server) = tokio::io::duplex(256);
        let saw_flushall = Arc::new(Mutex::new(false));
        let saw_flushall_srv = Arc::clone(&saw_flushall);

        let srv = tokio::spawn(async move {
            let mut buf = [0_u8; 256];
            if let Ok(n) = server.read(&mut buf).await {
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.contains("FLUSHALL") {
                    if let Ok(mut g) = saw_flushall_srv.lock() {
                        *g = true;
                    }
                }
                let _ = server
                    .write_all(b"-WRONGPASS invalid username-password pair\r\n")
                    .await;
            }
            let mut extra = [0_u8; 256];
            if let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_millis(100), server.read(&mut extra)).await
            {
                if n > 0 && String::from_utf8_lossy(&extra[..n]).contains("FLUSHALL") {
                    if let Ok(mut g) = saw_flushall_srv.lock() {
                        *g = true;
                    }
                }
            }
        });

        let res = flush_redis_over_stream(&mut client, Some((None, "wrong_pw".to_string()))).await;
        assert!(res.is_err());
        drop(client);
        let _ = srv.await;
        let flushed = *saw_flushall.lock().map_err(|e| format!("{e}"))?;
        assert!(!flushed, "FLUSHALL must not be sent after AUTH failure");
        Ok(())
    }
}
