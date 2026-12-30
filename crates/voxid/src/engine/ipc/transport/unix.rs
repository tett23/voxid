//! Unix domain socket transport for the engine IPC (`engine.sock`) with
//! `0o700` directory / `0o600` socket permissions and `SO_PEERCRED` /
//! `getpeereid` peer verification (ADR 0162, root ADR 0226 section 4).

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::engine::ipc::{HelloFailure, IpcWaitOutcome, MAX_IPC_CONNECTIONS};
use crate::engine::lock::{
    current_euid, ensure_private_dir, player_socket_file_path, socket_file_path,
};
use crate::engine::{EngineError, PeerCredentials, PeerUserId};

/// Address of the engine IPC endpoint: the `engine.sock` path on Unix.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IpcEndpoint(PathBuf);

impl IpcEndpoint {
    /// Returns the socket path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl std::fmt::Display for IpcEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

impl From<PathBuf> for IpcEndpoint {
    fn from(path: PathBuf) -> Self {
        Self(path)
    }
}

impl From<&Path> for IpcEndpoint {
    fn from(path: &Path) -> Self {
        Self(path.to_path_buf())
    }
}

impl From<&PathBuf> for IpcEndpoint {
    fn from(path: &PathBuf) -> Self {
        Self(path.clone())
    }
}

impl From<&IpcEndpoint> for IpcEndpoint {
    fn from(endpoint: &IpcEndpoint) -> Self {
        endpoint.clone()
    }
}

/// Returns the engine endpoint for `runtime_dir`: `<runtime_dir>/engine.sock`.
#[must_use]
pub fn engine_endpoint(runtime_dir: &Path) -> IpcEndpoint {
    IpcEndpoint(socket_file_path(runtime_dir))
}

/// Returns the endpoint of the player for `runtime_dir`: `<runtime_dir>/player.sock`.
#[must_use]
pub fn player_endpoint(runtime_dir: &Path) -> IpcEndpoint {
    IpcEndpoint(player_socket_file_path(runtime_dir))
}

/// Server side of an accepted connection.
pub type AcceptedStream = UnixStream;
/// Client side of a connection.
pub type ClientStream = UnixStream;
/// Per-connection key snapshotted for [`Listener::wait`].
pub(in crate::engine::ipc) type ConnWaitKey = RawFd;
/// Identifier of a [`WakeupPipe`] passed to `IpcServer::wait_for_readiness`.
pub type WakeupFd = RawFd;

/// Returns the identity the server requires of every peer (the effective UID).
#[must_use]
pub fn current_user_id() -> PeerUserId {
    current_euid()
}

/// Non-blocking listening socket.
pub(in crate::engine::ipc) struct Listener {
    listener: UnixListener,
    endpoint: IpcEndpoint,
}

impl Listener {
    /// Binds `endpoint`, enforcing `0o700` on the parent directory and `0o600` on the socket.
    pub(in crate::engine::ipc) fn bind(endpoint: &IpcEndpoint) -> Result<Self, EngineError> {
        let socket_path = endpoint.path();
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
            endpoint: endpoint.clone(),
        })
    }

    pub(in crate::engine::ipc) const fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Accepts one pending connection without blocking.
    pub(in crate::engine::ipc) fn accept(&self) -> io::Result<Option<AcceptedStream>> {
        match self.listener.accept() {
            Ok((stream, _)) => Ok(Some(stream)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Waits with `poll(2)` until the listener, a connection, or `wakeup_fd` is readable.
    pub(in crate::engine::ipc) fn wait(
        &self,
        conns: &[ConnWaitKey],
        timeout: Duration,
        wakeup_fd: Option<WakeupFd>,
    ) -> Result<IpcWaitOutcome, EngineError> {
        let mut fds = [libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        }; MAX_WAIT_POLL_FDS];
        let mut nfds: usize = 0;

        fds[nfds] = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        nfds += 1;
        for &fd in conns.iter().take(MAX_IPC_CONNECTIONS) {
            fds[nfds] = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            nfds += 1;
        }

        let wakeup_idx = match wakeup_fd {
            Some(fd) if fd < 0 => {
                return Err(EngineError::Ipc(format!(
                    "invalid negative wakeup_fd: {fd}"
                )));
            }
            Some(fd) => {
                let idx = nfds;
                fds[nfds] = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                nfds += 1;
                Some(idx)
            }
            None => None,
        };

        let timeout_ms = duration_to_poll_timeout_ms(timeout);
        // SAFETY: `fds` is initialized on the stack with `1 <= nfds <= MAX_WAIT_POLL_FDS`.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), nfds as libc::nfds_t, timeout_ms) };
        if rc == 0 {
            Ok(IpcWaitOutcome::TimedOut)
        } else if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                Ok(IpcWaitOutcome::Interrupted)
            } else {
                Err(EngineError::Ipc(format!("poll failed: {err}")))
            }
        } else {
            let wakeup_ready = wakeup_idx.is_some_and(|idx| fds[idx].revents != 0);
            Ok(IpcWaitOutcome::Ready { wakeup_ready })
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.endpoint.path());
    }
}

/// Maximum `pollfd` entries on the stack: listener + clients + optional wakeup fd.
const MAX_WAIT_POLL_FDS: usize = 1 + MAX_IPC_CONNECTIONS + 1;

/// Returns the wait key of an accepted stream.
pub(in crate::engine::ipc) fn wait_key(stream: &AcceptedStream) -> ConnWaitKey {
    stream.as_raw_fd()
}

