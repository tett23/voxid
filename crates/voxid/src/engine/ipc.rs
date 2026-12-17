//! Newline-delimited JSON (NDJSON) IPC over Unix domain sockets (`engine.sock`).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{EngineError, IpcRequest, IpcResponse};

/// Unix domain socket server accepting 1-request / 1-response NDJSON connections.
pub struct IpcServer {
    listener: UnixListener,
    socket_path: PathBuf,
}

impl IpcServer {
    /// Binds a non-blocking [`UnixListener`] at `socket_path`, removing any stale socket file.
    pub fn bind(socket_path: &Path) -> Result<Self, EngineError> {
        if let Some(parent) = socket_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| EngineError::Ipc(format!("create socket dir: {e}")))?;
        }
        if socket_path.exists() {
            let _ = fs::remove_file(socket_path);
        }
        let listener = UnixListener::bind(socket_path)
            .map_err(|e| EngineError::Ipc(format!("bind {}: {e}", socket_path.display())))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| EngineError::Ipc(format!("set_nonblocking: {e}")))?;
        Ok(Self {
            listener,
            socket_path: socket_path.to_path_buf(),
        })
    }

    /// Returns the bound socket path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.socket_path
    }

    /// Polls for pending connections and handles each request via `handler`.
    pub fn poll(
        &self,
        mut handler: impl FnMut(IpcRequest) -> IpcResponse,
    ) -> Result<usize, EngineError> {
        let mut handled = 0;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let _ = handle_connection(stream, &mut handler);
                    handled += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(EngineError::Ipc(format!("accept: {e}"))),
            }
        }
        Ok(handled)
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
    }
}

fn handle_connection(
    mut stream: UnixStream,
    handler: &mut impl FnMut(IpcRequest) -> IpcResponse,
) -> Result<(), EngineError> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        reader
            .read_line(&mut line)
            .map_err(|e| EngineError::Ipc(format!("read request: {e}")))?;
    }

    let response = match serde_json::from_str::<IpcRequest>(line.trim()) {
        Ok(req) => handler(req),
        Err(err) => IpcResponse::Error {
            code: "invalid_request".to_string(),
            message: err.to_string(),
        },
    };

    let encoded = serde_json::to_string(&response)
        .map_err(|e| EngineError::Ipc(format!("encode response: {e}")))?;
    writeln!(stream, "{encoded}")
        .and_then(|()| stream.flush())
        .map_err(|e| EngineError::Ipc(format!("write response: {e}")))?;
    Ok(())
}

/// Client helper for sending one [`IpcRequest`] and receiving one [`IpcResponse`].
pub struct IpcClient;

impl IpcClient {
    /// Connects to `socket_path` and sends one NDJSON request.
    pub fn send(socket_path: &Path, request: &IpcRequest) -> Result<IpcResponse, EngineError> {
        send_ipc_request(socket_path, request)
    }
}

/// Sends one [`IpcRequest`] over `socket_path` and returns the [`IpcResponse`].
///
/// Returns [`EngineError::NotRunning`] when the socket does not exist or refuses connection.
pub fn send_ipc_request(
    socket_path: &Path,
    request: &IpcRequest,
) -> Result<IpcResponse, EngineError> {
    let mut stream = match UnixStream::connect(socket_path) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(EngineError::NotRunning);
        }
        Err(e) => return Err(EngineError::Ipc(format!("connect: {e}"))),
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let encoded = serde_json::to_string(request)
        .map_err(|e| EngineError::Ipc(format!("encode request: {e}")))?;
    writeln!(stream, "{encoded}")
        .and_then(|()| stream.flush())
        .map_err(|e| EngineError::Ipc(format!("write request: {e}")))?;

    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    reader
        .read_line(&mut line)
        .map_err(|e| EngineError::Ipc(format!("read response: {e}")))?;
    if line.trim().is_empty() {
        return Err(EngineError::Ipc("empty IPC response".to_string()));
    }
    serde_json::from_str::<IpcResponse>(line.trim())
        .map_err(|e| EngineError::Ipc(format!("decode response: {e}")))
}
