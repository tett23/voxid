//! Pure-Rust OBS WebSocket v5 client for scene-triggered preset switching (ADR 0161).
//!
//! Runs on a dedicated non-real-time thread (`voxid-obs-ws`) and forwards inbound events
//! over a bounded non-blocking channel so network I/O never blocks UI or audio threads.

use std::io::{BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{
    ConfigProfile, MAX_OBS_FRAME_BYTES, MixerSnapshot, ObsDisconnectPolicy, ObsSceneBinding,
    ObsWebSocketConfig, VoiceProfileConfig, VoxidConfig, merge_config_profile, parse_obs_ws_url,
    validate_obs_websocket_config,
};
use crate::edit;

use super::EngineError;
use super::ws_common::{
    FrameReadError, LineReadError, base64_encode, compute_ws_accept, fill_random_bytes,
    read_bounded_line, read_ws_frame, write_ws_frame,
};

/// Bounded capacity for inbound events delivered from `voxid-obs-ws` to the control thread.
pub const OBS_EVENT_CHANNEL_CAPACITY: usize = 64;

/// OBS WebSocket v5 event subscription bit for `Scenes` (`1 << 2`).
const OBS_EVENT_SUB_SCENES: u64 = 1 << 2;

/// OBS WebSocket v5 close code for authentication failure.
const OBS_CLOSE_AUTH_FAILED: u16 = 4009;

/// Request ID used for initial scene synchronization after `Identified`.
const INIT_SCENE_REQUEST_ID: &str = "voxid-init-scene";

/// Connection lifecycle state reported to GUI and CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ObsConnectionState {
    Disabled = 0,
    Disconnected = 1,
    Connecting = 2,
    AuthFailed = 3,
    Connected = 4,
}

impl ObsConnectionState {
    fn from_u8(val: u8) -> Self {
        match val {
            0 => Self::Disabled,
            1 => Self::Disconnected,
            2 => Self::Connecting,
            3 => Self::AuthFailed,
            4 => Self::Connected,
            _ => Self::Disconnected,
        }
    }

    /// Returns a concise human-readable label for GUI and CLI display.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting",
            Self::AuthFailed => "AuthFailed",
            Self::Connected => "Connected",
        }
    }
}

/// Non-blocking events delivered from the `voxid-obs-ws` thread to the control thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObsInboundEvent {
    StateChanged(ObsConnectionState),
    ProgramSceneChanged { scene_name: String },
    Disconnected { reason: String },
    Warning { message: String },
}

/// Outcome of resolving authentication secret configuration without exposing plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObsAuthSource {
    None,
    EnvSet,
    EnvUnset,
    KeychainRef,
    InlineRedacted,
}

/// Reports which authentication mechanism is configured without returning secret values.
#[must_use]
pub fn inspect_auth_source(config: &ObsWebSocketConfig) -> ObsAuthSource {
    if let Some(ref var_name) = config.password_env {
        let trimmed = var_name.trim();
        if !trimmed.is_empty() {
            return match std::env::var(trimmed) {
                Ok(v) if !v.is_empty() => ObsAuthSource::EnvSet,
                _ => ObsAuthSource::EnvUnset,
            };
        }
    }
    if let Some(ref pwd) = config.password {
        if pwd.starts_with("keychain:") {
            return ObsAuthSource::KeychainRef;
        }
        if !pwd.is_empty() {
            return ObsAuthSource::InlineRedacted;
        }
    }
    ObsAuthSource::None
}

/// Resolves the runtime password following ADR 0161 precedence:
/// `password_env` value, OS keychain reference (`keychain:...`), then inline `password`.
/// Returns `None` if no secret is configured or a keychain reference cannot be resolved.
fn resolve_obs_password(config: &ObsWebSocketConfig) -> (Option<String>, Option<&'static str>) {
    if let Some(ref var_name) = config.password_env {
        let trimmed = var_name.trim();
        if !trimmed.is_empty()
            && let Ok(val) = std::env::var(trimmed)
            && !val.is_empty()
        {
            return (Some(val), None);
        }
    }
    if let Some(ref pwd) = config.password {
        if pwd.starts_with("keychain:") {
            return (
                None,
                Some("OS keychain reference is not yet supported in this build"),
            );
        }
        if !pwd.is_empty() {
            return (Some(pwd.clone()), None);
        }
    }
    (None, None)
}

