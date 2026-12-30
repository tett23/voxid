//! Fixed-header little-endian binary IPC framing and hot-path codecs for
//! `engine.sock` (ADR 0166).
//!
//! This module uses only `std` little-endian conversions and never calls
//! `serde_json` on hot frames (`Hello`, `Status`, `LiveCommit`, `Ack`,
//! `RevisionMismatch`).

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use crate::config::{
    EqBandConfig, EqFilterType, HowlingProtectionMode, InputChannelMode, MAX_EQ_BANDS,
};
use crate::mixer::{BusId, GroupId, InputId, SendTap, SoloMode};
use crate::telemetry::{AudioEngineStatus, DeviceLatencyMetrics, IoClockMode};

use super::compiled_graph::{GraphNodeParamKey, ParametricEqSnapshot};
use super::{EngineCommand, EngineError};

/// Fixed 4-byte ASCII magic prefix identifying every voxid binary IPC frame.
pub const IPC_FRAME_MAGIC: [u8; 4] = *b"VXIP";
/// Binary IPC framing version.
pub const IPC_FRAME_VERSION: u16 = 1;
/// Fixed header size in bytes: `[magic: 4B][version: u16][kind: u16][payload_len: u32]`.
pub const IPC_FRAME_HEADER_BYTES: usize = 12;

/// Upper bound on a single IPC frame payload (16 MiB for full config fallback).
pub const MAX_IPC_PAYLOAD_BYTES: u32 = 16 * 1024 * 1024;
/// Upper bound on commands in one `LiveCommit` frame.
pub const MAX_LIVE_COMMANDS: usize = 4096;
/// Upper bound on input or output driver toggles in one `LiveCommit` frame.
pub const MAX_DRIVER_TOGGLES: usize = 1024;

const EQ_BAND_WIRE_BYTES: usize = 15;
const DRIVER_TOGGLE_WIRE_BYTES: usize = 5;
const LIVE_COMMIT_FIXED_BYTES: usize = 20;
const STATUS_FIXED_BYTES: usize = 70;

/// Wire message kind stored in bytes `6..8` of the 12-byte frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum IpcFrameKind {
    // Hot binary request/response frames (zero serde_json)
    HelloReq = 0x0001,
    HelloResp = 0x0002,
    StatusReq = 0x0003,
    StatusResp = 0x0004,
    LiveCommitReq = 0x0005,
    AckResp = 0x0006,
    RevisionMismatchResp = 0x0007,
    StreamHelloResp = 0x0008,

    // Cold/control frames carrying UTF-8 JSON payloads inside the same 12B header
    CommitConfigFullReq = 0x0101,
    GetConfigReq = 0x0102,
    ConfigResp = 0x0103,
    LegacyJsonReq = 0x01F0,
    LegacyJsonResp = 0x01F1,
    ErrorResp = 0x01FF,
}

impl IpcFrameKind {
    /// Parses a raw little-endian `u16` frame kind tag.
    #[must_use]
    pub const fn from_u16(tag: u16) -> Option<Self> {
        match tag {
            0x0001 => Some(Self::HelloReq),
            0x0002 => Some(Self::HelloResp),
            0x0003 => Some(Self::StatusReq),
            0x0004 => Some(Self::StatusResp),
            0x0005 => Some(Self::LiveCommitReq),
            0x0006 => Some(Self::AckResp),
            0x0007 => Some(Self::RevisionMismatchResp),
            0x0008 => Some(Self::StreamHelloResp),
            0x0101 => Some(Self::CommitConfigFullReq),
            0x0102 => Some(Self::GetConfigReq),
            0x0103 => Some(Self::ConfigResp),
            0x01F0 => Some(Self::LegacyJsonReq),
            0x01F1 => Some(Self::LegacyJsonResp),
            0x01FF => Some(Self::ErrorResp),
            _ => None,
        }
    }
}

/// Decoded payload of a `LiveCommitReq` binary frame (ADR 0166).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveCommitPayload {
    pub expected_revision: u64,
    pub commands: Vec<EngineCommand>,
    pub input_driver_toggles: Vec<(u32, bool)>,
    pub output_driver_toggles: Vec<(u32, bool)>,
}

/// Decoded payload of an `AckResp` binary frame (ADR 0166).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckPayload {
    pub config_revision: u64,
}

/// Decoded payload of a `RevisionMismatchResp` binary frame (ADR 0166).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionMismatchPayload {
    pub current_revision: u64,
}

/// Decoded payload of a `HelloResp` binary frame (ADR 0166).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloRespPayload {
    pub protocol_version: u32,
    pub engine_version: String,
    pub shm_protocol_version: u32,
    pub telemetry_shm_name: Option<String>,
    pub config_revision: u64,
}

/// Error returned by raw frame reading/writing, distinguishing I/O disconnects
/// from framing/protocol violations.
#[derive(Debug)]
pub enum FrameIoError {
    /// Clean EOF at byte 0 of a frame header.
    CleanEof,
    /// Underlying I/O failure (including `UnexpectedEof`, `BrokenPipe`, `ConnectionReset`, `TimedOut`).
    Io(io::Error),
    /// Invalid frame header or payload length overflow.
    InvalidFrame(EngineError),
}

/// Text of the [`EngineError::Ipc`] for a peer that did not answer within the timeout. The peer
/// may still carry out the request.
const IPC_TIMEOUT_MESSAGE: &str =
    "timed out waiting for the audio service to answer; it may be busy";

/// Whether `message` reports that the peer did not answer within the timeout.
#[must_use]
pub fn is_ipc_timeout_message(message: &str) -> bool {
    message.contains(IPC_TIMEOUT_MESSAGE)
}

impl From<FrameIoError> for EngineError {
    fn from(err: FrameIoError) -> Self {
        match err {
            // A socket with a timeout reports `WouldBlock` on Unix and `TimedOut` on Windows.
            FrameIoError::Io(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Self::Ipc(IPC_TIMEOUT_MESSAGE.to_string())
            }
            FrameIoError::CleanEof => Self::Ipc("unexpected EOF reading IPC frame".to_string()),
            FrameIoError::Io(e) => Self::Ipc(format!("IPC frame I/O error: {e}")),
            FrameIoError::InvalidFrame(e) => e,
        }
    }
}

/// Encodes a 12-byte little-endian frame header.
pub fn encode_frame_header(
    kind: IpcFrameKind,
    payload_len: u32,
) -> Result<[u8; IPC_FRAME_HEADER_BYTES], EngineError> {
    if payload_len > MAX_IPC_PAYLOAD_BYTES {
        return Err(EngineError::Ipc(format!(
            "IPC payload length {payload_len} exceeds max {MAX_IPC_PAYLOAD_BYTES}"
        )));
    }
    let mut header = [0u8; IPC_FRAME_HEADER_BYTES];
    header[0..4].copy_from_slice(&IPC_FRAME_MAGIC);
    header[4..6].copy_from_slice(&IPC_FRAME_VERSION.to_le_bytes());
    header[6..8].copy_from_slice(&(kind as u16).to_le_bytes());
    header[8..12].copy_from_slice(&payload_len.to_le_bytes());
    Ok(header)
}