/// Prepares a peer-verified stream for servicing (non-blocking reads).
pub(in crate::engine::ipc) fn activate(stream: &mut AcceptedStream) -> io::Result<()> {
    stream.set_nonblocking(true)
}

/// Connects to `endpoint`, mapping a missing or refusing socket to [`EngineError::NotRunning`].
pub(in crate::engine::ipc) fn connect(
    endpoint: &IpcEndpoint,
    io_timeout: Duration,
) -> Result<ClientStream, HelloFailure> {
    let stream = match UnixStream::connect(endpoint.path()) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(HelloFailure::Unanswered(EngineError::NotRunning));
        }
        Err(e) => {
            return Err(HelloFailure::Rejected(EngineError::Ipc(format!(
                "connect: {e}"
            ))));
        }
    };
    let _ = stream.set_read_timeout(Some(io_timeout));
    let _ = stream.set_write_timeout(Some(io_timeout));
    Ok(stream)
}

/// Converts a [`Duration`] into a `poll(2)` millisecond timeout.
///
/// Zero maps to `0`, positive sub-millisecond durations round up to `1` to avoid
/// busy-spinning, and values exceeding `i32::MAX` saturate at `i32::MAX`.
#[must_use]
pub(in crate::engine::ipc) fn duration_to_poll_timeout_ms(timeout: Duration) -> libc::c_int {
    if timeout.is_zero() {
        0
    } else if timeout.as_millis() == 0 {
        1
    } else {
        i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX)
    }
}

/// Non-blocking self-pipe used to wake `IpcServer::wait_for_readiness` from
/// background threads (e.g. `LocalBridgeServer` or shutdown notifications).
pub struct WakeupPipe {
    read_fd: RawFd,
    write_fd: RawFd,
}

impl WakeupPipe {
    /// Creates a new non-blocking, close-on-exec self-pipe.
    pub fn new() -> Result<Self, EngineError> {
        let mut fds = [0 as RawFd; 2];

        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            // SAFETY: Valid two-element `RawFd` array.
            let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
            if rc != 0 {
                return Err(EngineError::Ipc(format!(
                    "pipe2 failed: {}",
                    io::Error::last_os_error()
                )));
            }
        }

        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            // SAFETY: Valid two-element `RawFd` array.
            let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
            if rc != 0 {
                return Err(EngineError::Ipc(format!(
                    "pipe failed: {}",
                    io::Error::last_os_error()
                )));
            }
            for &fd in &fds {
                if let Err(err) = configure_pipe_fd(fd) {
                    // SAFETY: Both fds were returned by `pipe(2)` above and are not closed yet.
                    unsafe {
                        libc::close(fds[0]);
                        libc::close(fds[1]);
                    }
                    return Err(err);
                }
            }
        }

        Ok(Self {
            read_fd: fds[0],
            write_fd: fds[1],
        })
    }

    /// Returns the read-end file descriptor suitable for passing to
    /// `IpcServer::wait_for_readiness`.
    #[must_use]
    pub const fn read_fd(&self) -> WakeupFd {
        self.read_fd
    }

    /// Sends a coalescing, non-blocking 1-byte wakeup signal (`EAGAIN` is ignored).
    pub fn notify(&self) {
        let byte: u8 = 1;
        loop {
            // SAFETY: `self.write_fd` is valid for the lifetime of `self`, and `byte` is 1 readable byte.
            let rc = unsafe { libc::write(self.write_fd, (&byte as *const u8).cast(), 1) };
            if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }
    }

    /// Drains all pending wakeup bytes non-blockingly.
    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: `self.read_fd` is valid for the lifetime of `self`, and `buf` is writable for `buf.len()` bytes.
            let rc = unsafe { libc::read(self.read_fd, buf.as_mut_ptr().cast(), buf.len()) };
            if rc > 0 {
                continue;
            }
            if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }
    }
}

impl Drop for WakeupPipe {
    fn drop(&mut self) {
        // SAFETY: Both fds are uniquely owned by `self` and closed exactly once here.
        unsafe {
            libc::close(self.read_fd);
            libc::close(self.write_fd);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn configure_pipe_fd(fd: RawFd) -> Result<(), EngineError> {
    // SAFETY: Valid open fd returned by `pipe(2)`.
    let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if fd_flags < 0 {
        return Err(EngineError::Ipc(format!(
            "fcntl(F_GETFD) failed: {}",
            io::Error::last_os_error()
        )));
    }
    // SAFETY: Valid open fd and flag bitmask.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) } < 0 {
        return Err(EngineError::Ipc(format!(
            "fcntl(F_SETFD) failed: {}",
            io::Error::last_os_error()
        )));
    }
    // SAFETY: Valid open fd returned by `pipe(2)`.
    let fl_flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if fl_flags < 0 {
        return Err(EngineError::Ipc(format!(
            "fcntl(F_GETFL) failed: {}",
            io::Error::last_os_error()
        )));
    }
    // SAFETY: Valid open fd and flag bitmask.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK) } < 0 {
        return Err(EngineError::Ipc(format!(
            "fcntl(F_SETFL) failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(())
}

/// Reads the OS-verified effective UID (and PID where supported) of the connected
/// Unix domain socket peer.
///
/// - On Linux/Android: `getsockopt(SOL_SOCKET, SO_PEERCRED)`.
/// - On macOS/BSD: `getpeereid(2)` (plus `LOCAL_PEERPID` on macOS).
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
                io::Error::last_os_error()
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
                io::Error::last_os_error()
            )));
        }
        #[cfg(target_os = "macos")]
        let pid = {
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
