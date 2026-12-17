//! Loopback-only (`127.0.0.1`) HTTP/WebSocket bridge for Stream Deck and local tools (ADR 0041).
//!
//! Runs on a dedicated non-real-time thread and forwards validated JSON [`IpcRequest`]s
//! over a bounded non-blocking channel so network I/O never touches or blocks the audio thread.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{EngineError, IpcRequest, IpcResponse};

const BRIDGE_CHANNEL_CAPACITY: usize = 64;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Pending request received by the bridge thread and awaiting control-thread execution.
pub struct BridgePendingRequest {
    request: IpcRequest,
    reply_tx: mpsc::Sender<IpcResponse>,
}

/// Loopback-only HTTP/WebSocket bridge server bound strictly to `127.0.0.1`.
pub struct LocalBridgeServer {
    local_addr: SocketAddr,
    stop_flag: Arc<AtomicBool>,
    rx: Receiver<BridgePendingRequest>,
    handle: Option<JoinHandle<()>>,
}

impl LocalBridgeServer {
    /// Starts the bridge bound strictly to `127.0.0.1:<port>` (pass `0` for ephemeral test port).
    pub fn start(port: u16) -> Result<Self, EngineError> {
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

        let handle = std::thread::Builder::new()
            .name("voxid-local-bridge".to_string())
            .spawn(move || accept_loop(listener, tx, thread_stop))
            .map_err(|e| EngineError::Ipc(format!("spawn local bridge thread: {e}")))?;

        Ok(Self {
            local_addr,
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

fn accept_loop(
    listener: TcpListener,
    tx: SyncSender<BridgePendingRequest>,
    stop_flag: Arc<AtomicBool>,
) {
    while !stop_flag.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let tx_clone = tx.clone();
                let stop_clone = Arc::clone(&stop_flag);
                let _ = std::thread::Builder::new()
                    .name("voxid-bridge-conn".to_string())
                    .spawn(move || handle_client(stream, &tx_clone, &stop_clone));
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
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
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
    let mut is_websocket = false;
    let mut ws_key: Option<String> = None;

    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            let name_lower = name.trim().to_ascii_lowercase();
            let val_trimmed = val.trim();
            if name_lower == "content-length" {
                content_length = val_trimmed.parse::<usize>().unwrap_or(0);
            } else if name_lower == "upgrade" && val_trimmed.eq_ignore_ascii_case("websocket") {
                is_websocket = true;
            } else if name_lower == "sec-websocket-key" {
                ws_key = Some(val_trimmed.to_string());
            }
        }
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

    if content_length > 64 * 1024 {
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
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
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
        let Some((opcode, payload)) = read_ws_frame(&mut reader) else {
            break;
        };
        match opcode {
            0x8 => {
                // Close frame
                let _ = write_ws_frame(&mut stream, 0x8, &[]);
                break;
            }
            0x9 => {
                // Ping -> Pong
                let _ = write_ws_frame(&mut stream, 0xA, &payload);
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
                    && write_ws_frame(&mut stream, 0x1, encoded.as_bytes()).is_err()
                {
                    break;
                }
            }
            _ => {}
        }
    }
}

fn read_ws_frame(reader: &mut BufReader<TcpStream>) -> Option<(u8, Vec<u8>)> {
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).ok()?;
    let opcode = header[0] & 0x0F;
    let masked = (header[1] & 0x80) != 0;
    let mut len = u64::from(header[1] & 0x7F);
    if len == 126 {
        let mut ext = [0u8; 2];
        reader.read_exact(&mut ext).ok()?;
        len = u64::from(u16::from_be_bytes(ext));
    } else if len == 127 {
        let mut ext = [0u8; 8];
        reader.read_exact(&mut ext).ok()?;
        len = u64::from_be_bytes(ext);
    }
    if len > 64 * 1024 {
        return None;
    }
    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m).ok()?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len as usize];
    if len > 0 {
        reader.read_exact(&mut payload).ok()?;
    }
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Some((opcode, payload))
}

fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    stream.write_all(&[0x80 | (opcode & 0x0F)])?;
    let len = payload.len();
    if len < 126 {
        stream.write_all(&[len as u8])?;
    } else if len <= u16::MAX as usize {
        stream.write_all(&[126])?;
        stream.write_all(&(len as u16).to_be_bytes())?;
    } else {
        stream.write_all(&[127])?;
        stream.write_all(&(len as u64).to_be_bytes())?;
    }
    stream.write_all(payload)?;
    stream.flush()
}

fn compute_ws_accept(key: &str) -> String {
    let mut input = Vec::with_capacity(key.len() + WS_GUID.len());
    input.extend_from_slice(key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1(&input);
    base64_encode(&digest)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}
