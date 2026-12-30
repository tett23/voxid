//! Binary-framed persistent engine IPC (ADR 0162) with 12-byte `VXIP` framing
//! (ADR 0166). The OS transport (Unix domain socket `engine.sock` or the
//! Windows named pipe) lives in [`transport`] (root ADR 0226 section 4).

pub mod transport;

use std::io::{self, Read, Write};
#[cfg(unix)]
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::ipc_wire::{
    FrameIoError, HelloRespPayload, IPC_FRAME_HEADER_BYTES, IpcFrameKind, decode_ack_payload,
    decode_frame_header, decode_hello_req, decode_hello_resp, decode_live_commit_payload,
    decode_revision_mismatch_payload, decode_status_resp, decode_stream_hello_resp,
    encode_ack_payload, encode_frame_header, encode_hello_req, encode_hello_resp,
    encode_live_commit_payload, encode_recording_status_resp, encode_revision_mismatch_payload,
    encode_status_resp, encode_stream_hello_resp, read_frame, write_frame,
};
use super::{
    EngineError, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, PeerCredentials, PeerUserId,
};
#[cfg(unix)]
pub use transport::read_peer_credentials;
use transport::{AcceptedStream, ClientStream, ConnWaitKey, Listener};
pub use transport::{IpcEndpoint, WakeupFd, WakeupPipe, engine_endpoint, player_endpoint};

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
/// Root ADR 0270 status extension opt-in, carried on a StatusReq frame only.
const RECORDING_STATUS_REQUEST: &[u8] = &[1];
/// Default upper bound for `run_daemon` event-driven wait timeout (ADR 0176).
pub const DEFAULT_DAEMON_WAIT_TIMEOUT: Duration = Duration::from_millis(10);

/// Outcome of a single [`IpcServer::wait_for_readiness`] call (ADR 0176).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcWaitOutcome {
    /// The listener, at least one client connection, or the wakeup became ready.
    Ready { wakeup_ready: bool },
    /// The timeout elapsed with no readable fd events.
    TimedOut,
    /// Interrupted by a POSIX signal (`EINTR`); caller should re-check stop flags.
    Interrupted,
}

#[derive(Debug, Serialize, Deserialize)]
struct ErrorFramePayload {
    code: String,
    message: String,
}

struct ClientConnection {
    stream: AcceptedStream,
    read_buf: Vec<u8>,
    expected_frame_len: Option<usize>,
    expected_kind: Option<IpcFrameKind>,
    partial_started_at: Option<Instant>,
}

