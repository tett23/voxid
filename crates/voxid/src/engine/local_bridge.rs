//! Loopback-only (`127.0.0.1`) HTTP/WebSocket bridge for Stream Deck and local tools (ADR 0041).
//!
//! Runs on a dedicated non-real-time thread and forwards validated JSON [`IpcRequest`]s
//! over a bounded non-blocking channel so network I/O never touches or blocks the audio thread.

use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use super::ws_common::{
    LineReadError, compute_ws_accept, fill_random_bytes, read_bounded_line, read_ws_frame,
    write_ws_frame,
};
use super::{EngineError, IpcRequest, IpcResponse};

const BRIDGE_CHANNEL_CAPACITY: usize = 64;

/// Maximum number of concurrent active client connections handled by `LocalBridgeServer`.
pub const MAX_CONCURRENT_CONNECTIONS: usize = 32;
/// Maximum byte length of a single HTTP request or header line.
pub const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
/// Maximum number of HTTP header lines accepted per request.
pub const MAX_HEADER_COUNT: usize = 64;
/// Maximum HTTP POST body or WebSocket frame payload size in bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// Pending request received by the bridge thread and awaiting control-thread execution.
pub struct BridgePendingRequest {
    request: IpcRequest,
    reply_tx: mpsc::Sender<IpcResponse>,
}

/// Loopback-only HTTP/WebSocket bridge server bound strictly to `127.0.0.1`.
pub struct LocalBridgeServer {
    local_addr: SocketAddr,
    auth_token: String,
    stop_flag: Arc<AtomicBool>,
    rx: Receiver<BridgePendingRequest>,
    handle: Option<JoinHandle<()>>,
}

impl LocalBridgeServer {
    /// Starts the bridge bound strictly to `127.0.0.1:<port>` with an auto-generated
    /// 32-byte random Bearer token (pass `0` for ephemeral test port).
    pub fn start(port: u16) -> Result<Self, EngineError> {
        Self::start_with_token(port, None)
    }

    /// Starts the bridge bound strictly to `127.0.0.1:<port>`, using the provided
    /// `auth_token` if non-empty or auto-generating a 32-byte random token otherwise.
    pub fn start_with_token(port: u16, auth_token: Option<&str>) -> Result<Self, EngineError> {
        let resolved_token = resolve_auth_token(auth_token)?;
        let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
        let listener = TcpListener::bind(addr)
            .map_err(|e| EngineError::Ipc(format!("bind local bridge {addr}: {e}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| EngineError::Ipc(format!("set_nonblocking local bridge: {e}")))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| EngineError::Ipc(format!("local_addr: {e}")))?;

        let (tx, rx) = mpsc::sync_channel::<BridgePendingRequest>(BRIDGE_CHANNEL_CAPACITY);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop_flag);
        let thread_token = Arc::new(resolved_token.clone());
        let bound_port = local_addr.port();

        let handle = std::thread::Builder::new()
            .name("voxid-local-bridge".to_string())
            .spawn(move || accept_loop(listener, tx, thread_stop, thread_token, bound_port))
            .map_err(|e| EngineError::Ipc(format!("spawn local bridge thread: {e}")))?;

        Ok(Self {
            local_addr,
            auth_token: resolved_token,
            stop_flag,
            rx,
            handle: Some(handle),
        })
    }

    /// Returns the bound `127.0.0.1:<port>` socket address.
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Returns the active Bearer authentication token required on all requests.
    #[must_use]
    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    /// Non-blockingly drains pending requests on the control thread and replies to each caller.
    pub fn poll(&self, mut handler: impl FnMut(IpcRequest) -> IpcResponse) -> usize {
        let mut count = 0;
        while let Ok(pending) = self.rx.try_recv() {
            let resp = handler(pending.request);
            let _ = pending.reply_tx.send(resp);
            count += 1;
        }
        count
    }
}

impl Drop for LocalBridgeServer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.local_addr, Duration::from_millis(50));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn resolve_auth_token(auth_token: Option<&str>) -> Result<String, EngineError> {
    if let Some(token) = auth_token {
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    generate_random_token()
}

fn generate_random_token() -> Result<String, EngineError> {
    let mut bytes = [0u8; 32];
    fill_random_bytes(&mut bytes)
        .map_err(|e| EngineError::Ipc(format!("generate bridge token: {e}")))?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn verify_bearer_token(header_val: &str, expected_token: &str) -> bool {
    let mut parts = header_val.splitn(2, char::is_whitespace);
    let Some(scheme) = parts.next() else {
        return false;
    };
    let Some(rest) = parts.next() else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return false;
    }
    let token = rest.trim();
    !token.is_empty() && constant_time_eq(token.as_bytes(), expected_token.as_bytes())
}

fn is_valid_loopback_host(host: &str, bound_port: u16) -> bool {
    let trimmed = host.trim();
    if trimmed.eq_ignore_ascii_case("localhost") || trimmed == "127.0.0.1" {
        return true;
    }
    if let Some((h, p)) = trimmed.rsplit_once(':')
        && (h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1")
        && let Ok(parsed_port) = p.parse::<u16>()
    {
        return parsed_port == bound_port;
    }
    false
}

fn is_valid_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("HTTP://"))
    else {
        return false;
    };
    if rest.eq_ignore_ascii_case("localhost") || rest == "127.0.0.1" {
        return true;
    }
    if let Some((h, p)) = rest.rsplit_once(':')
        && (h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1")
    {
        return !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok();
    }
    false
}

fn accept_loop(
    listener: TcpListener,
    tx: SyncSender<BridgePendingRequest>,
    stop_flag: Arc<AtomicBool>,
    auth_token: Arc<String>,
    bound_port: u16,
) {
    let active_connections = Arc::new(AtomicUsize::new(0));
    while !stop_flag.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let acquired = active_connections
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                        if cur < MAX_CONCURRENT_CONNECTIONS {
                            Some(cur + 1)
                        } else {
                            None
                        }
                    })
                    .is_ok();
                if !acquired {
                    drop(stream);
                    continue;
                }
                let guard = ConnectionGuard(Arc::clone(&active_connections));
                let tx_clone = tx.clone();
                let stop_clone = Arc::clone(&stop_flag);
                let token_clone = Arc::clone(&auth_token);
                let _ = std::thread::Builder::new()
                    .name("voxid-bridge-conn".to_string())
                    .spawn(move || {
                        let _guard = guard;
                        handle_client(stream, &tx_clone, &stop_clone, &token_clone, bound_port);
                    });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn dispatch_to_control(tx: &SyncSender<BridgePendingRequest>, request: IpcRequest) -> IpcResponse {
    let (reply_tx, reply_rx) = mpsc::channel();
    let pending = BridgePendingRequest { request, reply_tx };
    match tx.try_send(pending) {
        Ok(()) => match reply_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(resp) => resp,
            Err(_) => IpcResponse::Error {
                code: "timeout".to_string(),
                message: "control thread did not respond in time".to_string(),
            },
        },
        Err(_) => IpcResponse::Error {
            code: "bridge_busy".to_string(),
            message: "local bridge command queue is full".to_string(),
        },
    }
}

