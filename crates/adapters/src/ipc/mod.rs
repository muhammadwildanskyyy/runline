use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use runline_domain::entities::IpcMessage;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::error::AdapterError;

pub const MAX_IPC_LINE_BYTES: usize = 64 * 1024;
const MAX_IPC_CONCURRENT_CLIENTS: usize = 16;
const IPC_CLIENT_IDLE_TIMEOUT: Duration = Duration::from_secs(5);

/// Returns the effective user ID of the current process.
#[allow(unsafe_code)]
pub fn current_uid() -> u32 {
    // SAFETY: `libc::geteuid()` takes no pointers and always succeeds on macOS/POSIX.
    unsafe { libc::geteuid() }
}

/// Returns the per-user Unix Domain Socket path inside a `0700` user-owned runtime directory:
/// `~/Library/Application Support/Runline/runline-<uid>.sock` (or `$TMPDIR/runline-<uid>/runline-<uid>.sock`).
pub fn default_socket_path(uid: u32) -> PathBuf {
    let base_dir = match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) => home
            .join("Library")
            .join("Application Support")
            .join("Runline"),
        None => std::env::temp_dir().join(format!("runline-{uid}")),
    };
    base_dir.join(format!("runline-{uid}.sock"))
}

/// NDJSON Unix Domain Socket server listening with mode `0600` inside a `0700` user directory.
pub struct UnixSocketIpcServer;

impl UnixSocketIpcServer {
    /// Binds the socket with mode `0600` and serves incoming NDJSON lines until `cancel` triggers.
    pub async fn bind_and_serve(
        socket_path: PathBuf,
        cancel: CancellationToken,
        tx: mpsc::Sender<IpcMessage>,
    ) -> Result<(), AdapterError> {
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                AdapterError::Ipc(format!(
                    "failed to create IPC socket directory {}: {err}",
                    parent.display()
                ))
            })?;
            let dir_perms = std::fs::Permissions::from_mode(0o700);
            std::fs::set_permissions(parent, dir_perms).map_err(|err| {
                AdapterError::Ipc(format!(
                    "failed to chmod 0700 on {}: {err}",
                    parent.display()
                ))
            })?;
        }

        if std::fs::symlink_metadata(&socket_path).is_ok() {
            let _ = std::fs::remove_file(&socket_path);
        }

        let listener = UnixListener::bind(&socket_path).map_err(|err| {
            AdapterError::Ipc(format!(
                "failed to bind Unix socket {}: {err}",
                socket_path.display()
            ))
        })?;

        let perms = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&socket_path, perms).map_err(|err| {
            AdapterError::Ipc(format!(
                "failed to chmod 0600 on {}: {err}",
                socket_path.display()
            ))
        })?;

        let permits = Arc::new(Semaphore::new(MAX_IPC_CONCURRENT_CLIENTS));
        tracing::info!(path = %socket_path.display(), "Unix socket IPC server listening");

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    tracing::debug!("Unix socket IPC server shutting down");
                    break;
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, _addr)) => {
                            let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                                tracing::warn!("Unix socket IPC client limit reached; dropping connection");
                                continue;
                            };
                            let client_tx = tx.clone();
                            let client_cancel = cancel.clone();
                            tokio::spawn(async move {
                                let _permit = permit;
                                handle_client(stream, client_cancel, client_tx).await;
                            });
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "Unix socket accept error");
                        }
                    }
                }
            }
        }

        let _ = std::fs::remove_file(&socket_path);
        Ok(())
    }
}

pub(crate) async fn handle_client(
    stream: UnixStream,
    cancel: CancellationToken,
    tx: mpsc::Sender<IpcMessage>,
) {
    let mut reader = BufReader::new(stream);

    loop {
        let read_fut = read_bounded_line(&mut reader, MAX_IPC_LINE_BYTES);
        let line_res = tokio::select! {
            _ = cancel.cancelled() => break,
            res = tokio::time::timeout(IPC_CLIENT_IDLE_TIMEOUT, read_fut) => res,
        };

        match line_res {
            Ok(Ok(Some(line))) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<IpcMessage>(trimmed) {
                    Ok(msg) => {
                        if tx.send(msg).await.is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "ignored malformed IPC NDJSON message");
                    }
                }
            }
            Ok(Ok(None)) => break,
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "closing IPC client after read error");
                break;
            }
            Err(_) => {
                tracing::debug!("closing idle IPC client after timeout");
                break;
            }
        }
    }
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(newline_idx) = available.iter().position(|&b| b == b'\n') {
            let chunk_len = newline_idx + 1;
            if buf.len().saturating_add(chunk_len) > max_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "IPC line exceeds maximum size",
                ));
            }
            buf.extend_from_slice(&available[..chunk_len]);
            reader.consume(chunk_len);
            break;
        }
        if buf.len().saturating_add(available.len()) > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "IPC line exceeds maximum size",
            ));
        }
        let len = available.len();
        buf.extend_from_slice(available);
        reader.consume(len);
    }

    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

/// Sends a single NDJSON `IpcMessage` over the Unix Domain Socket with a short timeout.
pub async fn send_ipc_message(socket_path: &Path, msg: &IpcMessage) -> Result<(), AdapterError> {
    let mut payload = serde_json::to_string(msg)
        .map_err(|err| AdapterError::Ipc(format!("failed to serialize IPC message: {err}")))?;
    payload.push('\n');

    let mut stream =
        tokio::time::timeout(Duration::from_millis(500), UnixStream::connect(socket_path))
            .await
            .map_err(|_| AdapterError::Ipc("IPC socket connect timed out".to_string()))?
            .map_err(|err| AdapterError::Ipc(format!("IPC socket connect failed: {err}")))?;

    tokio::time::timeout(
        Duration::from_millis(500),
        stream.write_all(payload.as_bytes()),
    )
    .await
    .map_err(|_| AdapterError::Ipc("IPC socket write timed out".to_string()))?
    .map_err(|err| AdapterError::Ipc(format!("IPC socket write failed: {err}")))?;

    let _ = stream.flush().await;
    Ok(())
}