/// Validates and decodes a 12-byte little-endian frame header before payload allocation.
pub fn decode_frame_header(
    header: &[u8; IPC_FRAME_HEADER_BYTES],
) -> Result<(IpcFrameKind, u32), EngineError> {
    if header[0..4] != IPC_FRAME_MAGIC {
        return Err(EngineError::Ipc("invalid IPC frame magic".to_string()));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != IPC_FRAME_VERSION {
        return Err(EngineError::Ipc(format!(
            "unsupported IPC frame version {version} (expected {IPC_FRAME_VERSION})"
        )));
    }
    let kind_raw = u16::from_le_bytes([header[6], header[7]]);
    let kind = IpcFrameKind::from_u16(kind_raw)
        .ok_or_else(|| EngineError::Ipc(format!("unknown IPC frame kind 0x{kind_raw:04x}")))?;
    let payload_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if payload_len > MAX_IPC_PAYLOAD_BYTES {
        return Err(EngineError::Ipc(format!(
            "IPC payload length {payload_len} exceeds max {MAX_IPC_PAYLOAD_BYTES}"
        )));
    }
    Ok((kind, payload_len))
}

/// Reads one complete binary frame from `reader`, validating the 12-byte header
/// before allocating the payload buffer.
pub fn read_frame(reader: &mut impl Read) -> Result<(IpcFrameKind, Vec<u8>), FrameIoError> {
    let mut header = [0u8; IPC_FRAME_HEADER_BYTES];
    let mut read_so_far = 0;
    while read_so_far < IPC_FRAME_HEADER_BYTES {
        match reader.read(&mut header[read_so_far..]) {
            Ok(0) => {
                return if read_so_far == 0 {
                    Err(FrameIoError::CleanEof)
                } else {
                    Err(FrameIoError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated IPC frame header",
                    )))
                };
            }
            Ok(n) => read_so_far += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FrameIoError::Io(e)),
        }
    }
    let (kind, payload_len) = decode_frame_header(&header).map_err(FrameIoError::InvalidFrame)?;
    let mut payload = vec![0u8; payload_len as usize];
    if payload_len > 0 {
        reader.read_exact(&mut payload).map_err(FrameIoError::Io)?;
    }
    Ok((kind, payload))
}

/// Writes one binary frame (header + payload) to `writer`, coalescing small frames
/// into a single `write_all` call.
pub fn write_frame(
    writer: &mut impl Write,
    kind: IpcFrameKind,
    payload: &[u8],
) -> Result<(), FrameIoError> {
    let payload_len = u32::try_from(payload.len()).map_err(|_| {
        FrameIoError::InvalidFrame(EngineError::Ipc("IPC payload too large".to_string()))
    })?;
    let header = encode_frame_header(kind, payload_len).map_err(FrameIoError::InvalidFrame)?;

    if payload.len() <= 244 {
        let mut stack_buf = [0u8; 256];
        stack_buf[..IPC_FRAME_HEADER_BYTES].copy_from_slice(&header);
        stack_buf[IPC_FRAME_HEADER_BYTES..IPC_FRAME_HEADER_BYTES + payload.len()]
            .copy_from_slice(payload);
        writer
            .write_all(&stack_buf[..IPC_FRAME_HEADER_BYTES + payload.len()])
            .map_err(FrameIoError::Io)?;
    } else {
        writer.write_all(&header).map_err(FrameIoError::Io)?;
        writer.write_all(payload).map_err(FrameIoError::Io)?;
    }
    writer.flush().map_err(FrameIoError::Io)
}

/// Wraps `kind` and `payload` into a contiguous wire frame byte vector.
pub fn encode_frame(kind: IpcFrameKind, payload: &[u8]) -> Result<Vec<u8>, EngineError> {
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| EngineError::Ipc("IPC payload too large".to_string()))?;
    let header = encode_frame_header(kind, payload_len)?;
    let mut out = Vec::with_capacity(IPC_FRAME_HEADER_BYTES + payload.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(payload);
    Ok(out)
}

/// Encodes `HelloReq` payload (`protocol_version: u32`).
#[must_use]
pub fn encode_hello_req(protocol_version: u32) -> [u8; 4] {
    protocol_version.to_le_bytes()
}

/// Decodes `HelloReq` payload (`protocol_version: u32`).
pub fn decode_hello_req(payload: &[u8]) -> Result<u32, EngineError> {
    if payload.len() != 4 {
        return Err(EngineError::Ipc(format!(
            "invalid HelloReq length: {} (expected 4)",
            payload.len()
        )));
    }
    Ok(u32::from_le_bytes([
        payload[0], payload[1], payload[2], payload[3],
    ]))
}

/// Encodes `HelloResp` payload without `serde_json`.
pub fn encode_hello_resp(payload: &HelloRespPayload) -> Result<Vec<u8>, EngineError> {
    let mut out = Vec::with_capacity(32 + payload.engine_version.len());
    out.extend_from_slice(&payload.protocol_version.to_le_bytes());
    out.extend_from_slice(&payload.shm_protocol_version.to_le_bytes());
    out.extend_from_slice(&payload.config_revision.to_le_bytes());
    push_str(&mut out, &payload.engine_version)?;
    match &payload.telemetry_shm_name {
        None => out.push(0),
        Some(name) => {
            out.push(1);
            push_str(&mut out, name)?;
        }
    }
    Ok(out)
}

/// Decodes `HelloResp` payload without `serde_json`.
pub fn decode_hello_resp(payload: &[u8]) -> Result<HelloRespPayload, EngineError> {
    let mut r = Reader::new(payload);
    let protocol_version = r.read_u32()?;
    let shm_protocol_version = r.read_u32()?;
    let config_revision = r.read_u64()?;
    let engine_version = r.read_string()?;
    let has_shm = r.read_bool()?;
    let telemetry_shm_name = if has_shm {
        Some(r.read_string()?)
    } else {
        None
    };
    r.expect_eof()?;
    Ok(HelloRespPayload {
        protocol_version,
        engine_version,
        shm_protocol_version,
        telemetry_shm_name,
        config_revision,
    })
}

/// Encodes the opt-in stream Hello response without JSON.
#[cfg(any(unix, windows))]
pub(super) fn encode_stream_hello_resp(name: &str, epoch: u64) -> Result<Vec<u8>, EngineError> {
    let mut out = epoch.to_le_bytes().to_vec();
    push_str(&mut out, name)?;
    Ok(out)
}

