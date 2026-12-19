//! Binary-framed persistent IPC over Unix domain sockets (`engine.sock`)
//! with `0o700` directory / `0o600` socket permissions, peer credential
//! verification (ADR 0162), and 12-byte `VXIP` framing (ADR 0166).

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::ipc_wire::{
    FrameIoError, HelloRespPayload, IPC_FRAME_HEADER_BYTES, IpcFrameKind, decode_ack_payload,
    decode_frame_header, decode_hello_req, decode_hello_resp, decode_live_commit_payload,
    decode_revision_mismatch_payload, decode_status_resp, encode_ack_payload, encode_frame_header,
    encode_hello_req, encode_hello_resp, encode_live_commit_payload,
    encode_revision_mismatch_payload, encode_status_resp, read_frame, write_frame,
};
use super::lock::{current_euid, ensure_private_dir};
use super::{EngineError, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, PeerCredentials};

/// Maximum concurrent persistent client connections accepted by [`IpcServer`].
pub const MAX_IPC_CONNECTIONS: usize = 16;
/// Maximum frames drained per connection per [`IpcServer::poll`] call (fairness guard).
const MAX_FRAMES_PER_CONN_POLL: usize = 64;
/// Timeout after which an incomplete (mid-frame) client read buffer is dropped.
const PARTIAL_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
/// Write timeout for non-blocking server responses.
const SERVER_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// Default read/write timeout for IPC clients.
const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(5);
/// Temporary scratch buffer size for non-blocking server reads.
const READ_CHUNK_BYTES: usize = 8192;
/// Default upper bound for `run_daemon` event-driven wait timeout (ADR 0176).
pub const DEFAULT_DAEMON_WAIT_TIMEOUT: Duration = Duration::from_millis(10);
/// Maximum `pollfd` entries on the stack: listener + clients + optional wakeup fd.
const MAX_WAIT_POLL_FDS: usize = 1 + MAX_IPC_CONNECTIONS + 1;

/// Outcome of a single [`IpcServer::wait_for_readiness`] call (ADR 0176).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcWaitOutcome {
    /// Listener, at least one client socket, or `wakeup_fd` became ready.
    Ready { wakeup_ready: bool },
    /// The timeout elapsed with no readable fd events.
    TimedOut,
    /// Interrupted by a POSIX signal (`EINTR`); caller should re-check stop flags.
    Interrupted,
}

/// Converts a [`Duration`] into a `poll(2)` millisecond timeout.
///
/// Zero maps to `0`, positive sub-millisecond durations round up to `1` to avoid
/// busy-spinning, and values exceeding `i32::MAX` saturate at `i32::MAX`.
#[must_use]
fn duration_to_poll_timeout_ms(timeout: Duration) -> libc::c_int {
    if timeout.is_zero() {
        0
    } else if timeout.as_millis() == 0 {
        1
    } else {
        i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX)
    }
}

/// Non-blocking self-pipe used to wake [`IpcServer::wait_for_readiness`] from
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
    /// [`IpcServer::wait_for_readiness`].
    #[must_use]
    pub const fn read_fd(&self) -> RawFd {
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

#[derive(Debug, Serialize, Deserialize)]
struct ErrorFramePayload {
    code: String,
    message: String,
}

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

struct ClientConnection {
    stream: UnixStream,
    read_buf: Vec<u8>,
    expected_frame_len: Option<usize>,
    expected_kind: Option<IpcFrameKind>,
    partial_started_at: Option<Instant>,
}

impl ClientConnection {
    fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            read_buf: Vec::with_capacity(256),
            expected_frame_len: None,
            expected_kind: None,
            partial_started_at: None,
        }
    }
}

#[derive(Default)]
struct ServerState {
    connections: Vec<ClientConnection>,
    accept_count: u64,
    live_commit_count: u64,
    full_commit_count: u64,
}