/// Pure-Rust RFC 6234 / FIPS 180-4 SHA-256 digest.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Computes the OBS WebSocket v5 authentication response:
/// `base64(sha256(base64(sha256(password + salt)) + challenge))`.
#[must_use]
pub fn compute_obs_auth(password: &str, salt: &str, challenge: &str) -> String {
    let mut secret_input = String::with_capacity(password.len() + salt.len());
    secret_input.push_str(password);
    secret_input.push_str(salt);
    let secret = base64_encode(&sha256(secret_input.as_bytes()));

    let mut auth_input = String::with_capacity(secret.len() + challenge.len());
    auth_input.push_str(&secret);
    auth_input.push_str(challenge);
    base64_encode(&sha256(auth_input.as_bytes()))
}

/// Finds the first binding matching `scene_name`, if any.
#[must_use]
pub fn find_obs_scene_binding<'a>(
    obs: &'a ObsWebSocketConfig,
    scene_name: &str,
) -> Option<&'a ObsSceneBinding> {
    obs.scene_bindings
        .iter()
        .find(|b| b.scene_name == scene_name)
}

/// Builds a desired [`VoxidConfig`] by applying the snapshot and/or voice profile
/// referenced by a matched [`ObsSceneBinding`]. Returns `Ok(None)` if no binding matches.
pub fn apply_obs_scene_binding(
    config: &VoxidConfig,
    scene_name: &str,
    snapshot: Option<&MixerSnapshot>,
    profile: Option<&VoiceProfileConfig>,
) -> Result<Option<VoxidConfig>, EngineError> {
    apply_obs_scene_binding_with_config_profile(config, scene_name, None, snapshot, profile)
}

/// Builds a desired [`VoxidConfig`] by deterministically composing an optional
/// configuration profile, mixer snapshot, and voice profile for a matched
/// [`ObsSceneBinding`] (ADR 0167).
///
/// Order:
/// 1. `config_profile` via [`merge_config_profile`]
/// 2. `snapshot` via [`edit::apply_snapshot`]
/// 3. `profile` via [`edit::apply_voice_profile_to_config`]
///
/// Returns `Ok(None)` if no binding matches `scene_name`.
pub fn apply_obs_scene_binding_with_config_profile(
    config: &VoxidConfig,
    scene_name: &str,
    config_profile: Option<&ConfigProfile>,
    snapshot: Option<&MixerSnapshot>,
    profile: Option<&VoiceProfileConfig>,
) -> Result<Option<VoxidConfig>, EngineError> {
    if find_obs_scene_binding(&config.obs_websocket, scene_name).is_none() {
        return Ok(None);
    }
    let mut next = config.clone();
    if let Some(cp) = config_profile {
        next = merge_config_profile(&next, cp);
    }
    if let Some(snap) = snapshot {
        next = edit::apply_snapshot(&next, snap)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    }
    if let Some(prof) = profile {
        next = edit::apply_voice_profile_to_config(&next, prof)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    }
    if config_profile.is_some() {
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    }
    Ok(Some(next))
}

