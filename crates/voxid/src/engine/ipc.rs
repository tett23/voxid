//! Newline-delimited JSON (NDJSON) IPC over Unix domain sockets (`engine.sock`)
//! with `0o700` directory / `0o600` socket permissions and peer credential
//! verification (ADR 0162).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::lock::{current_euid, ensure_private_dir};
use super::{EngineError, IpcRequest, IpcResponse, PeerCredentials};

/// Reads the OS-verified effective UID (and PID where supported) of the connected
/// Unix domain socket peer.
///
/// - On Linux/Android: `getsockopt(SOL_SOCKET, SO_PEERCRED)`.
/// - On macOS/BSD: `getpeereid(2)` (plus `LOCAL_PEERPID` on macOS).
/// - On Windows (future named-pipe transport): compare client token SID via
///   `ImpersonateNamedPipeClient` + `OpenThreadToken` + `GetTokenInformation(TokenUser)`.
pub fn read_peer_credentials(stream: &UnixStream) -> Result<PeerCredentials, EngineError> {
    let fd = stream.as_raw_fd();

    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = core::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: Valid fd and correctly sized `ucred` buffer.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast::<libc::c_void>(),
                &mut len,
            )
        };
        if rc != 0 {
            return Err(EngineError::Ipc(format!(
                "SO_PEERCRED failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(PeerCredentials {
            uid: cred.uid,
            pid: (cred.pid > 0).then_some(cred.pid as u32),
        })
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        // SAFETY: Valid fd and writable `uid`/`gid` out-pointers.
        let rc = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
        if rc != 0 {
            return Err(EngineError::Ipc(format!(
                "getpeereid failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        #[cfg(target_os = "macos")]
        let pid = {
            // SOL_LOCAL = 0, LOCAL_PEERPID = 0x002 on macOS.
            let mut peer_pid: libc::pid_t = 0;
            let mut len = core::mem::size_of::<libc::pid_t>() as libc::socklen_t;
            // SAFETY: Valid fd and correctly sized `pid_t` buffer.
            let pid_rc = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_LOCAL,
                    libc::LOCAL_PEERPID,
                    (&mut peer_pid as *mut libc::pid_t).cast::<libc::c_void>(),
                    &mut len,
                )
            };
            if pid_rc == 0 && peer_pid > 0 {
                Some(peer_pid as u32)
            } else {
                None
            }
        };
        #[cfg(not(target_os = "macos"))]
        let pid = None;
        Ok(PeerCredentials { uid, pid })
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    {
        let _ = fd;
        Err(EngineError::UnsupportedTarget(
            "peer credential inspection is not implemented on this platform".to_string(),
        ))
    }
}

/// Unix domain socket server accepting 1-request / 1-response NDJSON connections.
pub struct IpcServer {
    listener: UnixListener,
    socket_path: PathBuf,
    expected_uid: u32,
}

impl IpcServer {
    /// Binds a non-blocking [`UnixListener`] at `socket_path`, enforcing `0o700`
    /// on the parent directory and `0o600` on the socket file.
    pub fn bind(socket_path: &Path) -> Result<Self, EngineError> {
        if let Some(parent) = socket_path.parent()
            && !parent.as_os_str().is_empty()
        {
            ensure_private_dir(parent)?;
        }
        if socket_path.exists() {
            let _ = fs::remove_file(socket_path);
        }
        let listener = UnixListener::bind(socket_path)
            .map_err(|e| EngineError::Ipc(format!("bind {}: {e}", socket_path.display())))?;
        fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600))
            .map_err(|e| EngineError::Ipc(format!("chmod 0600 {}: {e}", socket_path.display())))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| EngineError::Ipc(format!("set_nonblocking: {e}")))?;
        Ok(Self {
            listener,
            socket_path: socket_path.to_path_buf(),
            expected_uid: current_euid(),
        })
    }

    /// Returns the expected peer UID enforced for incoming connections.
    #[must_use]
    pub const fn expected_uid(&self) -> u32 {
        self.expected_uid
    }

    /// Returns the bound socket path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.socket_path
    }

    /// Polls for pending connections, verifies peer UID against `self.expected_uid`,
    /// and dispatches accepted requests to `handler`.
    pub fn poll(
        &self,
        mut handler: impl FnMut(IpcRequest) -> IpcResponse,
    ) -> Result<usize, EngineError> {
        self.poll_with_peer_reader(read_peer_credentials, &mut handler)
    }

    /// Polls for pending connections using a custom peer-credential reader hook
    /// (for unit testing mismatched-UID rejection without root privileges).
    pub fn poll_with_peer_reader(
        &self,
        mut read_creds: impl FnMut(&UnixStream) -> Result<PeerCredentials, EngineError>,
        handler: &mut impl FnMut(IpcRequest) -> IpcResponse,
    ) -> Result<usize, EngineError> {
        let mut handled = 0;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    match read_creds(&stream) {
                        Ok(creds) if creds.uid == self.expected_uid => {
                            let _ = handle_connection(stream, handler);
                            handled += 1;
                        }
                        Ok(_) | Err(_) => {
                            // Immediately drop unauthorized connections without invoking handler.
                            drop(stream);
                        }
                    }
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