/// Decodes the mapping identity returned by stream discovery.
#[cfg(any(unix, windows))]
pub(super) fn decode_stream_hello_resp(payload: &[u8]) -> Result<(String, u64), EngineError> {
    let mut reader = Reader::new(payload);
    let epoch = reader.read_u64()?;
    let name = reader.read_string()?;
    reader.expect_eof()?;
    Ok((name, epoch))
}

/// Encodes `AckResp` payload (`config_revision: u64`).
#[must_use]
pub fn encode_ack_payload(payload: AckPayload) -> [u8; 8] {
    payload.config_revision.to_le_bytes()
}

/// Decodes `AckResp` payload (`config_revision: u64`).
pub fn decode_ack_payload(payload: &[u8]) -> Result<AckPayload, EngineError> {
    if payload.len() != 8 {
        return Err(EngineError::Ipc(format!(
            "invalid AckResp length: {} (expected 8)",
            payload.len()
        )));
    }
    let config_revision = u64::from_le_bytes(payload.try_into().expect("checked 8 bytes"));
    Ok(AckPayload { config_revision })
}

/// Encodes a complete `AckResp` frame (20 bytes total).
#[must_use]
pub fn encode_ack_frame(payload: AckPayload) -> [u8; IPC_FRAME_HEADER_BYTES + 8] {
    let header = encode_frame_header(IpcFrameKind::AckResp, 8).expect("8 <= max");
    let mut out = [0u8; IPC_FRAME_HEADER_BYTES + 8];
    out[..IPC_FRAME_HEADER_BYTES].copy_from_slice(&header);
    out[IPC_FRAME_HEADER_BYTES..].copy_from_slice(&encode_ack_payload(payload));
    out
}

/// Encodes `RevisionMismatchResp` payload (`current_revision: u64`).
#[must_use]
pub fn encode_revision_mismatch_payload(payload: RevisionMismatchPayload) -> [u8; 8] {
    payload.current_revision.to_le_bytes()
}

/// Decodes `RevisionMismatchResp` payload (`current_revision: u64`).
pub fn decode_revision_mismatch_payload(
    payload: &[u8],
) -> Result<RevisionMismatchPayload, EngineError> {
    if payload.len() != 8 {
        return Err(EngineError::Ipc(format!(
            "invalid RevisionMismatchResp length: {} (expected 8)",
            payload.len()
        )));
    }
    let current_revision = u64::from_le_bytes(payload.try_into().expect("checked 8 bytes"));
    Ok(RevisionMismatchPayload { current_revision })
}

/// Encodes a complete `RevisionMismatchResp` frame (20 bytes total).
#[must_use]
pub fn encode_revision_mismatch_frame(
    payload: RevisionMismatchPayload,
) -> [u8; IPC_FRAME_HEADER_BYTES + 8] {
    let header = encode_frame_header(IpcFrameKind::RevisionMismatchResp, 8).expect("8 <= max");
    let mut out = [0u8; IPC_FRAME_HEADER_BYTES + 8];
    out[..IPC_FRAME_HEADER_BYTES].copy_from_slice(&header);
    out[IPC_FRAME_HEADER_BYTES..].copy_from_slice(&encode_revision_mismatch_payload(payload));
    out
}

/// Encodes `StatusResp` payload in the exact 70-byte (+ optional path) layout of ADR 0166 §4.
pub fn encode_status_resp(status: &AudioEngineStatus) -> Result<Vec<u8>, EngineError> {
    let extra = status
        .recording_output_path
        .as_ref()
        .map_or(0, |p| 4 + p.len());
    let mut out = Vec::with_capacity(STATUS_FIXED_BYTES + extra);
    out.push(u8::from(status.running));
    out.extend_from_slice(&status.sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&status.block_size_frames.to_le_bytes());
    out.extend_from_slice(&status.estimated_latency_ms.to_le_bytes());
    out.extend_from_slice(&status.latency_metrics.actual_buffer_frames.to_le_bytes());
    out.extend_from_slice(&status.latency_metrics.device_latency_frames.to_le_bytes());
    out.extend_from_slice(&status.latency_metrics.safety_offset_frames.to_le_bytes());
    out.extend_from_slice(&status.latency_metrics.graph_latency_frames.to_le_bytes());
    out.extend_from_slice(
        &status
            .latency_metrics
            .input_device_latency_frames
            .to_le_bytes(),
    );
    out.extend_from_slice(&status.latency_metrics.asrc_buffer_frames.to_le_bytes());
    out.push(encode_clock_mode(status.clock_mode));
    out.push(encode_howling_mode(status.howling_mode));
    out.push(u8::from(status.howling_tripped));
    out.extend_from_slice(&status.current_attenuation_db.to_le_bytes());
    out.push(u8::from(status.recording_active));
    out.extend_from_slice(&status.recording_elapsed_ms.to_le_bytes());
    out.extend_from_slice(&status.recording_dropped_frames.to_le_bytes());
    out.extend_from_slice(&status.config_revision.to_le_bytes());
    match &status.recording_output_path {
        None => out.push(0),
        Some(path) => {
            out.push(1);
            push_str(&mut out, path)?;
        }
    }
    Ok(out)
}

/// Extends the ADR 0166 layout with recording session data for a client that requested it.
pub(crate) fn encode_recording_status_resp(
    status: &AudioEngineStatus,
) -> Result<Vec<u8>, EngineError> {
    let mut out = encode_status_resp(status)?;
    if status.recording_start_path.is_some() || status.recording_error.is_some() {
        for value in [&status.recording_start_path, &status.recording_error] {
            out.push(u8::from(value.is_some()));
            if let Some(value) = value {
                push_str(&mut out, value)?;
            }
        }
    }
    Ok(out)
}

/// Decodes both the ADR 0166 layout and the opt-in root ADR 0270 recording extension.
pub fn decode_status_resp(payload: &[u8]) -> Result<AudioEngineStatus, EngineError> {
    let mut r = Reader::new(payload);
    let running = r.read_bool()?;
    let sample_rate_hz = r.read_u32()?;
    let block_size_frames = r.read_u32()?;
    let estimated_latency_ms = r.read_f32()?;
    let latency_metrics = DeviceLatencyMetrics {
        actual_buffer_frames: r.read_u32()?,
        device_latency_frames: r.read_u32()?,
        safety_offset_frames: r.read_u32()?,
        graph_latency_frames: r.read_u32()?,
        input_device_latency_frames: r.read_u32()?,
        asrc_buffer_frames: r.read_u32()?,
    };
    let clock_mode = decode_clock_mode(r.read_u8()?)?;
    let howling_mode = decode_howling_mode(r.read_u8()?)?;
    let howling_tripped = r.read_bool()?;
    let current_attenuation_db = r.read_f32()?;
    let recording_active = r.read_bool()?;
    let recording_elapsed_ms = r.read_u64()?;
    let recording_dropped_frames = r.read_u64()?;
    let config_revision = r.read_u64()?;
    let has_path = r.read_bool()?;
    let recording_output_path = if has_path {
        Some(r.read_string()?)
    } else {
        None
    };
    let read_optional_string = |r: &mut Reader<'_>| {
        if r.read_bool()? {
            r.read_string().map(Some)
        } else {
            Ok(None)
        }
    };
    let (recording_start_path, recording_error) = if r.pos == r.buf.len() {
        (None, None)
    } else {
        (read_optional_string(&mut r)?, read_optional_string(&mut r)?)
    };
    r.expect_eof()?;
    Ok(AudioEngineStatus {
        running,
        sample_rate_hz,
        block_size_frames,
        estimated_latency_ms,
        latency_metrics,
        clock_mode,
        howling_mode,
        howling_tripped,
        current_attenuation_db,
        recording_active,
        recording_elapsed_ms,
        recording_dropped_frames,
        recording_output_path,
        recording_start_path,
        recording_error,
        config_revision,
    })
}

