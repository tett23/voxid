//! Windows named-pipe transport for the engine IPC (root ADR 0226 section 4,
//! ADR 0162 lines 73-74).
//!
//! - Name: `\\.\pipe\voxid-engine-<SID>-<h>`, where `<h>` is the first 16 hex
//!   characters of the SHA-256 of the absolute runtime directory.
//! - The server creates the first instance with `FILE_FLAG_FIRST_PIPE_INSTANCE`,
//!   rejects remote clients, and applies the DACL `D:P(A;;GA;;;<SID>)`.
//! - Every accepted connection is checked with `GetNamedPipeClientProcessId` and
//!   the client's token user SID before any request is handled.
//! - One thread waits for connections and one thread per connection reads bytes
//!   into that connection's channel; both send a notice on the server channel
//!   that `wait_for_readiness` waits on with `recv_timeout`. Requests are decoded,
//!   handled, and answered on the thread that calls `IpcServer::poll`.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::engine::ipc::{HelloFailure, IpcWaitOutcome};
use crate::engine::{EngineError, PeerCredentials, PeerUserId};
use crate::win32::{
    CancelIoEx, ConnectNamedPipe, CreateEventW, CreateFileW, CreateNamedPipeW, DisconnectNamedPipe,
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED,
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, GENERIC_READ, GENERIC_WRITE, GetLastError,
    GetNamedPipeClientProcessId, GetOverlappedResult, HANDLE, HandleGuard, INFINITE,
    INVALID_HANDLE_VALUE, OPEN_EXISTING, Overlapped, OwnedSecurityAttributes, PIPE_ACCESS_DUPLEX,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SetEvent, WAIT_OBJECT_0,
    WAIT_TIMEOUT, WaitForMultipleObjects, WaitForSingleObject, WaitNamedPipeW, WriteFile, to_wide,
};

const PIPE_BUFFER_BYTES: u32 = 64 * 1024;
const READ_CHUNK_BYTES: usize = 8192;
/// Upper bound for one blocking server write (mirrors the Unix `SERVER_WRITE_TIMEOUT`).
const SERVER_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Address of the engine IPC endpoint: a named pipe on Windows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IpcEndpoint(String);

