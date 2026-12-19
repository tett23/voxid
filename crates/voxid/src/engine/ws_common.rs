//! Shared RFC 6455 WebSocket framing, HTTP header reading, SHA-1, and Base64 helpers
//! reused by `local_bridge` and `obs_ws` (ADR 0041, ADR 0161).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

/// RFC 6455 handshake GUID.
pub(crate) const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Error returned while reading a bounded HTTP header line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineReadError {
    TooLong,
    Io,
}

/// Error returned while reading a bounded RFC 6455 WebSocket frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameReadError {
    /// Payload length exceeded the caller-supplied maximum.
    TooLarge,
    /// Socket read timed out or returned `WouldBlock`.
    Timeout,
    /// Peer closed the stream cleanly or an I/O error occurred.
    Io,
}

/// Reads a single UTF-8 line capped at `max_bytes` from `reader`.
pub(crate) fn read_bounded_line(
    reader: &mut BufReader<TcpStream>,
    max_bytes: usize,
) -> Result<Option<String>, LineReadError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().map_err(|_| LineReadError::Io)?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let take = nl_pos + 1;
            if buf.len() + take > max_bytes {
                return Err(LineReadError::TooLong);
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        }
        if buf.len() + available.len() > max_bytes {
            return Err(LineReadError::TooLong);
        }
        let len = available.len();
        buf.extend_from_slice(available);
        reader.consume(len);
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| LineReadError::Io)
}

/// Reads a single RFC 6455 frame whose payload length does not exceed `max_bytes`.
pub(crate) fn read_ws_frame(
    reader: &mut BufReader<TcpStream>,
    max_bytes: usize,
) -> Result<(u8, Vec<u8>), FrameReadError> {
    let mut header = [0u8; 2];
    if let Err(err) = reader.read_exact(&mut header) {
        return match err.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                Err(FrameReadError::Timeout)
            }
            _ => Err(FrameReadError::Io),
        };
    }
    let opcode = header[0] & 0x0F;
    let masked = (header[1] & 0x80) != 0;
    let mut len = u64::from(header[1] & 0x7F);
    if len == 126 {
        let mut ext = [0u8; 2];
        reader
            .read_exact(&mut ext)
            .map_err(|_| FrameReadError::Io)?;
        len = u64::from(u16::from_be_bytes(ext));
    } else if len == 127 {
        let mut ext = [0u8; 8];
        reader
            .read_exact(&mut ext)
            .map_err(|_| FrameReadError::Io)?;
        len = u64::from_be_bytes(ext);
    }
    if len > max_bytes as u64 {
        return Err(FrameReadError::TooLarge);
    }
    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m).map_err(|_| FrameReadError::Io)?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len as usize];
    if len > 0 {
        reader
            .read_exact(&mut payload)
            .map_err(|_| FrameReadError::Io)?;
    }
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Ok((opcode, payload))
}

/// Writes a single FIN RFC 6455 frame, applying `mask` when sending from a client.
pub(crate) fn write_ws_frame(
    stream: &mut TcpStream,
    opcode: u8,
    payload: &[u8],
    mask: Option<[u8; 4]>,
) -> std::io::Result<()> {
    stream.write_all(&[0x80 | (opcode & 0x0F)])?;
    let mask_bit = if mask.is_some() { 0x80u8 } else { 0x00u8 };
    let len = payload.len();
    if len < 126 {
        stream.write_all(&[mask_bit | len as u8])?;
    } else if len <= u16::MAX as usize {
        stream.write_all(&[mask_bit | 126])?;
        stream.write_all(&(len as u16).to_be_bytes())?;
    } else {
        stream.write_all(&[mask_bit | 127])?;
        stream.write_all(&(len as u64).to_be_bytes())?;
    }
    if let Some(m) = mask {
        stream.write_all(&m)?;
        let mut masked_payload = payload.to_vec();
        for (i, b) in masked_payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
        stream.write_all(&masked_payload)?;
    } else {
        stream.write_all(payload)?;
    }
    stream.flush()
}

/// Computes `Sec-WebSocket-Accept` per RFC 6455 §4.2.2.
pub(crate) fn compute_ws_accept(key: &str) -> String {
    let mut input = Vec::with_capacity(key.len() + WS_GUID.len());
    input.extend_from_slice(key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1(&input);
    base64_encode(&digest)
}

/// Pure-Rust SHA-1 digest used for the RFC 6455 handshake.
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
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

/// Standard Base64 encoder (RFC 4648 §4) with `=` padding.
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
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

/// Reads cryptographically random bytes from the OS on Unix, or mixes clock/pid/stack on non-Unix.
pub(crate) fn fill_random_bytes(buf: &mut [u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        let mut urandom =
            std::fs::File::open("/dev/urandom").map_err(|e| format!("open /dev/urandom: {e}"))?;
        urandom
            .read_exact(buf)
            .map_err(|e| format!("read /dev/urandom: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = u128::from(std::process::id());
        let mut counter = 0u64;
        for chunk in buf.chunks_mut(20) {
            let seed = format!("{nanos}:{pid}:{counter}:{:p}", chunk.as_ptr());
            let d = sha1(seed.as_bytes());
            let n = chunk.len();
            chunk.copy_from_slice(&d[..n]);
            counter = counter.wrapping_add(1);
        }
    }
    Ok(())
}