/// Non-blocking Unix domain socket server speaking 12-byte `VXIP` binary framing
/// over persistent client connections (ADR 0162, ADR 0166).
pub struct IpcServer {
    listener: UnixListener,
    socket_path: PathBuf,
    expected_uid: u32,
    state: Mutex<ServerState>,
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
            state: Mutex::new(ServerState::default()),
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

    /// Total number of peer-verified connections accepted since bind.
    #[must_use]
    pub fn accept_count(&self) -> u64 {
        self.state.lock().map_or(0, |s| s.accept_count)
    }

    /// Current number of active persistent client connections.
    #[must_use]
    pub fn active_connection_count(&self) -> usize {
        self.state.lock().map_or(0, |s| s.connections.len())
    }

    /// Number of `LiveCommitReq` frames dispatched since bind.
    #[must_use]
    pub fn live_commit_count(&self) -> u64 {
        self.state.lock().map_or(0, |s| s.live_commit_count)
    }

    /// Number of `CommitConfigFullReq` frames dispatched since bind.
    #[must_use]
    pub fn full_commit_count(&self) -> u64 {
        self.state.lock().map_or(0, |s| s.full_commit_count)
    }

    /// Closes all currently attached persistent client connections (useful for
    /// testing automatic client reconnection on EOF).
    pub fn disconnect_all_clients(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.connections.clear();
        }
    }

    /// Waits up to `timeout` using `libc::poll` until the listener, any active
    /// client socket, or the optional `wakeup_fd` is readable (or hangs up/errors).
    ///
    /// Releases the internal connection mutex before calling `poll(2)`.
    /// Precondition: must be called from the single thread owning `IpcServer`
    /// polling so snapshotted client fds are not closed concurrently, and any
    /// `Some(fd)` passed as `wakeup_fd` must be a valid open fd with `fd >= 0`.
    /// Passing a negative `wakeup_fd` returns `Err(EngineError::Ipc(...))`.
    pub fn wait_for_readiness(
        &self,
        timeout: Duration,
        wakeup_fd: Option<RawFd>,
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

        {
            let state = self
                .state
                .lock()
                .map_err(|_| EngineError::Ipc("IPC server state lock poisoned".to_string()))?;
            for conn in state.connections.iter().take(MAX_IPC_CONNECTIONS) {
                fds[nfds] = libc::pollfd {
                    fd: conn.stream.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                nfds += 1;
            }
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

    /// Polls for pending connections and ready binary frames, verifying peer UID
    /// on accept and dispatching decoded requests to `handler`.
    pub fn poll(
        &self,
        mut handler: impl FnMut(IpcRequest) -> IpcResponse,
    ) -> Result<usize, EngineError> {
        self.poll_with_peer_reader(read_peer_credentials, &mut handler)
    }

    /// Polls using a custom peer-credential reader hook (for unit testing
    /// mismatched-UID rejection without root privileges).
    pub fn poll_with_peer_reader(
        &self,
        mut read_creds: impl FnMut(&UnixStream) -> Result<PeerCredentials, EngineError>,
        handler: &mut impl FnMut(IpcRequest) -> IpcResponse,
    ) -> Result<usize, EngineError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| EngineError::Ipc("IPC server state lock poisoned".to_string()))?;

        // 1. Accept new connections and verify peer credentials once per connection.
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => match read_creds(&stream) {
                    Ok(creds) if creds.uid == self.expected_uid => {
                        if state.connections.len() >= MAX_IPC_CONNECTIONS {
                            drop(stream);
                            continue;
                        }
                        if stream.set_nonblocking(true).is_err() {
                            drop(stream);
                            continue;
                        }
                        state.accept_count = state.accept_count.wrapping_add(1);
                        state.connections.push(ClientConnection::new(stream));
                    }
                    Ok(_) | Err(_) => {
                        drop(stream);
                    }
                },
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(EngineError::Ipc(format!("accept: {e}"))),
            }
        }

        // 2. Service readable persistent connections without blocking on slow peers.
        let mut handled = 0usize;
        let mut idx = 0usize;
        let now = Instant::now();
        let mut scratch = [0u8; READ_CHUNK_BYTES];

        while idx < state.connections.len() {
            let (keep, conn_handled, live_inc, full_inc) =
                poll_connection(&mut state.connections[idx], &mut scratch, now, handler);
            handled += conn_handled;
            state.live_commit_count = state.live_commit_count.wrapping_add(live_inc);
            state.full_commit_count = state.full_commit_count.wrapping_add(full_inc);
            if keep {
                idx += 1;
            } else {
                state.connections.swap_remove(idx);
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

fn poll_connection(
    conn: &mut ClientConnection,
    scratch: &mut [u8],
    now: Instant,
    handler: &mut impl FnMut(IpcRequest) -> IpcResponse,
) -> (bool, usize, u64, u64) {
    let mut handled = 0usize;
    let mut live_inc = 0u64;
    let mut full_inc = 0u64;
    let mut eof = false;

    // Drain available bytes non-blockingly up to per-connection poll limit.
    for _ in 0..MAX_FRAMES_PER_CONN_POLL {
        match conn.stream.read(scratch) {
            Ok(0) => {
                eof = true;
                break;
            }
            Ok(n) => {
                conn.read_buf.extend_from_slice(&scratch[..n]);
                if conn.partial_started_at.is_none() {
                    conn.partial_started_at = Some(now);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return (false, handled, live_inc, full_inc),
        }

        // Dispatch as many complete frames as are currently buffered.
        let (keep, dh, dl, df) = drain_buffered_frames(conn, now, handler);
        handled += dh;
        live_inc += dl;
        full_inc += df;
        if !keep {
            return (false, handled, live_inc, full_inc);
        }
        if handled >= MAX_FRAMES_PER_CONN_POLL {
            break;
        }
    }

    // Also process any complete frames already in `read_buf` (e.g. pipelined before EOF).
    let (keep, dh, dl, df) = drain_buffered_frames(conn, now, handler);
    handled += dh;
    live_inc += dl;
    full_inc += df;
    if !keep {
        return (false, handled, live_inc, full_inc);
    }

    if eof {
        return (false, handled, live_inc, full_inc);
    }

    if let Some(started) = conn.partial_started_at
        && !conn.read_buf.is_empty()
        && now.duration_since(started) >= PARTIAL_FRAME_TIMEOUT
    {
        return (false, handled, live_inc, full_inc);
    }

    (true, handled, live_inc, full_inc)
}

fn drain_buffered_frames(
    conn: &mut ClientConnection,
    now: Instant,
    handler: &mut impl FnMut(IpcRequest) -> IpcResponse,
) -> (bool, usize, u64, u64) {
    let mut handled = 0usize;
    let mut live_inc = 0u64;
    let mut full_inc = 0u64;

    while handled < MAX_FRAMES_PER_CONN_POLL {
        if conn.expected_frame_len.is_none() {
            if conn.read_buf.len() < IPC_FRAME_HEADER_BYTES {
                break;
            }
            let header: [u8; IPC_FRAME_HEADER_BYTES] = conn.read_buf[..IPC_FRAME_HEADER_BYTES]
                .try_into()
                .expect("checked 12 bytes");
            match decode_frame_header(&header) {
                Ok((kind, payload_len)) => {
                    conn.expected_kind = Some(kind);
                    conn.expected_frame_len = Some(IPC_FRAME_HEADER_BYTES + payload_len as usize);
                }
                Err(err) => {
                    let resp = IpcResponse::Error {
                        code: "invalid_frame".to_string(),
                        message: err.to_string(),
                    };
                    if let Ok((rk, rp)) = encode_response_to_frame(&resp) {
                        let _ = write_frame_nonblocking(&mut conn.stream, rk, &rp);
                    }
                    return (false, handled, live_inc, full_inc);
                }
            }
        }

        let Some(total_len) = conn.expected_frame_len else {
            break;
        };
        if conn.read_buf.len() < total_len {
            break;
        }
        let kind = conn.expected_kind.take().expect("expected_kind set");
        conn.expected_frame_len = None;

        let response = {
            let payload = &conn.read_buf[IPC_FRAME_HEADER_BYTES..total_len];
            match decode_frame_to_request(kind, payload) {
                Ok(req) => {
                    match kind {
                        IpcFrameKind::LiveCommitReq => live_inc += 1,
                        IpcFrameKind::CommitConfigFullReq => full_inc += 1,
                        _ => {}
                    }
                    handler(req)
                }
                Err(err) => IpcResponse::Error {
                    code: "invalid_request".to_string(),
                    message: err.to_string(),
                },
            }
        };

        conn.read_buf.drain(..total_len);
        conn.partial_started_at = (!conn.read_buf.is_empty()).then_some(now);
        handled += 1;

        match encode_response_to_frame(&response) {
            Ok((resp_kind, resp_payload)) => {
                if write_frame_nonblocking(&mut conn.stream, resp_kind, &resp_payload).is_err() {
                    return (false, handled, live_inc, full_inc);
                }
            }
            Err(_) => return (false, handled, live_inc, full_inc),
        }
    }

    (true, handled, live_inc, full_inc)
}

fn write_all_with_timeout(
    stream: &mut UnixStream,
    bytes: &[u8],
    timeout: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut offset = 0;
    while offset < bytes.len() {
        match stream.write(&bytes[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write IPC frame",
                ));
            }
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "IPC response write timed out",
                    ));
                }
                std::thread::sleep(Duration::from_micros(100));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn write_frame_nonblocking(
    stream: &mut UnixStream,
    kind: IpcFrameKind,
    payload: &[u8],
) -> Result<(), EngineError> {
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| EngineError::Ipc("IPC payload too large".to_string()))?;
    let header = encode_frame_header(kind, payload_len)?;
    if payload.len() <= 244 {
        let mut stack_buf = [0u8; 256];
        stack_buf[..IPC_FRAME_HEADER_BYTES].copy_from_slice(&header);
        stack_buf[IPC_FRAME_HEADER_BYTES..IPC_FRAME_HEADER_BYTES + payload.len()]
            .copy_from_slice(payload);
        write_all_with_timeout(
            stream,
            &stack_buf[..IPC_FRAME_HEADER_BYTES + payload.len()],
            SERVER_WRITE_TIMEOUT,
        )
        .map_err(|e| EngineError::Ipc(format!("write response: {e}")))
    } else {
        write_all_with_timeout(stream, &header, SERVER_WRITE_TIMEOUT)
            .and_then(|()| write_all_with_timeout(stream, payload, SERVER_WRITE_TIMEOUT))
            .map_err(|e| EngineError::Ipc(format!("write response: {e}")))
    }
}

/// Encodes an [`IpcRequest`] into a `(IpcFrameKind, payload)` pair.
///
/// Hot requests (`Hello`, `Status`, `LiveCommit`, `GetConfig`) use zero `serde_json`.
pub fn encode_request_to_frame(req: &IpcRequest) -> Result<(IpcFrameKind, Vec<u8>), EngineError> {
    match req {
        IpcRequest::Hello { protocol_version } => Ok((
            IpcFrameKind::HelloReq,
            encode_hello_req(*protocol_version).to_vec(),
        )),
        IpcRequest::Status => Ok((IpcFrameKind::StatusReq, Vec::new())),
        IpcRequest::LiveCommit(payload) => Ok((
            IpcFrameKind::LiveCommitReq,
            encode_live_commit_payload(payload)?,
        )),
        IpcRequest::GetConfig => Ok((IpcFrameKind::GetConfigReq, Vec::new())),
        IpcRequest::CommitConfig { config } => {
            let body = serde_json::to_vec(config.as_ref())
                .map_err(|e| EngineError::Ipc(format!("encode CommitConfigFullReq: {e}")))?;
            Ok((IpcFrameKind::CommitConfigFullReq, body))
        }
        other => {
            let body = serde_json::to_vec(other)
                .map_err(|e| EngineError::Ipc(format!("encode LegacyJsonReq: {e}")))?;
            Ok((IpcFrameKind::LegacyJsonReq, body))
        }
    }
}

/// Decodes a `(IpcFrameKind, payload)` pair into an [`IpcRequest`].
///
/// Hot requests (`HelloReq`, `StatusReq`, `LiveCommitReq`, `GetConfigReq`) use zero `serde_json`.
pub fn decode_frame_to_request(
    kind: IpcFrameKind,
    payload: &[u8],
) -> Result<IpcRequest, EngineError> {
    match kind {
        IpcFrameKind::HelloReq => Ok(IpcRequest::Hello {
            protocol_version: decode_hello_req(payload)?,
        }),
        IpcFrameKind::StatusReq => {
            if !payload.is_empty() {
                return Err(EngineError::Ipc(
                    "StatusReq must have empty payload".to_string(),
                ));
            }
            Ok(IpcRequest::Status)
        }
        IpcFrameKind::LiveCommitReq => {
            Ok(IpcRequest::LiveCommit(decode_live_commit_payload(payload)?))
        }
        IpcFrameKind::GetConfigReq => {
            if !payload.is_empty() {
                return Err(EngineError::Ipc(
                    "GetConfigReq must have empty payload".to_string(),
                ));
            }
            Ok(IpcRequest::GetConfig)
        }
        IpcFrameKind::CommitConfigFullReq => {
            let cfg = serde_json::from_slice(payload)
                .map_err(|e| EngineError::Ipc(format!("decode CommitConfigFullReq: {e}")))?;
            Ok(IpcRequest::CommitConfig {
                config: Box::new(cfg),
            })
        }
        IpcFrameKind::LegacyJsonReq => serde_json::from_slice(payload)
            .map_err(|e| EngineError::Ipc(format!("decode LegacyJsonReq: {e}"))),
        other => Err(EngineError::Ipc(format!(
            "unexpected request frame kind: {other:?}"
        ))),
    }
}

/// Encodes an [`IpcResponse`] into a `(IpcFrameKind, payload)` pair.
///
/// Hot responses (`Hello`, `Status`, `Ack`, `RevisionMismatch`) use zero `serde_json`.
pub fn encode_response_to_frame(
    resp: &IpcResponse,
) -> Result<(IpcFrameKind, Vec<u8>), EngineError> {
    match resp {
        IpcResponse::Hello {
            protocol_version,
            engine_version,
            shm_protocol_version,
            telemetry_shm_name,
            config_revision,
        } => {
            let body = encode_hello_resp(&HelloRespPayload {
                protocol_version: *protocol_version,
                engine_version: engine_version.clone(),
                shm_protocol_version: *shm_protocol_version,
                telemetry_shm_name: telemetry_shm_name.clone(),
                config_revision: *config_revision,
            })?;
            Ok((IpcFrameKind::HelloResp, body))
        }
        IpcResponse::Status(status) => Ok((IpcFrameKind::StatusResp, encode_status_resp(status)?)),
        IpcResponse::Ack(ack) => Ok((IpcFrameKind::AckResp, encode_ack_payload(*ack).to_vec())),
        IpcResponse::RevisionMismatch(mm) => Ok((
            IpcFrameKind::RevisionMismatchResp,
            encode_revision_mismatch_payload(*mm).to_vec(),
        )),
        IpcResponse::Config(cfg) => {
            let body = serde_json::to_vec(cfg)
                .map_err(|e| EngineError::Ipc(format!("encode ConfigResp: {e}")))?;
            Ok((IpcFrameKind::ConfigResp, body))
        }
        IpcResponse::Error { code, message } => {
            let body = serde_json::to_vec(&ErrorFramePayload {
                code: code.clone(),
                message: message.clone(),
            })
            .map_err(|e| EngineError::Ipc(format!("encode ErrorResp: {e}")))?;
            Ok((IpcFrameKind::ErrorResp, body))
        }
        other => {
            let body = serde_json::to_vec(other)
                .map_err(|e| EngineError::Ipc(format!("encode LegacyJsonResp: {e}")))?;
            Ok((IpcFrameKind::LegacyJsonResp, body))
        }
    }
}

/// Decodes a `(IpcFrameKind, payload)` pair into an [`IpcResponse`].
///
/// Hot responses (`HelloResp`, `StatusResp`, `AckResp`, `RevisionMismatchResp`) use zero `serde_json`.
pub fn decode_frame_to_response(
    kind: IpcFrameKind,
    payload: &[u8],
) -> Result<IpcResponse, EngineError> {
    match kind {
        IpcFrameKind::HelloResp => {
            let p = decode_hello_resp(payload)?;
            Ok(IpcResponse::Hello {
                protocol_version: p.protocol_version,
                engine_version: p.engine_version,
                shm_protocol_version: p.shm_protocol_version,
                telemetry_shm_name: p.telemetry_shm_name,
                config_revision: p.config_revision,
            })
        }
        IpcFrameKind::StatusResp => Ok(IpcResponse::Status(decode_status_resp(payload)?)),
        IpcFrameKind::AckResp => Ok(IpcResponse::Ack(decode_ack_payload(payload)?)),
        IpcFrameKind::RevisionMismatchResp => Ok(IpcResponse::RevisionMismatch(
            decode_revision_mismatch_payload(payload)?,
        )),
        IpcFrameKind::ConfigResp => Ok(IpcResponse::Config(
            serde_json::from_slice(payload)
                .map_err(|e| EngineError::Ipc(format!("decode ConfigResp: {e}")))?,
        )),
        IpcFrameKind::ErrorResp => {
            let err: ErrorFramePayload = serde_json::from_slice(payload)
                .map_err(|e| EngineError::Ipc(format!("decode ErrorResp: {e}")))?;
            Ok(IpcResponse::Error {
                code: err.code,
                message: err.message,
            })
        }
        IpcFrameKind::LegacyJsonResp => serde_json::from_slice(payload)
            .map_err(|e| EngineError::Ipc(format!("decode LegacyJsonResp: {e}"))),
        other => Err(EngineError::Ipc(format!(
            "unexpected response frame kind: {other:?}"
        ))),
    }
}

/// Returns `true` when a frame I/O failure represents a disconnected or timed-out
/// transport that warrants a single reconnect-and-resend attempt (ADR 0166 I5).
fn is_reconnectable_io_error(err: &FrameIoError) -> bool {
    match err {
        FrameIoError::CleanEof => true,
        FrameIoError::Io(e) => matches!(
            e.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::NotConnected
                | io::ErrorKind::TimedOut
                | io::ErrorKind::WouldBlock
        ),
        FrameIoError::InvalidFrame(_) => false,
    }
}

fn connect_unix_stream(socket_path: &Path) -> Result<UnixStream, EngineError> {
    let stream = match UnixStream::connect(socket_path) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(EngineError::NotRunning);
        }
        Err(e) => return Err(EngineError::Ipc(format!("connect: {e}"))),
    };
    let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));
    Ok(stream)
}