impl IpcEndpoint {
    /// Wraps a full pipe name such as `\\.\pipe\voxid-engine-...`.
    #[must_use]
    pub fn from_pipe_name(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// Returns the full pipe name.
    #[must_use]
    pub fn pipe_name(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for IpcEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&IpcEndpoint> for IpcEndpoint {
    fn from(endpoint: &IpcEndpoint) -> Self {
        endpoint.clone()
    }
}

/// Returns the identity the server requires of every peer (the current user SID).
#[must_use]
pub fn current_user_id() -> PeerUserId {
    static SID: OnceLock<String> = OnceLock::new();
    SID.get_or_init(|| crate::win32::current_process_user_sid().unwrap_or_default())
        .clone()
}

/// Returns `\\.\pipe\voxid-engine-<SID>-<h>` for `runtime_dir` (root ADR 0226 section 4).
#[must_use]
pub fn engine_endpoint(runtime_dir: &Path) -> IpcEndpoint {
    IpcEndpoint(engine_pipe_name(&current_user_id(), runtime_dir))
}

/// Returns `\\.\pipe\voxid-player-<SID>-<h>` for `runtime_dir` (root ADR 0262).
#[must_use]
pub fn player_endpoint(runtime_dir: &Path) -> IpcEndpoint {
    IpcEndpoint(pipe_name("player", &current_user_id(), runtime_dir))
}

/// Builds the pipe name for `sid` and `runtime_dir` (pure; exposed for tests).
#[must_use]
pub fn engine_pipe_name(sid: &str, runtime_dir: &Path) -> String {
    pipe_name("engine", sid, runtime_dir)
}

fn pipe_name(role: &str, sid: &str, runtime_dir: &Path) -> String {
    let absolute = std::path::absolute(runtime_dir).unwrap_or_else(|_| runtime_dir.to_path_buf());
    let digest = crate::engine::sha256(absolute.as_os_str().to_string_lossy().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!(r"\\.\pipe\voxid-{role}-{sid}-{hex}")
}

/// Owned overlapped-capable pipe handle.
struct PipeHandle(HandleGuard);

impl PipeHandle {
    fn raw(&self) -> HANDLE {
        self.0.0
    }

    fn read(&self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<usize> {
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let res = overlapped_io(self.raw(), timeout, |ov, n| {
            // SAFETY: `buf` stays borrowed until the operation completes or is cancelled
            // and awaited inside `overlapped_io`.
            unsafe { ReadFile(self.raw(), buf.as_mut_ptr().cast(), len, n, ov) }
        });
        match res {
            Ok(n) => Ok(n),
            Err(e) if is_closed_error(&e) => Ok(0),
            Err(e) => Err(e),
        }
    }

    fn write(&self, buf: &[u8], timeout: Option<Duration>) -> io::Result<usize> {
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        overlapped_io(self.raw(), timeout, |ov, n| {
            // SAFETY: `buf` stays borrowed until the operation completes or is cancelled
            // and awaited inside `overlapped_io`.
            unsafe { WriteFile(self.raw(), buf.as_ptr().cast(), len, n, ov) }
        })
    }
}

fn is_closed_error(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error().map(|c| c as u32),
        Some(
            ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED | ERROR_OPERATION_ABORTED
        )
    )
}

struct Event(HandleGuard);

impl Event {
    fn new() -> io::Result<Self> {
        // SAFETY: Null attributes and name create an unnamed manual-reset event.
        let h = unsafe { CreateEventW(core::ptr::null(), 1, 0, core::ptr::null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(HandleGuard(h)))
    }

    fn raw(&self) -> HANDLE {
        self.0.0
    }
}

fn timeout_ms(timeout: Option<Duration>) -> u32 {
    timeout.map_or(INFINITE, |t| {
        u32::try_from(t.as_millis().max(1)).map_or(INFINITE - 1, |ms| ms.min(INFINITE - 1))
    })
}

/// Issues one overlapped operation and waits for it, cancelling on timeout.
fn overlapped_io(
    handle: HANDLE,
    timeout: Option<Duration>,
    start: impl FnOnce(*mut Overlapped, *mut u32) -> i32,
) -> io::Result<usize> {
    let event = Event::new()?;
    let mut ov = Overlapped::with_event(event.raw());
    let mut n: u32 = 0;
    let ok = start(&mut ov, &mut n);
    if ok == 0 {
        // SAFETY: No arguments.
        let err = unsafe { GetLastError() };
        if err != ERROR_IO_PENDING {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        // SAFETY: `event` is a valid event handle.
        let waited = unsafe { WaitForSingleObject(event.raw(), timeout_ms(timeout)) };
        if waited == WAIT_TIMEOUT {
            // SAFETY: `ov` identifies the pending operation on `handle`; waiting for
            // its completion keeps `ov` and the caller's buffer alive until done.
            let done = unsafe {
                let _ = CancelIoEx(handle, &mut ov);
                GetOverlappedResult(handle, &mut ov, &mut n, 1)
            };
            if done != 0 && n > 0 {
                return Ok(n as usize);
            }
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "named pipe operation timed out",
            ));
        }
    }
    // SAFETY: The operation completed (synchronously or after the wait above).
    if unsafe { GetOverlappedResult(handle, &mut ov, &mut n, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n as usize)
}

/// Notice sent on the server channel that `wait_for_readiness` waits on.
pub(in crate::engine::ipc) enum Notice {
    /// A connection arrived, bytes arrived, or a connection closed.
    Io,
    /// A [`WakeupPipe`] with this identifier was notified.
    Wakeup(u64),
}

/// Server side of an accepted connection. Reads drain the bytes the
/// connection's reader thread sent on its channel; writes block on the pipe
/// with a timeout.
pub struct AcceptedStream {
    pipe: Arc<PipeHandle>,
    notify: Sender<Notice>,
    inbox: Option<Receiver<Vec<u8>>>,
    leftover: Vec<u8>,
    leftover_pos: usize,
    closing: Arc<AtomicBool>,
}

// SAFETY: The pipe handle is an owned kernel handle usable from any thread.
unsafe impl Send for PipeHandle {}
// SAFETY: Overlapped reads and writes from different threads use separate
// `OVERLAPPED` structures and events, which Win32 permits on one handle.
unsafe impl Sync for PipeHandle {}

impl AcceptedStream {
    fn new(pipe: PipeHandle, notify: Sender<Notice>) -> Self {
        Self {
            pipe: Arc::new(pipe),
            notify,
            inbox: None,
            leftover: Vec::new(),
            leftover_pos: 0,
            closing: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Returns the process id of the client connected to this pipe instance.
    fn client_process_id(&self) -> io::Result<u32> {
        let mut pid: u32 = 0;
        // SAFETY: Valid pipe handle and out-pointer.
        if unsafe { GetNamedPipeClientProcessId(self.pipe.raw(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(pid)
    }

    fn start_reader(&mut self) -> io::Result<()> {
        if self.inbox.is_some() {
            return Ok(());
        }
        let (tx, rx) = channel::<Vec<u8>>();
        let pipe = Arc::clone(&self.pipe);
        let notify = self.notify.clone();
        let closing = Arc::clone(&self.closing);
        std::thread::Builder::new()
            .name("voxid-ipc-pipe-read".to_string())
            .spawn(move || {
                let mut buf = vec![0u8; READ_CHUNK_BYTES];
                while !closing.load(Ordering::Acquire) {
                    match pipe.read(&mut buf, None) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                            let _ = notify.send(Notice::Io);
                        }
                    }
                }
                drop(tx);
                let _ = notify.send(Notice::Io);
            })?;
        self.inbox = Some(rx);
        Ok(())
    }
}

impl Read for AcceptedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.leftover_pos >= self.leftover.len() {
            let Some(inbox) = &self.inbox else {
                return Err(io::ErrorKind::WouldBlock.into());
            };
            match inbox.try_recv() {
                Ok(bytes) => {
                    self.leftover = bytes;
                    self.leftover_pos = 0;
                }
                Err(TryRecvError::Empty) => return Err(io::ErrorKind::WouldBlock.into()),
                Err(TryRecvError::Disconnected) => return Ok(0),
            }
        }
        let available = &self.leftover[self.leftover_pos..];
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.leftover_pos += n;
        Ok(n)
    }
}

impl Write for AcceptedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pipe.write(buf, Some(SERVER_WRITE_TIMEOUT))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for AcceptedStream {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        // SAFETY: Valid pipe handle; cancelling all of its I/O and disconnecting the
        // server end unblocks the reader thread, which then drops its handle clone.
        unsafe {
            let _ = CancelIoEx(self.pipe.raw(), core::ptr::null_mut());
            let _ = DisconnectNamedPipe(self.pipe.raw());
        }
    }
}

/// Client side of a connection: an overlapped pipe handle with timeouts.
pub struct ClientStream {
    pipe: PipeHandle,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
}

impl ClientStream {
    /// Sets the read timeout (`None` blocks indefinitely).
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout = timeout;
        Ok(())
    }

    /// Sets the write timeout (`None` blocks indefinitely).
    pub fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.write_timeout = timeout;
        Ok(())
    }
}

impl Read for ClientStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.pipe.read(buf, self.read_timeout)
    }
}

impl Write for ClientStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pipe.write(buf, self.write_timeout)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Per-connection key snapshotted for [`Listener::wait`] (unused on Windows).
pub(in crate::engine::ipc) type ConnWaitKey = ();
/// Identifier of a [`WakeupPipe`] passed to `IpcServer::wait_for_readiness`.
pub type WakeupFd = u64;

/// Listening named pipe: a thread keeps one instance waiting in `ConnectNamedPipe`.
pub(in crate::engine::ipc) struct Listener {
    endpoint: IpcEndpoint,
    accepted: Mutex<Receiver<AcceptedStream>>,
    notices: Mutex<Receiver<Notice>>,
    notify: Sender<Notice>,
    stop_event: Arc<Event>,
    accept_thread: Option<std::thread::JoinHandle<()>>,
}

// SAFETY: `Event` wraps an owned kernel handle usable from any thread.
unsafe impl Send for Event {}
// SAFETY: `SetEvent` / `WaitForSingleObject` on one handle are thread-safe.
unsafe impl Sync for Event {}

fn create_instance(
    name: &[u16],
    sa: &OwnedSecurityAttributes,
    first: bool,
) -> io::Result<PipeHandle> {
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: `name` is NUL-terminated UTF-16 and `sa` outlives the call.
    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER_BYTES,
            PIPE_BUFFER_BYTES,
            0,
            sa.as_ptr(),
        )
    };
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(PipeHandle(HandleGuard(h)))
}