/// Applies the configured disconnect policy.
/// Returns `Ok(None)` for the default `KeepCurrent` policy so live audio stays protected.
pub fn apply_obs_disconnect_policy(
    config: &VoxidConfig,
    fallback_snapshot: Option<&MixerSnapshot>,
) -> Result<Option<VoxidConfig>, EngineError> {
    match config.obs_websocket.on_disconnect {
        ObsDisconnectPolicy::KeepCurrent => Ok(None),
        ObsDisconnectPolicy::FallbackSnapshot => {
            let Some(expected_id) = config
                .obs_websocket
                .fallback_snapshot
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(EngineError::InvalidConfig(
                    "fallback_snapshot must be set when on_disconnect = fallback_snapshot"
                        .to_string(),
                ));
            };
            let Some(snap) = fallback_snapshot else {
                return Err(EngineError::InvalidConfig(format!(
                    "fallback snapshot `{expected_id}` is not available"
                )));
            };
            if snap.id != expected_id {
                return Err(EngineError::InvalidConfig(format!(
                    "fallback snapshot id mismatch: expected `{expected_id}`, got `{}`",
                    snap.id
                )));
            }
            let next = edit::apply_snapshot(config, snap)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            Ok(Some(next))
        }
    }
}

/// Dedicated background-thread client for OBS WebSocket v5 scene notifications.
pub struct ObsWebSocketClient {
    stop_flag: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    rx: Receiver<ObsInboundEvent>,
    handle: Option<JoinHandle<()>>,
}

impl ObsWebSocketClient {
    /// Starts the `voxid-obs-ws` worker thread if `config.enabled` is `true`.
    /// Returns `Ok(None)` when disabled without spawning any thread or opening sockets.
    pub fn start(config: &ObsWebSocketConfig) -> Result<Option<Self>, EngineError> {
        validate_obs_websocket_config(config)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        if !config.enabled {
            return Ok(None);
        }

        let parsed = parse_obs_ws_url(&config.url).map_err(EngineError::InvalidConfig)?;
        if parsed.is_tls {
            return Err(EngineError::UnsupportedTarget(
                "wss:// remote OBS WebSocket connections require TLS support (not included in this build)".to_string(),
            ));
        }

        let (tx, rx) = mpsc::sync_channel::<ObsInboundEvent>(OBS_EVENT_CHANNEL_CAPACITY);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let state = Arc::new(AtomicU8::new(ObsConnectionState::Disconnected as u8));

        let thread_cfg = config.clone();
        let thread_stop = Arc::clone(&stop_flag);
        let thread_state = Arc::clone(&state);

        let handle = std::thread::Builder::new()
            .name("voxid-obs-ws".to_string())
            .spawn(move || worker_loop(thread_cfg, parsed, tx, thread_stop, thread_state))
            .map_err(|e| EngineError::Ipc(format!("spawn voxid-obs-ws thread: {e}")))?;

        Ok(Some(Self {
            stop_flag,
            state,
            rx,
            handle: Some(handle),
        }))
    }

    /// Returns the current connection lifecycle state without blocking.
    #[must_use]
    pub fn state(&self) -> ObsConnectionState {
        ObsConnectionState::from_u8(self.state.load(Ordering::Acquire))
    }

    /// Non-blockingly drains pending inbound events on the control thread.
    pub fn poll(&self, mut handler: impl FnMut(ObsInboundEvent)) -> usize {
        let mut count = 0;
        while let Ok(event) = self.rx.try_recv() {
            handler(event);
            count += 1;
        }
        count
    }
}

