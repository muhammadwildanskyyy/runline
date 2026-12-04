use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use runline_domain::entities::IpcMessage;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::AdapterError;

/// Returns the effective user ID of the current process.
#[allow(unsafe_code)]
pub fn current_uid() -> u32 {
    // SAFETY: `libc::geteuid()` takes no pointers and always succeeds on macOS/POSIX.
    unsafe { libc::geteuid() }
}

/// Returns the per-user Unix Domain Socket path `/tmp/runline-<uid>.sock`.
pub fn default_socket_path(uid: u32) -> PathBuf {
    PathBuf::from(format!("/tmp/runline-{uid}.sock"))
}

/// NDJSON Unix Domain Socket server listening on `/tmp/runline-<uid>.sock` (`0600`).
pub struct UnixSocketIpcServer;

impl UnixSocketIpcServer {
    /// Binds the socket with mode `0600` and serves incoming NDJSON lines until `cancel` triggers.
    pub async fn bind_and_serve(
        socket_path: PathBuf,
        cancel: CancellationToken,
        tx: mpsc::Sender<IpcMessage>,
    ) -> Result<(), AdapterError> {
        if socket_path.exists() {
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
                            let client_tx = tx.clone();
                            let client_cancel = cancel.clone();
                            tokio::spawn(async move {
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
    let reader = BufReader::new(stream);
    let mut lines = reader.lines();

    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            next_line = lines.next_line() => {
                match next_line {
                    Ok(Some(line)) => {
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
                    Ok(None) | Err(_) => break,
                }
            }
        }
    }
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