enum ConnectOutcome {
    Connected,
    Stopped,
    Retry,
}

fn wait_for_client(instance: &PipeHandle, stop: &Event) -> ConnectOutcome {
    let Ok(event) = Event::new() else {
        return ConnectOutcome::Retry;
    };
    let mut ov = Overlapped::with_event(event.raw());
    // SAFETY: Valid handle and `ov` that outlives the operation (awaited below).
    let ok = unsafe { ConnectNamedPipe(instance.raw(), &mut ov) };
    if ok != 0 {
        return ConnectOutcome::Connected;
    }
    // SAFETY: No arguments.
    match unsafe { GetLastError() } {
        ERROR_PIPE_CONNECTED => ConnectOutcome::Connected,
        ERROR_IO_PENDING => {
            let handles = [event.raw(), stop.raw()];
            // SAFETY: Both handles are valid events.
            let which = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            let mut n = 0u32;
            if which == WAIT_OBJECT_0 {
                // SAFETY: The connect completed; fetch its result.
                if unsafe { GetOverlappedResult(instance.raw(), &mut ov, &mut n, 0) } != 0 {
                    ConnectOutcome::Connected
                } else {
                    ConnectOutcome::Retry
                }
            } else {
                // SAFETY: Cancel and await the pending connect so `ov` is no longer used.
                unsafe {
                    let _ = CancelIoEx(instance.raw(), &mut ov);
                    let _ = GetOverlappedResult(instance.raw(), &mut ov, &mut n, 1);
                }
                ConnectOutcome::Stopped
            }
        }
        _ => ConnectOutcome::Retry,
    }
}