impl Drop for ObsWebSocketClient {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn emit_event(tx: &SyncSender<ObsInboundEvent>, event: ObsInboundEvent) {
    let _ = tx.try_send(event);
}

fn set_state(state: &AtomicU8, tx: &SyncSender<ObsInboundEvent>, next: ObsConnectionState) {
    let prev = ObsConnectionState::from_u8(state.swap(next as u8, Ordering::AcqRel));
    if prev != next {
        emit_event(tx, ObsInboundEvent::StateChanged(next));
    }
}

fn compute_backoff_ms(initial_ms: u64, max_ms: u64, attempt: u32) -> u64 {
    let shift = attempt.min(16);
    let base = initial_ms
        .max(1)
        .saturating_mul(1u64.checked_shl(shift).unwrap_or(u64::MAX))
        .min(max_ms.max(initial_ms.max(1)));
    let mut rand_byte = [0u8; 1];
    let _ = fill_random_bytes(&mut rand_byte);
    // Apply 80%..=100% jitter so retries never synchronize across clients.
    let jitter_pct = 80u64 + (u64::from(rand_byte[0]) % 21);
    base.saturating_mul(jitter_pct) / 100
}

fn sleep_interruptible(stop_flag: &AtomicBool, total_ms: u64) {
    let mut remaining = total_ms;
    while remaining > 0 && !stop_flag.load(Ordering::SeqCst) {
        let step = remaining.min(20);
        std::thread::sleep(Duration::from_millis(step));
        remaining -= step;
    }
}

fn random_mask() -> [u8; 4] {
    let mut m = [0u8; 4];
    if fill_random_bytes(&mut m).is_err() {
        m = [0xA5, 0x5A, 0x3C, 0xC3];
    }
    m
}

enum SessionOutcome {
    Disconnected(String),
    AuthFailed(String),
    Stopped,
}

fn worker_loop(
    config: ObsWebSocketConfig,
    parsed: crate::config::ParsedObsWsUrl,
    tx: SyncSender<ObsInboundEvent>,
    stop_flag: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
) {
    let mut attempt: u32 = 0;

    while !stop_flag.load(Ordering::SeqCst) {
        set_state(&state, &tx, ObsConnectionState::Connecting);

        let mut connected_once = false;
        let outcome = run_session(
            &config,
            &parsed,
            &tx,
            &stop_flag,
            &state,
            &mut connected_once,
        );

        if connected_once {
            attempt = 0;
        }

        match outcome {
            SessionOutcome::Stopped => break,
            SessionOutcome::AuthFailed(reason) => {
                set_state(&state, &tx, ObsConnectionState::AuthFailed);
                emit_event(
                    &tx,
                    ObsInboundEvent::Warning {
                        message: reason.clone(),
                    },
                );
                emit_event(&tx, ObsInboundEvent::Disconnected { reason });
            }
            SessionOutcome::Disconnected(reason) => {
                set_state(&state, &tx, ObsConnectionState::Disconnected);
                emit_event(&tx, ObsInboundEvent::Disconnected { reason });
            }
        }

        if stop_flag.load(Ordering::SeqCst) {
            break;
        }
        let delay_ms = compute_backoff_ms(
            config.reconnect_initial_ms,
            config.reconnect_max_ms,
            attempt,
        );
        attempt = attempt.saturating_add(1);
        sleep_interruptible(&stop_flag, delay_ms);
    }
}

fn connect_tcp(parsed: &crate::config::ParsedObsWsUrl) -> Result<TcpStream, String> {
    let addr_str = if parsed.host.contains(':') {
        format!("[{}]:{}", parsed.host, parsed.port)
    } else {
        format!("{}:{}", parsed.host, parsed.port)
    };
    let addrs: Vec<_> = addr_str
        .to_socket_addrs()
        .map_err(|e| format!("resolve OBS host failed: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err("OBS host resolved to no addresses".to_string());
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
            Ok(stream) => return Ok(stream),
            Err(e) => last_err = Some(e),
        }
    }
    Err(format!(
        "connect failed: {}",
        last_err.map_or_else(|| "unreachable".to_string(), |e| e.to_string())
    ))
}

fn perform_ws_handshake(
    stream: &mut TcpStream,
    reader: &mut BufReader<TcpStream>,
    parsed: &crate::config::ParsedObsWsUrl,
) -> Result<(), String> {
    let mut key_bytes = [0u8; 16];
    fill_random_bytes(&mut key_bytes).map_err(|e| format!("generate ws key failed: {e}"))?;
    let ws_key = base64_encode(&key_bytes);
    let expected_accept = compute_ws_accept(&ws_key);

    let host_header = if parsed.host.contains(':') {
        format!("[{}]:{}", parsed.host, parsed.port)
    } else {
        format!("{}:{}", parsed.host, parsed.port)
    };
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        parsed.path
    );
    stream
        .write_all(req.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|e| format!("send ws upgrade failed: {e}"))?;