fn exchange_frame_on_stream(
    stream: &mut UnixStream,
    kind: IpcFrameKind,
    payload: &[u8],
) -> Result<(IpcFrameKind, Vec<u8>), FrameIoError> {
    write_frame(stream, kind, payload)?;
    read_frame(stream)
}

/// Persistent client holding a reusable Unix domain socket connection with
/// automatic single reconnect + `Hello` renegotiation on disconnect (ADR 0166).
pub struct PersistentIpcClient {
    socket_path: PathBuf,
    stream: Option<UnixStream>,
    negotiated_revision: Option<u64>,
    negotiated_telemetry_shm_name: Option<String>,
    hello_on_connect: bool,
    allow_legacy_mock: bool,
    reconnect_count: u64,
    read_timeout: Duration,
    write_timeout: Duration,
}

impl PersistentIpcClient {
    /// Creates a new disconnected persistent client targeting `socket_path`.
    #[must_use]
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            stream: None,
            negotiated_revision: None,
            negotiated_telemetry_shm_name: None,
            hello_on_connect: true,
            allow_legacy_mock: false,
            reconnect_count: 0,
            read_timeout: CLIENT_IO_TIMEOUT,
            write_timeout: CLIENT_IO_TIMEOUT,
        }
    }

    /// Configures whether a legacy test mock answering `Ok`/`invalid_request` to
    /// `Hello` is accepted during connect handshake.
    #[must_use]
    pub const fn with_legacy_mock_fallback(mut self, allow: bool) -> Self {
        self.allow_legacy_mock = allow;
        self
    }

    /// Configures custom read/write timeouts for the socket stream.
    #[must_use]
    pub const fn with_timeouts(mut self, read: Duration, write: Duration) -> Self {
        self.read_timeout = read;
        self.write_timeout = write;
        self
    }

    /// Returns the socket path targeted by this client.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Returns `true` if a live socket handle is currently cached.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    /// Returns the most recently observed daemon `config_revision`.
    #[must_use]
    pub const fn negotiated_revision(&self) -> Option<u64> {
        self.negotiated_revision
    }

    /// Returns the telemetry SHM name returned by the most recent `Hello`.
    #[must_use]
    pub fn negotiated_telemetry_shm_name(&self) -> Option<&str> {
        self.negotiated_telemetry_shm_name.as_deref()
    }

    /// Returns the number of automatic reconnect attempts performed after a drop.
    #[must_use]
    pub const fn reconnect_count(&self) -> u64 {
        self.reconnect_count
    }

    /// Drops the cached connection without sending any request.
    pub fn close(&mut self) {
        self.stream = None;
    }

    /// Opens a fresh connection and performs the `Hello` handshake once.
    pub fn connect_and_hello(&mut self) -> Result<IpcResponse, EngineError> {
        self.stream = None;
        let mut stream = connect_unix_stream(&self.socket_path)?;
        let _ = stream.set_read_timeout(Some(self.read_timeout));
        let _ = stream.set_write_timeout(Some(self.write_timeout));

        let hello_bytes = encode_hello_req(IPC_PROTOCOL_VERSION);
        let (rk, rp) = exchange_frame_on_stream(&mut stream, IpcFrameKind::HelloReq, &hello_bytes)
            .map_err(EngineError::from)?;
        let resp = decode_frame_to_response(rk, &rp)?;
        match &resp {
            IpcResponse::Hello {
                protocol_version,
                telemetry_shm_name,
                config_revision,
                ..
            } => {
                if *protocol_version != IPC_PROTOCOL_VERSION {
                    return Err(EngineError::ProtocolMismatch {
                        expected: IPC_PROTOCOL_VERSION,
                        actual: *protocol_version,
                        message: format!(
                            "IPC protocol mismatch: client={IPC_PROTOCOL_VERSION}, daemon={protocol_version}"
                        ),
                    });
                }
                self.negotiated_revision = Some(*config_revision);
                self.negotiated_telemetry_shm_name = telemetry_shm_name.clone();
                self.stream = Some(stream);
                Ok(resp)
            }
            IpcResponse::Error { code, message } if code == "protocol_mismatch" => {
                Err(EngineError::ProtocolMismatch {
                    expected: IPC_PROTOCOL_VERSION,
                    actual: 0,
                    message: message.clone(),
                })
            }
            IpcResponse::Ok if self.allow_legacy_mock => {
                self.hello_on_connect = false;
                self.stream = Some(stream);
                Ok(resp)
            }
            IpcResponse::Error { code, .. }
                if self.allow_legacy_mock && code == "invalid_request" =>
            {
                self.hello_on_connect = false;
                self.stream = Some(stream);
                Ok(resp)
            }
            other => {
                self.stream = Some(stream);
                Err(EngineError::Ipc(format!(
                    "unexpected IPC response to Hello handshake: {other:?}"
                )))
            }
        }
    }

    fn ensure_connected(&mut self, skip_hello: bool) -> Result<(), EngineError> {
        if self.stream.is_some() {
            return Ok(());
        }
        if self.hello_on_connect && !skip_hello {
            let _ = self.connect_and_hello()?;
            Ok(())
        } else {
            let stream = connect_unix_stream(&self.socket_path)?;
            let _ = stream.set_read_timeout(Some(self.read_timeout));
            let _ = stream.set_write_timeout(Some(self.write_timeout));
            self.stream = Some(stream);
            Ok(())
        }
    }

    fn record_response_revision(&mut self, resp: &IpcResponse) {
        match resp {
            IpcResponse::Hello {
                config_revision,
                telemetry_shm_name,
                ..
            } => {
                self.negotiated_revision = Some(*config_revision);
                self.negotiated_telemetry_shm_name = telemetry_shm_name.clone();
            }
            IpcResponse::Ack(ack) => {
                self.negotiated_revision = Some(ack.config_revision);
            }
            IpcResponse::RevisionMismatch(mm) => {
                self.negotiated_revision = Some(mm.current_revision);
            }
            IpcResponse::Status(st) => {
                self.negotiated_revision = Some(st.config_revision);
            }
            _ => {}
        }
    }

    /// Sends `request` over the cached persistent connection, reconnecting and
    /// re-running `Hello` at most once if the stream fails with EOF, `BrokenPipe`,
    /// `ConnectionReset`, or timeout (ADR 0166 I5).
    pub fn send(&mut self, request: &IpcRequest) -> Result<IpcResponse, EngineError> {
        let (req_kind, req_payload) = encode_request_to_frame(request)?;
        let is_hello = matches!(request, IpcRequest::Hello { .. });

        for attempt in 0..2 {
            let had_stream = self.stream.is_some();
            self.ensure_connected(is_hello)?;
            let stream = self.stream.as_mut().expect("connected above");
            match exchange_frame_on_stream(stream, req_kind, &req_payload) {
                Ok((rk, rp)) => {
                    let resp = decode_frame_to_response(rk, &rp)?;
                    self.record_response_revision(&resp);
                    return Ok(resp);
                }
                Err(io_err) if had_stream && attempt == 0 && is_reconnectable_io_error(&io_err) => {
                    self.stream = None;
                    self.reconnect_count = self.reconnect_count.wrapping_add(1);
                    continue;
                }
                Err(io_err) => {
                    self.stream = None;
                    return Err(EngineError::from(io_err));
                }
            }
        }
        Err(EngineError::Ipc(
            "IPC request failed after single reconnect attempt".to_string(),
        ))
    }
}