impl Listener {
    /// Creates the first pipe instance and starts the accept thread.
    pub(in crate::engine::ipc) fn bind(endpoint: &IpcEndpoint) -> Result<Self, EngineError> {
        let sa = OwnedSecurityAttributes::current_user_only()
            .map_err(|e| EngineError::Ipc(format!("pipe security descriptor: {e}")))?;
        let name = to_wide(endpoint.pipe_name());
        let first = create_instance(&name, &sa, true).map_err(|e| {
            if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                EngineError::AlreadyRunning
            } else {
                EngineError::Ipc(format!("CreateNamedPipeW {endpoint}: {e}"))
            }
        })?;
        let stop_event =
            Arc::new(Event::new().map_err(|e| EngineError::Ipc(format!("CreateEventW: {e}")))?);
        let (accepted_tx, accepted_rx) = channel::<AcceptedStream>();
        let (notify_tx, notify_rx) = channel::<Notice>();
        let thread_notify = notify_tx.clone();
        let thread_stop = Arc::clone(&stop_event);
        let accept_thread = std::thread::Builder::new()
            .name("voxid-ipc-pipe-accept".to_string())
            .spawn(move || {
                let mut instance = Some(first);
                loop {
                    let current = match instance.take() {
                        Some(p) => p,
                        None => match create_instance(&name, &sa, false) {
                            Ok(p) => p,
                            Err(_) => {
                                // SAFETY: Valid event handle.
                                let w = unsafe { WaitForSingleObject(thread_stop.raw(), 50) };
                                if w == WAIT_OBJECT_0 {
                                    return;
                                }
                                continue;
                            }
                        },
                    };
                    match wait_for_client(&current, &thread_stop) {
                        ConnectOutcome::Stopped => return,
                        ConnectOutcome::Retry => {}
                        ConnectOutcome::Connected => {
                            // Keep the name owned by creating the next instance first.
                            instance = create_instance(&name, &sa, false).ok();
                            let stream = AcceptedStream::new(current, thread_notify.clone());
                            if accepted_tx.send(stream).is_err() {
                                return;
                            }
                            let _ = thread_notify.send(Notice::Io);
                        }
                    }
                }
            })
            .map_err(|e| EngineError::Ipc(format!("spawn pipe accept thread: {e}")))?;
        Ok(Self {
            endpoint: endpoint.clone(),
            accepted: Mutex::new(accepted_rx),
            notices: Mutex::new(notify_rx),
            notify: notify_tx,
            stop_event,
            accept_thread: Some(accept_thread),
        })
    }

    pub(in crate::engine::ipc) const fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Returns one connection accepted by the accept thread, without blocking.
    pub(in crate::engine::ipc) fn accept(&self) -> io::Result<Option<AcceptedStream>> {
        let rx = self
            .accepted
            .lock()
            .map_err(|_| io::Error::other("pipe accept queue poisoned"))?;
        match rx.try_recv() {
            Ok(stream) => Ok(Some(stream)),
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => Ok(None),
        }
    }

    /// Waits on the server channel with `recv_timeout` (root ADR 0226 section 4).
    pub(in crate::engine::ipc) fn wait(
        &self,
        _conns: &[ConnWaitKey],
        timeout: Duration,
        wakeup: Option<WakeupFd>,
    ) -> Result<IpcWaitOutcome, EngineError> {
        let rx = self
            .notices
            .lock()
            .map_err(|_| EngineError::Ipc("pipe notice channel poisoned".to_string()))?;
        let is_wakeup = |n: &Notice| matches!(n, Notice::Wakeup(id) if Some(*id) == wakeup);
        let first = match rx.recv_timeout(timeout) {
            Ok(n) => n,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                return Ok(IpcWaitOutcome::TimedOut);
            }
        };
        let mut wakeup_ready = is_wakeup(&first);
        while let Ok(n) = rx.try_recv() {
            wakeup_ready |= is_wakeup(&n);
        }
        Ok(IpcWaitOutcome::Ready { wakeup_ready })
    }

    pub(in crate::engine::ipc) fn wakeup_pipe(&self) -> WakeupPipe {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        WakeupPipe {
            tx: self.notify.clone(),
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: Valid event handle.
        unsafe {
            let _ = SetEvent(self.stop_event.raw());
        }
        if let Some(t) = self.accept_thread.take() {
            let _ = t.join();
        }
    }
}