    let status_line = match read_bounded_line(reader, 8 * 1024) {
        Ok(Some(line)) => line,
        Ok(None) => return Err("server closed connection during ws handshake".to_string()),
        Err(LineReadError::TooLong) => return Err("ws handshake status line too long".to_string()),
        Err(LineReadError::Io) => return Err("failed to read ws handshake status line".to_string()),
    };
    if !status_line.contains(" 101 ") && !status_line.trim_end().ends_with(" 101") {
        return Err("server rejected WebSocket upgrade".to_string());
    }

    let mut accept_header: Option<String> = None;
    let mut header_count = 0usize;
    loop {
        let line = match read_bounded_line(reader, 8 * 1024) {
            Ok(Some(l)) => l,
            Ok(None) => return Err("unexpected EOF in ws handshake headers".to_string()),
            Err(LineReadError::TooLong) => return Err("ws handshake header too long".to_string()),
            Err(LineReadError::Io) => return Err("failed reading ws handshake headers".to_string()),
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > 64 {
            return Err("too many ws handshake headers".to_string());
        }
        if let Some((name, val)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("sec-websocket-accept")
        {
            accept_header = Some(val.trim().to_string());
        }
    }

    if accept_header.as_deref() != Some(expected_accept.as_str()) {
        return Err("invalid Sec-WebSocket-Accept header".to_string());
    }
    Ok(())
}

fn send_json_frame(stream: &mut TcpStream, value: &Value) -> Result<(), String> {
    let payload = serde_json::to_vec(value).map_err(|e| format!("encode JSON failed: {e}"))?;
    write_ws_frame(stream, 0x1, &payload, Some(random_mask()))
        .map_err(|e| format!("write ws frame failed: {e}"))
}

fn run_session(
    config: &ObsWebSocketConfig,
    parsed: &crate::config::ParsedObsWsUrl,
    tx: &SyncSender<ObsInboundEvent>,
    stop_flag: &AtomicBool,
    state: &AtomicU8,
    connected_once: &mut bool,
) -> SessionOutcome {
    let mut stream = match connect_tcp(parsed) {
        Ok(s) => s,
        Err(err) => return SessionOutcome::Disconnected(err),
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(e) => return SessionOutcome::Disconnected(format!("clone socket failed: {e}")),
    };

    if let Err(err) = perform_ws_handshake(&mut stream, &mut reader, parsed) {
        return SessionOutcome::Disconnected(err);
    }

    while !stop_flag.load(Ordering::SeqCst) {
        let (opcode, payload) = match read_ws_frame(&mut reader, MAX_OBS_FRAME_BYTES) {
            Ok(frame) => frame,
            Err(FrameReadError::Timeout) => continue,
            Err(FrameReadError::TooLarge) => {
                let msg = "OBS WebSocket frame exceeded 64 KiB limit; reconnecting".to_string();
                emit_event(
                    tx,
                    ObsInboundEvent::Warning {
                        message: msg.clone(),
                    },
                );
                return SessionOutcome::Disconnected("frame_too_large".to_string());
            }
            Err(FrameReadError::Io) => {
                return SessionOutcome::Disconnected("connection closed".to_string());
            }
        };

        match opcode {
            0x8 => {
                let close_code = if payload.len() >= 2 {
                    Some(u16::from_be_bytes([payload[0], payload[1]]))
                } else {
                    None
                };
                let _ = write_ws_frame(&mut stream, 0x8, &[], Some(random_mask()));
                if close_code == Some(OBS_CLOSE_AUTH_FAILED) {
                    return SessionOutcome::AuthFailed(
                        "OBS WebSocket authentication failed (credentials redacted)".to_string(),
                    );
                }
                return SessionOutcome::Disconnected("server sent close frame".to_string());
            }
            0x9 => {
                if write_ws_frame(&mut stream, 0xA, &payload, Some(random_mask())).is_err() {
                    return SessionOutcome::Disconnected("failed to send pong frame".to_string());
                }
            }
            0x1 => {
                let Ok(msg) = serde_json::from_slice::<Value>(&payload) else {
                    emit_event(
                        tx,
                        ObsInboundEvent::Warning {
                            message: "ignored malformed JSON frame from OBS WebSocket".to_string(),
                        },
                    );
                    continue;
                };
                if let Some(outcome) =
                    handle_obs_message(config, &mut stream, &msg, tx, state, connected_once)
                {
                    return outcome;
                }
            }
            _ => {}
        }
    }

    SessionOutcome::Stopped
}

fn handle_obs_message(
    config: &ObsWebSocketConfig,
    stream: &mut TcpStream,
    msg: &Value,
    tx: &SyncSender<ObsInboundEvent>,
    state: &AtomicU8,
    connected_once: &mut bool,
) -> Option<SessionOutcome> {
    let op = msg.get("op").and_then(Value::as_u64)?;
    let data = msg.get("d");

    match op {
        // Hello (op 0)
        0 => {
            let mut identify_data = json!({
                "rpcVersion": 1,
                "eventSubscriptions": OBS_EVENT_SUB_SCENES,
            });
            if let Some(auth) = data.and_then(|d| d.get("authentication")) {
                let (Some(salt), Some(challenge)) = (
                    auth.get("salt").and_then(Value::as_str),
                    auth.get("challenge").and_then(Value::as_str),
                ) else {
                    return Some(SessionOutcome::Disconnected(
                        "OBS Hello message missing authentication salt or challenge".to_string(),
                    ));
                };
                let (password_opt, note) = resolve_obs_password(config);
                if let Some(n) = note {
                    emit_event(
                        tx,
                        ObsInboundEvent::Warning {
                            message: n.to_string(),
                        },
                    );
                }
                let Some(password) = password_opt else {
                    return Some(SessionOutcome::AuthFailed(
                        "OBS WebSocket requires authentication, but no password is available (configure password_env)"
                            .to_string(),
                    ));
                };
                let auth_response = compute_obs_auth(&password, salt, challenge);
                if let Some(obj) = identify_data.as_object_mut() {
                    obj.insert("authentication".to_string(), Value::String(auth_response));
                }
            }
            let identify = json!({ "op": 1, "d": identify_data });
            if let Err(err) = send_json_frame(stream, &identify) {
                return Some(SessionOutcome::Disconnected(err));
            }
        }
        // Identified (op 2)
        2 => {
            *connected_once = true;
            set_state(state, tx, ObsConnectionState::Connected);
            let get_scene = json!({
                "op": 6,
                "d": {
                    "requestType": "GetCurrentProgramScene",
                    "requestId": INIT_SCENE_REQUEST_ID,
                }
            });
            if let Err(err) = send_json_frame(stream, &get_scene) {
                return Some(SessionOutcome::Disconnected(err));
            }
        }
        // Event (op 5)
        5 => {
            let d = data?;
            if d.get("eventType").and_then(Value::as_str) == Some("CurrentProgramSceneChanged")
                && let Some(scene_name) = d
                    .get("eventData")
                    .and_then(|ed| ed.get("sceneName"))
                    .and_then(Value::as_str)
            {
                emit_event(
                    tx,
                    ObsInboundEvent::ProgramSceneChanged {
                        scene_name: scene_name.to_string(),
                    },
                );
            }
        }
        // RequestResponse (op 7)
        7 => {
            let d = data?;
            let req_type = d.get("requestType").and_then(Value::as_str);
            let ok = d
                .get("requestStatus")
                .and_then(|s| s.get("result"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if req_type == Some("GetCurrentProgramScene")
                && ok
                && let Some(scene_name) = d.get("responseData").and_then(|rd| {
                    rd.get("currentProgramSceneName")
                        .or_else(|| rd.get("sceneName"))
                        .and_then(Value::as_str)
                })
            {
                emit_event(
                    tx,
                    ObsInboundEvent::ProgramSceneChanged {
                        scene_name: scene_name.to_string(),
                    },
                );
            }
        }
        _ => {}
    }

    None
}