fn handle_client(
    mut stream: TcpStream,
    tx: &SyncSender<BridgePendingRequest>,
    stop_flag: &AtomicBool,
    auth_token: &str,
    bound_port: u16,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };

    let request_line = match read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES) {
        Ok(Some(line)) => line,
        Ok(None) | Err(LineReadError::Io) => return,
        Err(LineReadError::TooLong) => {
            let _ = write_http_json(
                &mut stream,
                431,
                &IpcResponse::Error {
                    code: "header_too_large".to_string(),
                    message: "HTTP request line exceeds maximum length".to_string(),
                },
            );
            return;
        }
    };
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        let _ = write_http_json(
            &mut stream,
            400,
            &IpcResponse::Error {
                code: "bad_request".to_string(),
                message: "malformed HTTP request line".to_string(),
            },
        );
        return;
    }
    let method = parts[0];
    let path = parts[1];

    let mut content_length = 0usize;
    let mut invalid_content_length = false;
    let mut is_websocket = false;
    let mut ws_key: Option<String> = None;
    let mut host_header: Option<String> = None;
    let mut origin_header: Option<String> = None;
    let mut auth_header: Option<String> = None;
    let mut header_count = 0usize;

    loop {
        let line = match read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES) {
            Ok(Some(line)) => line,
            Ok(None) | Err(LineReadError::Io) => return,
            Err(LineReadError::TooLong) => {
                let _ = write_http_json(
                    &mut stream,
                    431,
                    &IpcResponse::Error {
                        code: "header_too_large".to_string(),
                        message: "HTTP header line exceeds 8 KiB limit".to_string(),
                    },
                );
                return;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADER_COUNT {
            let _ = write_http_json(
                &mut stream,
                431,
                &IpcResponse::Error {
                    code: "header_too_large".to_string(),
                    message: "HTTP header count exceeds 64-line limit".to_string(),
                },
            );
            return;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            let name_lower = name.trim().to_ascii_lowercase();
            let val_trimmed = val.trim();
            match name_lower.as_str() {
                "content-length" => match val_trimmed.parse::<usize>() {
                    Ok(len) => content_length = len,
                    Err(_) => invalid_content_length = true,
                },
                "upgrade" if val_trimmed.eq_ignore_ascii_case("websocket") => {
                    is_websocket = true;
                }
                "sec-websocket-key" => {
                    ws_key = Some(val_trimmed.to_string());
                }
                "host" => {
                    host_header = Some(val_trimmed.to_string());
                }
                "origin" => {
                    origin_header = Some(val_trimmed.to_string());
                }
                "authorization" => {
                    auth_header = Some(val_trimmed.to_string());
                }
                _ => {}
            }
        }
    }

    if !host_header
        .as_deref()
        .is_some_and(|h| is_valid_loopback_host(h, bound_port))
    {
        let _ = write_http_json(
            &mut stream,
            403,
            &IpcResponse::Error {
                code: "forbidden_host".to_string(),
                message: "missing or non-loopback Host header".to_string(),
            },
        );
        return;
    }

    if let Some(origin) = origin_header.as_deref()
        && !is_valid_loopback_origin(origin)
    {
        let _ = write_http_json(
            &mut stream,
            403,
            &IpcResponse::Error {
                code: "forbidden_origin".to_string(),
                message: "non-loopback Origin header is not allowed".to_string(),
            },
        );
        return;
    }

    if !auth_header
        .as_deref()
        .is_some_and(|auth| verify_bearer_token(auth, auth_token))
    {
        let _ = write_http_json(
            &mut stream,
            401,
            &IpcResponse::Error {
                code: "unauthorized".to_string(),
                message: "missing or invalid Bearer token".to_string(),
            },
        );
        return;
    }

    if invalid_content_length {
        let _ = write_http_json(
            &mut stream,
            400,
            &IpcResponse::Error {
                code: "invalid_content_length".to_string(),
                message: "Content-Length header must be a valid non-negative integer".to_string(),
            },
        );
        return;
    }

    if is_websocket {
        if let Some(key) = ws_key {
            handle_websocket(stream, reader, &key, tx, stop_flag);
        }
        return;
    }

    if method == "GET" && path == "/api/v1/status" {
        let resp = dispatch_to_control(tx, IpcRequest::Status);
        let _ = write_http_json(&mut stream, 200, &resp);
        return;
    }
    if method == "GET" && path == "/api/v1/se/status" {
        let resp = dispatch_to_control(tx, IpcRequest::SeQueueStatus { queue_id: None });
        let status_code = if matches!(resp, IpcResponse::Error { .. }) {
            400
        } else {
            200
        };
        let _ = write_http_json(&mut stream, status_code, &resp);
        return;
    }

    if method != "POST" {
        let _ = write_http_json(
            &mut stream,
            405,
            &IpcResponse::Error {
                code: "method_not_allowed".to_string(),
                message: format!("unsupported method {method}"),
            },
        );
        return;
    }

    if content_length > MAX_BODY_BYTES {
        let _ = write_http_json(
            &mut stream,
            413,
            &IpcResponse::Error {
                code: "payload_too_large".to_string(),
                message: "JSON body exceeds 64 KiB limit".to_string(),
            },
        );
        return;
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        let _ = write_http_json(
            &mut stream,
            400,
            &IpcResponse::Error {
                code: "invalid_body".to_string(),
                message: "failed to read HTTP body".to_string(),
            },
        );
        return;
    }

    let req = match serde_json::from_slice::<IpcRequest>(&body) {
        Ok(r) => r,
        Err(err) => {
            let _ = write_http_json(
                &mut stream,
                400,
                &IpcResponse::Error {
                    code: "invalid_json".to_string(),
                    message: err.to_string(),
                },
            );
            return;
        }
    };

    let resp = dispatch_to_control(tx, req);
    let status_code = if matches!(resp, IpcResponse::Error { .. }) {
        400
    } else {
        200
    };
    let _ = write_http_json(&mut stream, status_code, &resp);
}