/// Encodes a complete `StatusResp` frame (82 bytes when `recording_output_path` is `None`).
pub fn encode_status_frame(status: &AudioEngineStatus) -> Result<Vec<u8>, EngineError> {
    let payload = encode_status_resp(status)?;
    encode_frame(IpcFrameKind::StatusResp, &payload)
}

/// Returns `true` when `cmd` is one of the 31 binary-encodable live commands (ADR 0166 §3).
#[must_use]
pub const fn is_live_commit_encodable(cmd: &EngineCommand) -> bool {
    matches!(
        cmd,
        EngineCommand::SetHowlingProtectionMode(_)
            | EngineCommand::SetMasterEq { .. }
            | EngineCommand::SetInputEnabled { .. }
            | EngineCommand::SetInputGainDb { .. }
            | EngineCommand::SetInputPan { .. }
            | EngineCommand::SetInputMute { .. }
            | EngineCommand::SetInputSolo { .. }
            | EngineCommand::SetInputPhaseInvert { .. }
            | EngineCommand::SetInputDelayMs { .. }
            | EngineCommand::SetInputBypass { .. }
            | EngineCommand::SetInputChannelMode { .. }
            | EngineCommand::SetInputEq { .. }
            | EngineCommand::SetBusGainDb { .. }
            | EngineCommand::SetBusMute { .. }
            | EngineCommand::SetBusMonitor { .. }
            | EngineCommand::SetBusEq { .. }
            | EngineCommand::SetGroupEnabled { .. }
            | EngineCommand::SetGroupMute { .. }
            | EngineCommand::SetGroupSolo { .. }
            | EngineCommand::SetGroupMonitor { .. }
            | EngineCommand::SetGroupGainDb { .. }
            | EngineCommand::SetSend { .. }
            | EngineCommand::SetDuckingRuleEnabled { .. }
            | EngineCommand::SetGraphNodeEnabled { .. }
            | EngineCommand::SetGraphNodeBypass { .. }
            | EngineCommand::SetGraphNodeGainPan { .. }
            | EngineCommand::SetGraphNodeDelayMs { .. }
            | EngineCommand::SetGraphNodeParam { .. }
            | EngineCommand::SetNodeGroupEnabled { .. }
            | EngineCommand::SetNodeGroupBypass { .. }
            | EngineCommand::BgmSetFade { .. }
    )
}

/// Encodes a `LiveCommitPayload` into compact little-endian bytes.
pub fn encode_live_commit_payload(payload: &LiveCommitPayload) -> Result<Vec<u8>, EngineError> {
    if payload.commands.len() > MAX_LIVE_COMMANDS {
        return Err(EngineError::Ipc(format!(
            "live commit command count {} exceeds max {MAX_LIVE_COMMANDS}",
            payload.commands.len()
        )));
    }
    if payload.input_driver_toggles.len() > MAX_DRIVER_TOGGLES {
        return Err(EngineError::Ipc(format!(
            "input driver toggle count {} exceeds max {MAX_DRIVER_TOGGLES}",
            payload.input_driver_toggles.len()
        )));
    }
    if payload.output_driver_toggles.len() > MAX_DRIVER_TOGGLES {
        return Err(EngineError::Ipc(format!(
            "output driver toggle count {} exceeds max {MAX_DRIVER_TOGGLES}",
            payload.output_driver_toggles.len()
        )));
    }

    let est = LIVE_COMMIT_FIXED_BYTES
        + payload.commands.len() * 9
        + (payload.input_driver_toggles.len() + payload.output_driver_toggles.len())
            * DRIVER_TOGGLE_WIRE_BYTES;
    let mut out = Vec::with_capacity(est);
    out.extend_from_slice(&payload.expected_revision.to_le_bytes());
    out.extend_from_slice(&(payload.commands.len() as u32).to_le_bytes());
    out.extend_from_slice(&(payload.input_driver_toggles.len() as u32).to_le_bytes());
    out.extend_from_slice(&(payload.output_driver_toggles.len() as u32).to_le_bytes());

    for cmd in &payload.commands {
        encode_engine_command_into(cmd, &mut out)?;
    }
    for &(idx, enabled) in &payload.input_driver_toggles {
        out.extend_from_slice(&idx.to_le_bytes());
        out.push(u8::from(enabled));
    }
    for &(idx, enabled) in &payload.output_driver_toggles {
        out.extend_from_slice(&idx.to_le_bytes());
        out.push(u8::from(enabled));
    }
    Ok(out)
}

/// Decodes a `LiveCommitPayload`, enforcing `MAX_LIVE_COMMANDS` and
/// `MAX_DRIVER_TOGGLES` before allocating vectors.
pub fn decode_live_commit_payload(payload: &[u8]) -> Result<LiveCommitPayload, EngineError> {
    let mut r = Reader::new(payload);
    let expected_revision = r.read_u64()?;
    let command_count = r.read_u32()? as usize;
    let input_toggle_count = r.read_u32()? as usize;
    let output_toggle_count = r.read_u32()? as usize;

    if command_count > MAX_LIVE_COMMANDS {
        return Err(EngineError::Ipc(format!(
            "live commit command count {command_count} exceeds max {MAX_LIVE_COMMANDS}"
        )));
    }
    if input_toggle_count > MAX_DRIVER_TOGGLES {
        return Err(EngineError::Ipc(format!(
            "input driver toggle count {input_toggle_count} exceeds max {MAX_DRIVER_TOGGLES}"
        )));
    }
    if output_toggle_count > MAX_DRIVER_TOGGLES {
        return Err(EngineError::Ipc(format!(
            "output driver toggle count {output_toggle_count} exceeds max {MAX_DRIVER_TOGGLES}"
        )));
    }

    let min_toggle_bytes = (input_toggle_count + output_toggle_count)
        .checked_mul(DRIVER_TOGGLE_WIRE_BYTES)
        .ok_or_else(|| EngineError::Ipc("toggle byte count overflow".to_string()))?;
    if r.remaining() < min_toggle_bytes.saturating_add(command_count) {
        return Err(EngineError::Ipc("truncated LiveCommit payload".to_string()));
    }

    let mut commands = Vec::with_capacity(command_count);
    for _ in 0..command_count {
        commands.push(decode_engine_command_from(&mut r)?);
    }

    let mut input_driver_toggles = Vec::with_capacity(input_toggle_count);
    for _ in 0..input_toggle_count {
        input_driver_toggles.push((r.read_u32()?, r.read_bool()?));
    }

    let mut output_driver_toggles = Vec::with_capacity(output_toggle_count);
    for _ in 0..output_toggle_count {
        output_driver_toggles.push((r.read_u32()?, r.read_bool()?));
    }

    r.expect_eof()?;
    Ok(LiveCommitPayload {
        expected_revision,
        commands,
        input_driver_toggles,
        output_driver_toggles,
    })
}