impl ClientConnection {
    fn new(stream: AcceptedStream) -> Self {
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

/// Non-blocking engine IPC server speaking 12-byte `VXIP` binary framing over
/// persistent client connections (ADR 0162, ADR 0166, root ADR 0226).
pub struct IpcServer {
    listener: Listener,
    expected_uid: PeerUserId,
    state: Mutex<ServerState>,
}

impl IpcServer {
    /// Binds the engine endpoint (Unix: `engine.sock` with `0o700` parent and
    /// `0o600` socket; Windows: the named pipe with a current-user-only DACL).
    pub fn bind(endpoint: impl Into<IpcEndpoint>) -> Result<Self, EngineError> {
        let endpoint = endpoint.into();
        let listener = Listener::bind(&endpoint)?;
        Ok(Self {
            listener,
            expected_uid: transport::current_user_id(),
            state: Mutex::new(ServerState::default()),
        })
    }

    /// Returns the peer identity enforced for incoming connections (Unix: UID,
    /// Windows: SID).
    #[must_use]
    pub fn expected_uid(&self) -> &PeerUserId {
        &self.expected_uid
    }

    /// Returns the bound endpoint.
    #[must_use]
    pub fn endpoint(&self) -> &IpcEndpoint {
        self.listener.endpoint()
    }

    /// Returns the bound socket path.
    #[cfg(unix)]
    #[must_use]
    pub fn path(&self) -> &Path {
        self.listener.endpoint().path()
    }

    /// Creates a [`WakeupPipe`] that wakes [`Self::wait_for_readiness`].
    pub fn wakeup_pipe(&self) -> Result<WakeupPipe, EngineError> {
        #[cfg(unix)]
        {
            WakeupPipe::new()
        }
        #[cfg(windows)]
        {
            Ok(self.listener.wakeup_pipe())
        }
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

    /// Waits up to `timeout` until the listener, any active client connection,
    /// or the optional wakeup becomes ready (Unix: `poll(2)` on the fds;
    /// Windows: `recv_timeout` on the server channel).
    ///
    /// Releases the internal connection mutex before waiting.
    /// Precondition: must be called from the single thread owning `IpcServer`
    /// polling so snapshotted client fds are not closed concurrently. On Unix,
    /// passing a negative `wakeup_fd` returns `Err(EngineError::Ipc(...))`.
    pub fn wait_for_readiness(
        &self,
        timeout: Duration,
        wakeup_fd: Option<WakeupFd>,
    ) -> Result<IpcWaitOutcome, EngineError> {
        let mut keys: [ConnWaitKey; MAX_IPC_CONNECTIONS] = Default::default();
        let mut n = 0usize;
        {
            let state = self
                .state
                .lock()
                .map_err(|_| EngineError::Ipc("IPC server state lock poisoned".to_string()))?;
            for conn in state.connections.iter().take(MAX_IPC_CONNECTIONS) {
                keys[n] = transport::wait_key(&conn.stream);
                n += 1;
            }
        }
        self.listener.wait(&keys[..n], timeout, wakeup_fd)
    }

    /// Polls for pending connections and ready binary frames, verifying peer UID
    /// on accept and dispatching decoded requests to `handler`.
    pub fn poll(
        &self,
        mut handler: impl FnMut(IpcRequest) -> IpcResponse,
    ) -> Result<usize, EngineError> {
        self.poll_with_peer_reader(transport::read_peer_credentials, &mut handler)
    }

    /// Polls using a custom peer-credential reader hook (for unit testing
    /// mismatched-UID rejection without root privileges).
    pub fn poll_with_peer_reader(
        &self,
        mut read_creds: impl FnMut(&AcceptedStream) -> Result<PeerCredentials, EngineError>,
        handler: &mut impl FnMut(IpcRequest) -> IpcResponse,
    ) -> Result<usize, EngineError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| EngineError::Ipc("IPC server state lock poisoned".to_string()))?;

        // 1. Accept new connections and verify peer credentials once per connection.
        loop {
            match self.listener.accept() {
                Ok(Some(mut stream)) => match read_creds(&stream) {
                    Ok(creds) if creds.uid == self.expected_uid => {
                        if state.connections.len() >= MAX_IPC_CONNECTIONS {
                            drop(stream);
                            continue;
                        }
                        if transport::activate(&mut stream).is_err() {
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
                Ok(None) => break,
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

        let payload = &conn.read_buf[IPC_FRAME_HEADER_BYTES..total_len];
        let recording_status_requested =
            kind == IpcFrameKind::StatusReq && payload == RECORDING_STATUS_REQUEST;
        let response = {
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

        let encoded = match &response {
            IpcResponse::Status(status) if recording_status_requested => {
                encode_recording_status_resp(status)
                    .map(|payload| (IpcFrameKind::StatusResp, payload))
            }
            _ => encode_response_to_frame(&response),
        };
        match encoded {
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
    stream: &mut impl Write,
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
    stream: &mut impl Write,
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
            if !payload.is_empty() && payload != RECORDING_STATUS_REQUEST {
                return Err(EngineError::Ipc("invalid StatusReq payload".to_string()));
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
        IpcResponse::StreamHello { name, epoch } => Ok((
            IpcFrameKind::StreamHelloResp,
            encode_stream_hello_resp(name, *epoch)?,
        )),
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
        IpcFrameKind::StreamHelloResp => {
            let (name, epoch) = decode_stream_hello_resp(payload)?;
            Ok(IpcResponse::StreamHello { name, epoch })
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

fn exchange_frame_on_stream(
    stream: &mut ClientStream,
    kind: IpcFrameKind,
    payload: &[u8],
) -> Result<(IpcFrameKind, Vec<u8>), FrameIoError> {
    write_frame(stream, kind, payload)?;
    read_frame(stream)
}

fn exchange_status_on_stream(
    stream: &mut ClientStream,
    try_recording_status: &mut bool,
) -> Result<(IpcFrameKind, Vec<u8>), FrameIoError> {
    if *try_recording_status {
        let (kind, payload) =
            exchange_frame_on_stream(stream, IpcFrameKind::StatusReq, RECORDING_STATUS_REQUEST)?;
        let unsupported = kind == IpcFrameKind::ErrorResp
            && serde_json::from_slice::<ErrorFramePayload>(&payload)
                .is_ok_and(|error| error.code == "invalid_request");
        if !unsupported {
            return Ok((kind, payload));
        }
        *try_recording_status = false;
    }
    exchange_frame_on_stream(stream, IpcFrameKind::StatusReq, &[])
}

/// Why a connection attempt with `Hello` failed (root ADR 0226 section 1).
#[derive(Debug, Clone, PartialEq)]
pub enum HelloFailure {
    /// No daemon answered: none listens, or the connection was dropped or timed out before the
    /// answer. A later attempt may succeed.
    Unanswered(EngineError),
    /// The endpoint cannot be used, or the answer is invalid or of another protocol version.
    /// Trying again gives the same result.
    Rejected(EngineError),
}

impl From<HelloFailure> for EngineError {
    fn from(failure: HelloFailure) -> Self {
        match failure {
            HelloFailure::Unanswered(err) | HelloFailure::Rejected(err) => err,
        }
    }
}

impl From<FrameIoError> for HelloFailure {
    fn from(err: FrameIoError) -> Self {
        if is_reconnectable_io_error(&err) {
            Self::Unanswered(err.into())
        } else {
            Self::Rejected(err.into())
        }
    }
}

/// Persistent client holding a reusable engine connection with automatic
/// single reconnect + `Hello` renegotiation on disconnect (ADR 0166).
pub struct PersistentIpcClient {
    endpoint: IpcEndpoint,
    stream: Option<ClientStream>,
    negotiated_revision: Option<u64>,
    negotiated_telemetry_shm_name: Option<String>,
    hello_on_connect: bool,
    allow_legacy_mock: bool,
    try_recording_status: bool,
    reconnect_count: u64,
    read_timeout: Duration,
    write_timeout: Duration,
}

impl PersistentIpcClient {
    /// Creates a new disconnected persistent client targeting `endpoint`.
    #[must_use]
    pub fn new(endpoint: impl Into<IpcEndpoint>) -> Self {
        Self {
            endpoint: endpoint.into(),
            stream: None,
            negotiated_revision: None,
            negotiated_telemetry_shm_name: None,
            hello_on_connect: true,
            allow_legacy_mock: false,
            try_recording_status: true,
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

    /// Returns the endpoint targeted by this client.
    #[must_use]
    pub const fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Returns the socket path targeted by this client.
    #[cfg(unix)]
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        self.endpoint.path()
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
        self.try_hello().map_err(EngineError::from)
    }

    /// Same as [`Self::connect_and_hello`], but tells a daemon that did not answer from one whose
    /// answer cannot be used.
    pub fn try_hello(&mut self) -> Result<IpcResponse, HelloFailure> {
        self.stream = None;
        self.try_recording_status = true;
        let mut stream = transport::connect(&self.endpoint, CLIENT_IO_TIMEOUT)?;
        let _ = stream.set_read_timeout(Some(self.read_timeout));
        let _ = stream.set_write_timeout(Some(self.write_timeout));

        let hello_bytes = encode_hello_req(IPC_PROTOCOL_VERSION);
        let (rk, rp) = exchange_frame_on_stream(&mut stream, IpcFrameKind::HelloReq, &hello_bytes)?;
        let resp = decode_frame_to_response(rk, &rp).map_err(HelloFailure::Rejected)?;
        match &resp {
            IpcResponse::Hello {
                protocol_version,
                telemetry_shm_name,
                config_revision,
                ..
            } => {
                if *protocol_version != IPC_PROTOCOL_VERSION {
                    return Err(HelloFailure::Rejected(EngineError::ProtocolMismatch {
                        expected: IPC_PROTOCOL_VERSION,
                        actual: *protocol_version,
                        message: format!(
                            "IPC protocol mismatch: client={IPC_PROTOCOL_VERSION}, daemon={protocol_version}"
                        ),
                    }));
                }
                self.negotiated_revision = Some(*config_revision);
                self.negotiated_telemetry_shm_name = telemetry_shm_name.clone();
                self.stream = Some(stream);
                Ok(resp)
            }
            IpcResponse::Error { code, message } if code == "protocol_mismatch" => {
                Err(HelloFailure::Rejected(EngineError::ProtocolMismatch {
                    expected: IPC_PROTOCOL_VERSION,
                    actual: 0,
                    message: message.clone(),
                }))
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
                Err(HelloFailure::Rejected(EngineError::Ipc(format!(
                    "unexpected IPC response to Hello handshake: {other:?}"
                ))))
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
            self.try_recording_status = true;
            #[cfg_attr(unix, allow(unused_mut))]
            let mut stream = transport::connect(&self.endpoint, CLIENT_IO_TIMEOUT)?;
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
            let answer = if req_kind == IpcFrameKind::StatusReq {
                exchange_status_on_stream(stream, &mut self.try_recording_status)
            } else {
                exchange_frame_on_stream(stream, req_kind, &req_payload)
            };
            match answer {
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
    /// Connects to `endpoint` and sends one binary-framed request.
    pub fn send(
        endpoint: impl Into<IpcEndpoint>,
        request: &IpcRequest,
    ) -> Result<IpcResponse, EngineError> {
        send_ipc_request(endpoint, request)
    }
}

/// Sends one binary-framed [`IpcRequest`] to `endpoint` and returns the
/// [`IpcResponse`].
///
/// Returns [`EngineError::NotRunning`] when the endpoint does not exist or
/// refuses connection.
pub fn send_ipc_request(
    endpoint: impl Into<IpcEndpoint>,
    request: &IpcRequest,
) -> Result<IpcResponse, EngineError> {
    let (req_kind, req_payload) = encode_request_to_frame(request)?;
    let mut stream = transport::connect(&endpoint.into(), CLIENT_IO_TIMEOUT)?;
    let (rk, rp) = if req_kind == IpcFrameKind::StatusReq {
        exchange_status_on_stream(&mut stream, &mut true)
    } else {
        exchange_frame_on_stream(&mut stream, req_kind, &req_payload)
    }
    .map_err(EngineError::from)?;
    decode_frame_to_response(rk, &rp)
}

/// Same as [`send_ipc_request`], but waits for the answer no longer than `wait`. After that the
/// daemon still carries out the request when it gets to it, also when this process has ended.
pub fn post_ipc_request(
    endpoint: impl Into<IpcEndpoint>,
    request: &IpcRequest,
    wait: Duration,
) -> Result<IpcResponse, EngineError> {
    let (req_kind, req_payload) = encode_request_to_frame(request)?;
    let mut stream = transport::connect(&endpoint.into(), wait)?;
    let (rk, rp) = if req_kind == IpcFrameKind::StatusReq {
        exchange_status_on_stream(&mut stream, &mut true)
    } else {
        exchange_frame_on_stream(&mut stream, req_kind, &req_payload)
    }
    .map_err(EngineError::from)?;
    decode_frame_to_response(rk, &rp)
}

/// Sends a request on a connection of its own and returns without its answer. A daemon that is busy
/// carries it out when it gets to it, also when this process has ended. `wait` limits the time to
/// connect and to write.
pub fn write_ipc_request(
    endpoint: impl Into<IpcEndpoint>,
    request: &IpcRequest,
    wait: Duration,
) -> Result<(), EngineError> {
    let (kind, payload) = encode_request_to_frame(request)?;
    let mut stream = transport::connect(&endpoint.into(), wait)?;
    write_frame(&mut stream, kind, &payload).map_err(EngineError::from)
}

#[cfg(all(test, unix))]
mod tests {
    use super::transport::duration_to_poll_timeout_ms;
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

    fn recording_status() -> crate::telemetry::AudioEngineStatus {
        let mut status = crate::engine::AudioEngineRuntime::new_in_process(
            crate::config::VoxidConfig::default(),
            crate::engine::RuntimeMode::HeadlessDaemon,
        )
        .unwrap()
        .status();
        status.recording_active = true;
        status.recording_output_path = Some("/rec/take-part-0002.wav".to_string());
        status.recording_start_path = Some("/rec/take.wav".to_string());
        status
    }

    #[test]
    fn root_adr0270_i4_status_extension_requires_opt_in() {
        let (server, mut client) = ClientStream::pair().unwrap();
        let mut conn = ClientConnection::new(server);
        let status = recording_status();
        let mut reply = |request| {
            assert!(matches!(request, IpcRequest::Status));
            IpcResponse::Status(status.clone())
        };
        for request in [&[][..], RECORDING_STATUS_REQUEST] {
            write_frame(&mut conn.read_buf, IpcFrameKind::StatusReq, request).unwrap();
            assert_eq!(
                drain_buffered_frames(&mut conn, Instant::now(), &mut reply).1,
                1
            );
            let (kind, payload) = read_frame(&mut client).unwrap();
            assert_eq!(kind, IpcFrameKind::StatusResp);
            if request.is_empty() {
                assert_eq!(payload, encode_status_resp(&status).unwrap());
                let legacy = decode_status_resp(&payload).unwrap();
                assert_eq!(
                    legacy.recording_session_path(),
                    &status.recording_output_path
                );
            } else {
                assert_eq!(decode_status_resp(&payload).unwrap(), status);
            }
        }
    }

    #[test]
    fn root_adr0270_i4_status_retries_legacy_daemon_once_per_connection() {
        let (mut server, mut client) = ClientStream::pair().unwrap();
        let mut status = recording_status();
        status.recording_start_path = None;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert_eq!(
                    read_frame(&mut server).unwrap(),
                    (IpcFrameKind::StatusReq, RECORDING_STATUS_REQUEST.to_vec())
                );
                write_frame(
                    &mut server,
                    IpcFrameKind::ErrorResp,
                    br#"{"code":"invalid_request","message":"StatusReq must have empty payload"}"#,
                )
                .unwrap();
                for _ in 0..2 {
                    assert_eq!(
                        read_frame(&mut server).unwrap(),
                        (IpcFrameKind::StatusReq, Vec::new())
                    );
                    write_frame(
                        &mut server,
                        IpcFrameKind::StatusResp,
                        &encode_status_resp(&status).unwrap(),
                    )
                    .unwrap();
                }
            });
            let mut try_recording_status = true;
            for _ in 0..2 {
                let (kind, payload) =
                    exchange_status_on_stream(&mut client, &mut try_recording_status).unwrap();
                assert_eq!(kind, IpcFrameKind::StatusResp);
                assert_eq!(decode_status_resp(&payload).unwrap(), status);
                assert!(!try_recording_status);
            }
        });
    }
}