fn write_http_json(
    stream: &mut TcpStream,
    status_code: u16,
    response: &IpcResponse,
) -> std::io::Result<()> {
    let reason = match status_code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    };
    let json = serde_json::to_string(response).unwrap_or_else(|_| {
        r#"{"Error":{"code":"encode_error","message":"failed to encode response"}}"#.to_string()
    });
    let header = format!(
        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        json.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(json.as_bytes())?;
    stream.flush()
}

fn handle_websocket(
    mut stream: TcpStream,
    mut reader: BufReader<TcpStream>,
    sec_key: &str,
    tx: &SyncSender<BridgePendingRequest>,
    stop_flag: &AtomicBool,
) {
    let accept = compute_ws_accept(sec_key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(handshake.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    while !stop_flag.load(Ordering::SeqCst) {
        let Ok((opcode, payload)) = read_ws_frame(&mut reader, MAX_BODY_BYTES) else {
            break;
        };
        match opcode {
            0x8 => {
                // Close frame
                let _ = write_ws_frame(&mut stream, 0x8, &[], None);
                break;
            }
            0x9 => {
                // Ping -> Pong
                let _ = write_ws_frame(&mut stream, 0xA, &payload, None);
            }
            0x1 => {
                // Text frame containing JSON IpcRequest
                let resp = match serde_json::from_slice::<IpcRequest>(&payload) {
                    Ok(req) => dispatch_to_control(tx, req),
                    Err(err) => IpcResponse::Error {
                        code: "invalid_json".to_string(),
                        message: err.to_string(),
                    },
                };
                if let Ok(encoded) = serde_json::to_string(&resp)
                    && write_ws_frame(&mut stream, 0x1, encoded.as_bytes(), None).is_err()
                {
                    break;
                }
            }
            _ => {}
        }
    }
}