/// Encodes a complete `LiveCommitReq` frame (41 bytes for a single `SetInputGainDb`).
pub fn encode_live_commit_frame(payload: &LiveCommitPayload) -> Result<Vec<u8>, EngineError> {
    let body = encode_live_commit_payload(payload)?;
    encode_frame(IpcFrameKind::LiveCommitReq, &body)
}

/// Encodes a single supported [`EngineCommand`] into its tag-prefixed binary representation.
pub fn encode_engine_command(cmd: &EngineCommand) -> Result<Vec<u8>, EngineError> {
    let mut out = Vec::with_capacity(16);
    encode_engine_command_into(cmd, &mut out)?;
    Ok(out)
}

/// Decodes a single tag-prefixed [`EngineCommand`], rejecting trailing bytes.
pub fn decode_engine_command(bytes: &[u8]) -> Result<EngineCommand, EngineError> {
    let mut r = Reader::new(bytes);
    let cmd = decode_engine_command_from(&mut r)?;
    r.expect_eof()?;
    Ok(cmd)
}

fn encode_engine_command_into(cmd: &EngineCommand, out: &mut Vec<u8>) -> Result<(), EngineError> {
    match cmd {
        EngineCommand::SetHowlingProtectionMode(mode) => {
            out.push(0x01);
            out.push(encode_howling_mode(*mode));
        }
        EngineCommand::SetMasterEq { eq } => {
            out.push(0x02);
            encode_eq_snapshot(eq, out)?;
        }
        EngineCommand::SetInputEnabled { id, enabled } => {
            out.push(0x03);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*enabled));
        }
        EngineCommand::SetInputGainDb { id, gain_db } => {
            out.push(0x04);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.extend_from_slice(&gain_db.to_le_bytes());
        }
        EngineCommand::SetInputPan { id, pan } => {
            out.push(0x05);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.extend_from_slice(&pan.to_le_bytes());
        }
        EngineCommand::SetInputMute { id, muted } => {
            out.push(0x06);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*muted));
        }
        EngineCommand::SetInputSolo { id, solo } => {
            out.push(0x07);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(encode_solo_mode(*solo));
        }
        EngineCommand::SetInputPhaseInvert { id, phase_invert } => {
            out.push(0x08);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*phase_invert));
        }
        EngineCommand::SetInputDelayMs { id, delay_ms } => {
            out.push(0x09);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.extend_from_slice(&delay_ms.to_le_bytes());
        }
        EngineCommand::SetInputBypass { id, bypass } => {
            out.push(0x0A);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*bypass));
        }
        EngineCommand::SetInputChannelMode { id, channel_mode } => {
            out.push(0x0B);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(encode_input_channel_mode(*channel_mode));
        }
        EngineCommand::SetInputEq { id, eq } => {
            out.push(0x0C);
            out.extend_from_slice(&id.0.to_le_bytes());
            encode_eq_snapshot(eq, out)?;
        }
        EngineCommand::SetBusGainDb { id, gain_db } => {
            out.push(0x0D);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.extend_from_slice(&gain_db.to_le_bytes());
        }
        EngineCommand::SetBusMute { id, muted } => {
            out.push(0x0E);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*muted));
        }
        EngineCommand::SetBusMonitor { id, monitor } => {
            out.push(0x0F);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*monitor));
        }
        EngineCommand::SetBusEq { id, eq } => {
            out.push(0x10);
            out.extend_from_slice(&id.0.to_le_bytes());
            encode_eq_snapshot(eq, out)?;
        }
        EngineCommand::SetGroupEnabled { id, enabled } => {
            out.push(0x11);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*enabled));
        }
        EngineCommand::SetGroupMute { id, muted } => {
            out.push(0x12);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*muted));
        }
        EngineCommand::SetGroupSolo { id, solo } => {
            out.push(0x13);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*solo));
        }
        EngineCommand::SetGroupMonitor { id, monitor } => {
            out.push(0x14);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.push(u8::from(*monitor));
        }
        EngineCommand::SetGroupGainDb { id, gain_db } => {
            out.push(0x15);
            out.extend_from_slice(&id.0.to_le_bytes());
            out.extend_from_slice(&gain_db.to_le_bytes());
        }
        EngineCommand::SetSend {
            input_id,
            bus_id,
            level_db,
            tap,
            enabled,
        } => {
            out.push(0x16);
            out.extend_from_slice(&input_id.0.to_le_bytes());
            out.extend_from_slice(&bus_id.0.to_le_bytes());
            out.extend_from_slice(&level_db.to_le_bytes());
            out.push(encode_send_tap(*tap));
            out.push(u8::from(*enabled));
        }
        EngineCommand::SetDuckingRuleEnabled { index, enabled } => {
            out.push(0x17);
            out.extend_from_slice(
                &u32::try_from(*index)
                    .map_err(|_| EngineError::Ipc("ducking rule index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.push(u8::from(*enabled));
        }
        EngineCommand::SetGraphNodeEnabled {
            node_index,
            enabled,
        } => {
            out.push(0x18);
            out.extend_from_slice(
                &u32::try_from(*node_index)
                    .map_err(|_| EngineError::Ipc("graph node index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.push(u8::from(*enabled));
        }
        EngineCommand::SetGraphNodeBypass { node_index, bypass } => {
            out.push(0x19);
            out.extend_from_slice(
                &u32::try_from(*node_index)
                    .map_err(|_| EngineError::Ipc("graph node index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.push(u8::from(*bypass));
        }
        EngineCommand::SetGraphNodeGainPan {
            node_index,
            gain_db,
            pan,
        } => {
            out.push(0x1A);
            out.extend_from_slice(
                &u32::try_from(*node_index)
                    .map_err(|_| EngineError::Ipc("graph node index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.extend_from_slice(&gain_db.to_le_bytes());
            out.extend_from_slice(&pan.to_le_bytes());
        }
        EngineCommand::SetGraphNodeDelayMs {
            node_index,
            delay_ms,
        } => {
            out.push(0x1B);
            out.extend_from_slice(
                &u32::try_from(*node_index)
                    .map_err(|_| EngineError::Ipc("graph node index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.extend_from_slice(&delay_ms.to_le_bytes());
        }
        EngineCommand::SetGraphNodeParam {
            node_index,
            key,
            value,
        } => {
            out.push(0x1C);
            out.extend_from_slice(
                &u32::try_from(*node_index)
                    .map_err(|_| EngineError::Ipc("graph node index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.push(encode_graph_node_param_key(*key));
            out.extend_from_slice(&value.to_le_bytes());
        }
        EngineCommand::SetNodeGroupEnabled {
            group_index,
            enabled,
        } => {
            out.push(0x1D);
            out.extend_from_slice(
                &u32::try_from(*group_index)
                    .map_err(|_| EngineError::Ipc("node group index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.push(u8::from(*enabled));
        }
        EngineCommand::SetNodeGroupBypass {
            group_index,
            bypass,
        } => {
            out.push(0x1E);
            out.extend_from_slice(
                &u32::try_from(*group_index)
                    .map_err(|_| EngineError::Ipc("node group index exceeds u32".to_string()))?
                    .to_le_bytes(),
            );
            out.push(u8::from(*bypass));
        }
        EngineCommand::BgmSetFade { fade_seconds } => {
            out.push(0x1F);
            out.extend_from_slice(&fade_seconds.to_le_bytes());
        }
        _ => {
            return Err(EngineError::Ipc(
                "EngineCommand variant is not supported by binary LiveCommit encoding".to_string(),
            ));
        }
    }
    Ok(())
}

fn decode_engine_command_from(r: &mut Reader<'_>) -> Result<EngineCommand, EngineError> {
    let tag = r.read_u8()?;
    match tag {
        0x01 => Ok(EngineCommand::SetHowlingProtectionMode(
            decode_howling_mode(r.read_u8()?)?,
        )),
        0x02 => Ok(EngineCommand::SetMasterEq {
            eq: decode_eq_snapshot(r)?,
        }),
        0x03 => Ok(EngineCommand::SetInputEnabled {
            id: InputId(r.read_u32()?),
            enabled: r.read_bool()?,
        }),
        0x04 => Ok(EngineCommand::SetInputGainDb {
            id: InputId(r.read_u32()?),
            gain_db: r.read_f32()?,
        }),
        0x05 => Ok(EngineCommand::SetInputPan {
            id: InputId(r.read_u32()?),
            pan: r.read_f32()?,
        }),
        0x06 => Ok(EngineCommand::SetInputMute {
            id: InputId(r.read_u32()?),
            muted: r.read_bool()?,
        }),
        0x07 => Ok(EngineCommand::SetInputSolo {
            id: InputId(r.read_u32()?),
            solo: decode_solo_mode(r.read_u8()?)?,
        }),
        0x08 => Ok(EngineCommand::SetInputPhaseInvert {
            id: InputId(r.read_u32()?),
            phase_invert: r.read_bool()?,
        }),
        0x09 => Ok(EngineCommand::SetInputDelayMs {
            id: InputId(r.read_u32()?),
            delay_ms: r.read_f32()?,
        }),
        0x0A => Ok(EngineCommand::SetInputBypass {
            id: InputId(r.read_u32()?),
            bypass: r.read_bool()?,
        }),
        0x0B => Ok(EngineCommand::SetInputChannelMode {
            id: InputId(r.read_u32()?),
            channel_mode: decode_input_channel_mode(r.read_u8()?)?,
        }),
        0x0C => Ok(EngineCommand::SetInputEq {
            id: InputId(r.read_u32()?),
            eq: decode_eq_snapshot(r)?,
        }),
        0x0D => Ok(EngineCommand::SetBusGainDb {
            id: BusId(r.read_u32()?),
            gain_db: r.read_f32()?,
        }),
        0x0E => Ok(EngineCommand::SetBusMute {
            id: BusId(r.read_u32()?),
            muted: r.read_bool()?,
        }),
        0x0F => Ok(EngineCommand::SetBusMonitor {
            id: BusId(r.read_u32()?),
            monitor: r.read_bool()?,
        }),
        0x10 => Ok(EngineCommand::SetBusEq {
            id: BusId(r.read_u32()?),
            eq: decode_eq_snapshot(r)?,
        }),
        0x11 => Ok(EngineCommand::SetGroupEnabled {
            id: GroupId(r.read_u32()?),
            enabled: r.read_bool()?,
        }),
        0x12 => Ok(EngineCommand::SetGroupMute {
            id: GroupId(r.read_u32()?),
            muted: r.read_bool()?,
        }),
        0x13 => Ok(EngineCommand::SetGroupSolo {
            id: GroupId(r.read_u32()?),
            solo: r.read_bool()?,
        }),
        0x14 => Ok(EngineCommand::SetGroupMonitor {
            id: GroupId(r.read_u32()?),
            monitor: r.read_bool()?,
        }),
        0x15 => Ok(EngineCommand::SetGroupGainDb {
            id: GroupId(r.read_u32()?),
            gain_db: r.read_f32()?,
        }),
        0x16 => Ok(EngineCommand::SetSend {
            input_id: InputId(r.read_u32()?),
            bus_id: BusId(r.read_u32()?),
            level_db: r.read_f32()?,
            tap: decode_send_tap(r.read_u8()?)?,
            enabled: r.read_bool()?,
        }),
        0x17 => Ok(EngineCommand::SetDuckingRuleEnabled {
            index: r.read_u32()? as usize,
            enabled: r.read_bool()?,
        }),
        0x18 => Ok(EngineCommand::SetGraphNodeEnabled {
            node_index: r.read_u32()? as usize,
            enabled: r.read_bool()?,
        }),
        0x19 => Ok(EngineCommand::SetGraphNodeBypass {
            node_index: r.read_u32()? as usize,
            bypass: r.read_bool()?,
        }),
        0x1A => Ok(EngineCommand::SetGraphNodeGainPan {
            node_index: r.read_u32()? as usize,
            gain_db: r.read_f32()?,
            pan: r.read_f32()?,
        }),
        0x1B => Ok(EngineCommand::SetGraphNodeDelayMs {
            node_index: r.read_u32()? as usize,
            delay_ms: r.read_f32()?,
        }),
        0x1C => Ok(EngineCommand::SetGraphNodeParam {
            node_index: r.read_u32()? as usize,
            key: decode_graph_node_param_key(r.read_u8()?)?,
            value: r.read_f32()?,
        }),
        0x1D => Ok(EngineCommand::SetNodeGroupEnabled {
            group_index: r.read_u32()? as usize,
            enabled: r.read_bool()?,
        }),
        0x1E => Ok(EngineCommand::SetNodeGroupBypass {
            group_index: r.read_u32()? as usize,
            bypass: r.read_bool()?,
        }),
        0x1F => Ok(EngineCommand::BgmSetFade {
            fade_seconds: r.read_f32()?,
        }),
        other => Err(EngineError::Ipc(format!(
            "unknown live command tag 0x{other:02x}"
        ))),
    }
}

fn encode_eq_snapshot(eq: &ParametricEqSnapshot, out: &mut Vec<u8>) -> Result<(), EngineError> {
    let band_count = usize::from(eq.band_count);
    if band_count > MAX_EQ_BANDS {
        return Err(EngineError::Ipc(format!(
            "EQ band_count {band_count} exceeds max {MAX_EQ_BANDS}"
        )));
    }
    out.push(u8::from(eq.bypass));
    out.push(eq.band_count);
    for band in &eq.bands[..band_count] {
        out.push(u8::from(band.enabled));
        out.push(encode_eq_filter_type(band.filter_type));
        out.extend_from_slice(&band.freq_hz.to_le_bytes());
        out.extend_from_slice(&band.gain_db.to_le_bytes());
        out.extend_from_slice(&band.q.to_le_bytes());
        out.push(band.slope_db_oct);
    }
    Ok(())
}

fn decode_eq_snapshot(r: &mut Reader<'_>) -> Result<ParametricEqSnapshot, EngineError> {
    let bypass = r.read_bool()?;
    let band_count = r.read_u8()?;
    let count = usize::from(band_count);
    if count > MAX_EQ_BANDS {
        return Err(EngineError::Ipc(format!(
            "EQ band_count {count} exceeds max {MAX_EQ_BANDS}"
        )));
    }
    if r.remaining() < count * EQ_BAND_WIRE_BYTES {
        return Err(EngineError::Ipc("truncated EQ bands payload".to_string()));
    }
    let mut bands = [EqBandConfig::default(); MAX_EQ_BANDS];
    for band in &mut bands[..count] {
        *band = EqBandConfig {
            enabled: r.read_bool()?,
            filter_type: decode_eq_filter_type(r.read_u8()?)?,
            freq_hz: r.read_f32()?,
            gain_db: r.read_f32()?,
            q: r.read_f32()?,
            slope_db_oct: r.read_u8()?,
        };
    }
    Ok(ParametricEqSnapshot {
        bypass,
        band_count,
        bands,
    })
}

const fn encode_howling_mode(mode: HowlingProtectionMode) -> u8 {
    mode.to_u8()
}

fn decode_howling_mode(v: u8) -> Result<HowlingProtectionMode, EngineError> {
    match v {
        0 => Ok(HowlingProtectionMode::AutoAttenuate),
        1 => Ok(HowlingProtectionMode::AutoDisable),
        2 => Ok(HowlingProtectionMode::Off),
        other => Err(EngineError::Ipc(format!(
            "invalid HowlingProtectionMode tag {other}"
        ))),
    }
}

const fn encode_clock_mode(mode: IoClockMode) -> u8 {
    match mode {
        IoClockMode::FullDuplexCallback => 0,
        IoClockMode::OutputCallbackDirect => 1,
        IoClockMode::TimerFallback => 2,
    }
}

fn decode_clock_mode(v: u8) -> Result<IoClockMode, EngineError> {
    match v {
        0 => Ok(IoClockMode::FullDuplexCallback),
        1 => Ok(IoClockMode::OutputCallbackDirect),
        2 => Ok(IoClockMode::TimerFallback),
        other => Err(EngineError::Ipc(format!("invalid IoClockMode tag {other}"))),
    }
}

const fn encode_solo_mode(mode: SoloMode) -> u8 {
    match mode {
        SoloMode::Off => 0,
        SoloMode::Pfl => 1,
        SoloMode::Afl => 2,
    }
}

fn decode_solo_mode(v: u8) -> Result<SoloMode, EngineError> {
    match v {
        0 => Ok(SoloMode::Off),
        1 => Ok(SoloMode::Pfl),
        2 => Ok(SoloMode::Afl),
        other => Err(EngineError::Ipc(format!("invalid SoloMode tag {other}"))),
    }
}

const fn encode_send_tap(tap: SendTap) -> u8 {
    match tap {
        SendTap::PreFader => 0,
        SendTap::PostFader => 1,
    }
}

fn decode_send_tap(v: u8) -> Result<SendTap, EngineError> {
    match v {
        0 => Ok(SendTap::PreFader),
        1 => Ok(SendTap::PostFader),
        other => Err(EngineError::Ipc(format!("invalid SendTap tag {other}"))),
    }
}

const fn encode_input_channel_mode(mode: InputChannelMode) -> u8 {
    match mode {
        InputChannelMode::Stereo => 0,
        InputChannelMode::MonoL => 1,
        InputChannelMode::MonoR => 2,
        InputChannelMode::MonoSum => 3,
    }
}

fn decode_input_channel_mode(v: u8) -> Result<InputChannelMode, EngineError> {
    match v {
        0 => Ok(InputChannelMode::Stereo),
        1 => Ok(InputChannelMode::MonoL),
        2 => Ok(InputChannelMode::MonoR),
        3 => Ok(InputChannelMode::MonoSum),
        other => Err(EngineError::Ipc(format!(
            "invalid InputChannelMode tag {other}"
        ))),
    }
}

const fn encode_eq_filter_type(ft: EqFilterType) -> u8 {
    match ft {
        EqFilterType::LowShelf => 0,
        EqFilterType::Peaking => 1,
        EqFilterType::HighShelf => 2,
        EqFilterType::LowPass => 3,
        EqFilterType::HighPass => 4,
    }
}

fn decode_eq_filter_type(v: u8) -> Result<EqFilterType, EngineError> {
    match v {
        0 => Ok(EqFilterType::LowShelf),
        1 => Ok(EqFilterType::Peaking),
        2 => Ok(EqFilterType::HighShelf),
        3 => Ok(EqFilterType::LowPass),
        4 => Ok(EqFilterType::HighPass),
        other => Err(EngineError::Ipc(format!(
            "invalid EqFilterType tag {other}"
        ))),
    }
}

const fn encode_graph_node_param_key(key: GraphNodeParamKey) -> u8 {
    match key {
        GraphNodeParamKey::GainDb => 0,
        GraphNodeParamKey::Pan => 1,
        GraphNodeParamKey::DelayMs => 2,
        GraphNodeParamKey::ThresholdDb => 3,
        GraphNodeParamKey::Ratio => 4,
        GraphNodeParamKey::AttackMs => 5,
        GraphNodeParamKey::ReleaseMs => 6,
        GraphNodeParamKey::MakeupDb => 7,
        GraphNodeParamKey::CeilingDb => 8,
        GraphNodeParamKey::LowGainDb => 9,
        GraphNodeParamKey::MidGainDb => 10,
        GraphNodeParamKey::HighGainDb => 11,
        GraphNodeParamKey::Strength => 12,
        GraphNodeParamKey::PitchSemitones => 13,
        GraphNodeParamKey::FormantShiftSt => 14,
        GraphNodeParamKey::StereoWidthPct => 15,
        GraphNodeParamKey::MixPct => 16,
        GraphNodeParamKey::BreathinessPct => 17,
        GraphNodeParamKey::SpectralTiltDb => 18,
        GraphNodeParamKey::VoiceTuningMode => 19,
        GraphNodeParamKey::LatencyMode => 20,
        GraphNodeParamKey::TargetF0Hz => 21,
        GraphNodeParamKey::BaselineF0Hz => 22,
        GraphNodeParamKey::AzimuthDeg => 23,
        GraphNodeParamKey::ElevationDeg => 24,
        GraphNodeParamKey::DistanceM => 25,
        GraphNodeParamKey::ReferenceYawDeg => 26,
        GraphNodeParamKey::BinauralMode => 27,
        GraphNodeParamKey::RoomSize => 28,
        GraphNodeParamKey::Damping => 29,
        GraphNodeParamKey::PreDelayMs => 30,
        GraphNodeParamKey::LowCutHz => 31,
        GraphNodeParamKey::StereoWidth => 32,
        GraphNodeParamKey::VoiceIsolationPreset => 33,
        GraphNodeParamKey::NsEnabled => 34,
        GraphNodeParamKey::NsStrength => 35,
        GraphNodeParamKey::AecEnabled => 36,
        GraphNodeParamKey::AecStrength => 37,
        GraphNodeParamKey::AecDelayMs => 38,
        GraphNodeParamKey::ResidualEchoSuppression => 39,
        GraphNodeParamKey::VoiceGateThresholdDb => 40,
    }
}

fn decode_graph_node_param_key(v: u8) -> Result<GraphNodeParamKey, EngineError> {
    match v {
        0 => Ok(GraphNodeParamKey::GainDb),
        1 => Ok(GraphNodeParamKey::Pan),
        2 => Ok(GraphNodeParamKey::DelayMs),
        3 => Ok(GraphNodeParamKey::ThresholdDb),
        4 => Ok(GraphNodeParamKey::Ratio),
        5 => Ok(GraphNodeParamKey::AttackMs),
        6 => Ok(GraphNodeParamKey::ReleaseMs),
        7 => Ok(GraphNodeParamKey::MakeupDb),
        8 => Ok(GraphNodeParamKey::CeilingDb),
        9 => Ok(GraphNodeParamKey::LowGainDb),
        10 => Ok(GraphNodeParamKey::MidGainDb),
        11 => Ok(GraphNodeParamKey::HighGainDb),
        12 => Ok(GraphNodeParamKey::Strength),
        13 => Ok(GraphNodeParamKey::PitchSemitones),
        14 => Ok(GraphNodeParamKey::FormantShiftSt),
        15 => Ok(GraphNodeParamKey::StereoWidthPct),
        16 => Ok(GraphNodeParamKey::MixPct),
        17 => Ok(GraphNodeParamKey::BreathinessPct),
        18 => Ok(GraphNodeParamKey::SpectralTiltDb),
        19 => Ok(GraphNodeParamKey::VoiceTuningMode),
        20 => Ok(GraphNodeParamKey::LatencyMode),
        21 => Ok(GraphNodeParamKey::TargetF0Hz),
        22 => Ok(GraphNodeParamKey::BaselineF0Hz),
        23 => Ok(GraphNodeParamKey::AzimuthDeg),
        24 => Ok(GraphNodeParamKey::ElevationDeg),
        25 => Ok(GraphNodeParamKey::DistanceM),
        26 => Ok(GraphNodeParamKey::ReferenceYawDeg),
        27 => Ok(GraphNodeParamKey::BinauralMode),
        28 => Ok(GraphNodeParamKey::RoomSize),
        29 => Ok(GraphNodeParamKey::Damping),
        30 => Ok(GraphNodeParamKey::PreDelayMs),
        31 => Ok(GraphNodeParamKey::LowCutHz),
        32 => Ok(GraphNodeParamKey::StereoWidth),
        33 => Ok(GraphNodeParamKey::VoiceIsolationPreset),
        34 => Ok(GraphNodeParamKey::NsEnabled),
        35 => Ok(GraphNodeParamKey::NsStrength),
        36 => Ok(GraphNodeParamKey::AecEnabled),
        37 => Ok(GraphNodeParamKey::AecStrength),
        38 => Ok(GraphNodeParamKey::AecDelayMs),
        39 => Ok(GraphNodeParamKey::ResidualEchoSuppression),
        40 => Ok(GraphNodeParamKey::VoiceGateThresholdDb),
        other => Err(EngineError::Ipc(format!(
            "invalid GraphNodeParamKey tag {other}"
        ))),
    }
}

fn push_str(out: &mut Vec<u8>, s: &str) -> Result<(), EngineError> {
    let len = u32::try_from(s.len())
        .map_err(|_| EngineError::Ipc("IPC string length exceeds u32".to_string()))?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], EngineError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| EngineError::Ipc("IPC payload offset overflow".to_string()))?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| EngineError::Ipc("truncated IPC payload".to_string()))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, EngineError> {
        Ok(self.take(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, EngineError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(EngineError::Ipc(format!("invalid boolean byte {other}"))),
        }
    }

    fn read_u32(&mut self) -> Result<u32, EngineError> {
        let b: [u8; 4] = self.take(4)?.try_into().expect("checked 4 bytes");
        Ok(u32::from_le_bytes(b))
    }

    fn read_u64(&mut self) -> Result<u64, EngineError> {
        let b: [u8; 8] = self.take(8)?.try_into().expect("checked 8 bytes");
        Ok(u64::from_le_bytes(b))
    }

    fn read_f32(&mut self) -> Result<f32, EngineError> {
        let b: [u8; 4] = self.take(4)?.try_into().expect("checked 4 bytes");
        Ok(f32::from_le_bytes(b))
    }

    fn read_string(&mut self) -> Result<String, EngineError> {
        let len = self.read_u32()? as usize;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_string)
            .map_err(|e| EngineError::Ipc(format!("invalid UTF-8 string in IPC frame: {e}")))
    }

    fn expect_eof(&self) -> Result<(), EngineError> {
        if self.pos == self.buf.len() {
            Ok(())
        } else {
            Err(EngineError::Ipc(format!(
                "unexpected trailing bytes in IPC frame: {}",
                self.buf.len() - self.pos
            )))
        }
    }
}