/// Returns the wait key of an accepted stream (unused on Windows).
pub(in crate::engine::ipc) fn wait_key(_stream: &AcceptedStream) -> ConnWaitKey {}

/// Starts the reader thread of a peer-verified stream.
pub(in crate::engine::ipc) fn activate(stream: &mut AcceptedStream) -> io::Result<()> {
    stream.start_reader()
}

/// Connects to `endpoint`, mapping a missing pipe to [`EngineError::NotRunning`]
/// and waiting while every instance is busy.
pub(in crate::engine::ipc) fn connect(
    endpoint: &IpcEndpoint,
    io_timeout: Duration,
) -> Result<ClientStream, HelloFailure> {
    let name = to_wide(endpoint.pipe_name());
    let deadline = Instant::now() + io_timeout;
    loop {
        // SAFETY: `name` is NUL-terminated UTF-16; other pointer arguments are null.
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                core::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                core::ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE && !h.is_null() {
            return Ok(ClientStream {
                pipe: PipeHandle(HandleGuard(h)),
                read_timeout: Some(io_timeout),
                write_timeout: Some(io_timeout),
            });
        }
        // SAFETY: No arguments.
        match unsafe { GetLastError() } {
            ERROR_FILE_NOT_FOUND => {
                return Err(HelloFailure::Unanswered(EngineError::NotRunning));
            }
            ERROR_PIPE_BUSY => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(HelloFailure::Unanswered(EngineError::Ipc(format!(
                        "connect {endpoint}: pipe busy"
                    ))));
                }
                // SAFETY: `name` is NUL-terminated UTF-16.
                let _ = unsafe { WaitNamedPipeW(name.as_ptr(), timeout_ms(Some(remaining))) };
            }
            err => {
                return Err(HelloFailure::Rejected(EngineError::Ipc(format!(
                    "connect {endpoint}: {}",
                    io::Error::from_raw_os_error(err as i32)
                ))));
            }
        }
    }
}

/// Wakes `IpcServer::wait_for_readiness` by sending on the server channel.
pub struct WakeupPipe {
    tx: Sender<Notice>,
    id: u64,
}

impl WakeupPipe {
    /// Returns the identifier to pass to `IpcServer::wait_for_readiness`.
    #[must_use]
    pub const fn read_fd(&self) -> WakeupFd {
        self.id
    }

    /// Sends a wakeup notice (coalesced by the waiter).
    pub fn notify(&self) {
        let _ = self.tx.send(Notice::Wakeup(self.id));
    }

    /// No-op: notices are consumed by `wait_for_readiness`.
    pub fn drain(&self) {}
}

/// Reads the client process id and its token user SID.
pub(in crate::engine::ipc) fn read_peer_credentials(
    stream: &AcceptedStream,
) -> Result<PeerCredentials, EngineError> {
    let pid = stream
        .client_process_id()
        .map_err(|e| EngineError::Ipc(format!("GetNamedPipeClientProcessId: {e}")))?;
    let sid = crate::win32::pid_user_sid(pid)
        .map_err(|e| EngineError::Ipc(format!("client token SID: {e}")))?;
    Ok(PeerCredentials {
        uid: sid,
        pid: Some(pid),
    })
}