/// Client helper for sending one [`IpcRequest`] and receiving one [`IpcResponse`].
pub struct IpcClient;

impl IpcClient {
    /// Connects to `socket_path` and sends one binary-framed request.
    pub fn send(socket_path: &Path, request: &IpcRequest) -> Result<IpcResponse, EngineError> {
        send_ipc_request(socket_path, request)
    }
}

/// Sends one binary-framed [`IpcRequest`] over `socket_path` and returns the
/// [`IpcResponse`].
///
/// Returns [`EngineError::NotRunning`] when the socket does not exist or refuses
/// connection.
pub fn send_ipc_request(
    socket_path: &Path,
    request: &IpcRequest,
) -> Result<IpcResponse, EngineError> {
    let (req_kind, req_payload) = encode_request_to_frame(request)?;
    let mut stream = connect_unix_stream(socket_path)?;
    let (rk, rp) =
        exchange_frame_on_stream(&mut stream, req_kind, &req_payload).map_err(EngineError::from)?;
    decode_frame_to_response(rk, &rp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0176_i5_timeout_conversion_boundaries() {
        assert_eq!(duration_to_poll_timeout_ms(Duration::ZERO), 0);
        assert_eq!(duration_to_poll_timeout_ms(Duration::from_micros(200)), 1);
        assert_eq!(duration_to_poll_timeout_ms(Duration::from_nanos(1)), 1);
        assert_eq!(duration_to_poll_timeout_ms(Duration::from_millis(10)), 10);
        assert_eq!(
            duration_to_poll_timeout_ms(Duration::from_secs(10_000_000)),
            i32::MAX
        );
    }
}
