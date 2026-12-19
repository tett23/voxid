//! Integration and unit tests for ADR 0161: OBS WebSocket v5 scene-triggered preset switching.
//! Uses an in-process `127.0.0.1:0` mock WebSocket v5 server (no live OBS Studio required).

#![cfg(all(feature = "ipc", not(target_arch = "wasm32")))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use voxid::config::{
    InputDevice, MAX_OBS_FRAME_BYTES, MixerSnapshot, ObsDisconnectPolicy, ObsSceneBinding,
    ObsWebSocketConfig, OutputDevice, SCHEMA_VERSION, VoiceProfileConfig, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineReconciler, ObsConnectionState, ObsInboundEvent,
    ObsWebSocketClient, ReconcilePlan, RuntimeMode, apply_obs_disconnect_policy,
    apply_obs_scene_binding, commit_config_on_runtime_with_crossfade, compute_obs_auth, sha256,
};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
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

fn server_accept_ws(stream: &mut TcpStream) -> BufReader<TcpStream> {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut ws_key = String::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "EOF during mock WS handshake");
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("sec-websocket-key")
        {
            ws_key = val.trim().to_string();
        }
    }
    let accept = base64_encode(&sha1(format!("{ws_key}{WS_GUID}").as_bytes()));
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(resp.as_bytes()).unwrap();
    stream.flush().unwrap();
    reader
}

fn server_read_masked_frame(reader: &mut BufReader<TcpStream>) -> (u8, Vec<u8>, bool) {
    let mut hdr = [0u8; 2];
    reader.read_exact(&mut hdr).unwrap();
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let mut len = u64::from(hdr[1] & 0x7F);
    if len == 126 {
        let mut ext = [0u8; 2];
        reader.read_exact(&mut ext).unwrap();
        len = u64::from(u16::from_be_bytes(ext));
    } else if len == 127 {
        let mut ext = [0u8; 8];
        reader.read_exact(&mut ext).unwrap();
        len = u64::from_be_bytes(ext);
    }
    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m).unwrap();
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len as usize];
    if len > 0 {
        reader.read_exact(&mut payload).unwrap();
    }
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    (opcode, payload, masked)
}

fn server_write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) {
    let mut out = Vec::with_capacity(10 + payload.len());
    out.push(0x80 | (opcode & 0x0F));
    if payload.len() < 126 {
        out.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    stream.write_all(&out).unwrap();
    stream.flush().unwrap();
}

fn server_write_json(stream: &mut TcpStream, val: &Value) {
    server_write_frame(stream, 0x1, val.to_string().as_bytes());
}

fn wait_for_events(
    client: &ObsWebSocketClient,
    timeout: Duration,
    mut pred: impl FnMut(&[ObsInboundEvent]) -> bool,
) -> Vec<ObsInboundEvent> {
    let deadline = Instant::now() + timeout;
    let mut collected = Vec::new();
    while Instant::now() < deadline {
        client.poll(|ev| collected.push(ev));
        if pred(&collected) {
            return collected;
        }
        thread::sleep(Duration::from_millis(10));
    }
    collected
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("mic", "Mic");
    mic.gain_db = 0.0;
    cfg.inputs.push(mic);
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.active_snapshot = Some("base".to_string());
    cfg.active_profile = Some("neutral".to_string());
    cfg
}

fn snapshot_with_gain(id: &str, mic_gain_db: f32) -> MixerSnapshot {
    let mut cfg = sample_config();
    cfg.inputs[0].gain_db = mic_gain_db;
    MixerSnapshot {
        schema_version: SCHEMA_VERSION,
        id: id.to_string(),
        name: id.to_string(),
        inputs: cfg.inputs,
        outputs: cfg.outputs,
        groups: cfg.groups,
        sends: cfg.sends,
    }
}

fn profile_with_pitch(id: &str, pitch_semitones: f32) -> VoiceProfileConfig {
    let mut profile = VoiceProfileConfig::new(id, id);
    profile.params.pitch_semitones = pitch_semitones;
    profile
}

#[test]
fn adr0161_sha256_rfc6234_vectors() {
    assert_eq!(
        hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(&sha256(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
        )),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    // OBS WebSocket v5 authentication vector from official protocol docs.
    assert_eq!(
        compute_obs_auth(
            "supersecretpassword",
            "lM2v4lG6a",
            "+IxH4CnCiqpX1rM9OcN3I7j"
        ),
        {
            let secret = base64_encode(&sha256(b"supersecretpasswordlM2v4lG6a"));
            base64_encode(&sha256(
                format!("{secret}+IxH4CnCiqpX1rM9OcN3I7j").as_bytes(),
            ))
        }
    );
}

#[test]
fn adr0161_i1_disabled_and_non_loopback_ws_rejected() {
    // When disabled, no worker thread or connection is started even if bindings exist.
    let mut cfg = sample_config();
    cfg.obs_websocket = ObsWebSocketConfig {
        enabled: false,
        url: "ws://127.0.0.1:1".to_string(),
        scene_bindings: vec![ObsSceneBinding {
            scene_name: "Chat".to_string(),
            config_profile_id: None,
            snapshot_id: Some("talk".to_string()),
            profile_id: None,
        }],
        ..ObsWebSocketConfig::default()
    };
    cfg.validate().unwrap();
    assert!(
        ObsWebSocketClient::start(&cfg.obs_websocket)
            .unwrap()
            .is_none()
    );

    // Non-loopback ws:// rejected when allow_insecure_remote = false.
    let mut insecure = cfg.clone();
    insecure.obs_websocket.enabled = true;
    insecure.obs_websocket.allow_insecure_remote = false;
    insecure.obs_websocket.url = "ws://192.0.2.10:4455".to_string();
    assert!(insecure.validate().is_err());
    assert!(ObsWebSocketClient::start(&insecure.obs_websocket).is_err());

    // Remote wss:// is allowed to validate, but start returns UnsupportedTarget (no TLS crate).
    let mut wss = cfg.clone();
    wss.obs_websocket.enabled = true;
    wss.obs_websocket.url = "wss://obs.example.com:4455".to_string();
    wss.validate().unwrap();
    assert!(matches!(
        ObsWebSocketClient::start(&wss.obs_websocket),
        Err(voxid::engine::EngineError::UnsupportedTarget(_))
    ));
}

#[test]
fn adr0161_i2_secrets_redacted_in_debug_and_events() {
    let secret = "s3cr3t-inline-password";
    let env_secret = "s3cr3t-env-value-xyz";
    let env_key = "VOXID_TEST_OBS_SECRET_ADR0161";
    unsafe {
        std::env::set_var(env_key, env_secret);
    }

    let obs = ObsWebSocketConfig {
        enabled: false,
        password_env: Some(env_key.to_string()),
        password: Some(secret.to_string()),
        ..ObsWebSocketConfig::default()
    };
    let dbg = format!("{obs:?}");
    assert!(
        dbg.contains("[REDACTED]"),
        "expected [REDACTED] in Debug: {dbg}"
    );
    assert!(!dbg.contains(secret), "inline password leaked in Debug");
    assert!(!dbg.contains(env_secret), "env secret leaked in Debug");

    // Wrong password triggers AuthFailed without leaking any secret material.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let srv = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        while !stop_srv.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = server_accept_ws(&mut stream);
                    server_write_json(
                        &mut stream,
                        &json!({
                            "op": 0,
                            "d": {
                                "obsWebSocketVersion": "5.3.0",
                                "rpcVersion": 1,
                                "authentication": {
                                    "challenge": "test-challenge-never-leak",
                                    "salt": "test-salt-never-leak"
                                }
                            }
                        }),
                    );
                    let (_op, _payload, masked) = server_read_masked_frame(&mut reader);
                    assert!(masked, "client Identify frame must be RFC 6455 masked");
                    // Close code 4009 = Authentication failed
                    server_write_frame(&mut stream, 0x8, &4009u16.to_be_bytes());
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let auth_cfg = ObsWebSocketConfig {
        enabled: true,
        url: format!("ws://127.0.0.1:{port}"),
        password_env: Some(env_key.to_string()),
        password: Some(secret.to_string()),
        reconnect_initial_ms: 40,
        reconnect_max_ms: 120,
        ..ObsWebSocketConfig::default()
    };
    let client = ObsWebSocketClient::start(&auth_cfg).unwrap().unwrap();
    let events = wait_for_events(&client, Duration::from_secs(2), |evs| {
        evs.iter().any(|e| {
            matches!(
                e,
                ObsInboundEvent::StateChanged(ObsConnectionState::AuthFailed)
            )
        })
    });
    stop.store(true, Ordering::SeqCst);
    drop(client);
    let _ = srv.join();
    unsafe {
        std::env::remove_var(env_key);
    }

    assert!(events.iter().any(|e| matches!(
        e,
        ObsInboundEvent::StateChanged(ObsConnectionState::AuthFailed)
    )));
    for ev in &events {
        let s = format!("{ev:?}");
        assert!(!s.contains(secret));
        assert!(!s.contains(env_secret));
        assert!(!s.contains("test-challenge-never-leak"));
        assert!(!s.contains("test-salt-never-leak"));
    }
}

#[test]
fn adr0161_i3_a1_auth_handshake_reconnect_and_frame_limit() {
    let password = "correct-horse-battery";
    let salt = "random-salt-123";
    let challenge = "random-challenge-456";
    let expected_auth = compute_obs_auth(password, salt, challenge);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connections = Arc::new(AtomicUsize::new(0));
    let conn_srv = Arc::clone(&connections);
    let exact_limit_ok = Arc::new(AtomicBool::new(false));
    let exact_srv = Arc::clone(&exact_limit_ok);

    let srv = thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            conn_srv.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut reader = server_accept_ws(&mut stream);

            // Hello (op 0) with authentication
            server_write_json(
                &mut stream,
                &json!({
                    "op": 0,
                    "d": {
                        "rpcVersion": 1,
                        "authentication": {
                            "salt": salt,
                            "challenge": challenge
                        }
                    }
                }),
            );

            // Identify (op 1) must be masked and contain exact SHA-256 auth response
            let (op, payload, masked) = server_read_masked_frame(&mut reader);
            assert_eq!(op, 0x1);
            assert!(masked);
            let identify: Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(identify["op"], 1);
            assert_eq!(identify["d"]["rpcVersion"], 1);
            assert_eq!(identify["d"]["eventSubscriptions"], 4);
            assert_eq!(identify["d"]["authentication"], expected_auth);

            // Identified (op 2)
            server_write_json(
                &mut stream,
                &json!({ "op": 2, "d": { "negotiatedRpcVersion": 1 } }),
            );

            // Client immediately sends GetCurrentProgramScene (op 6)
            let (_op, req_bytes, req_masked) = server_read_masked_frame(&mut reader);
            assert!(req_masked);
            let req: Value = serde_json::from_slice(&req_bytes).unwrap();
            assert_eq!(req["op"], 6);
            assert_eq!(req["d"]["requestType"], "GetCurrentProgramScene");

            if attempt == 0 {
                // Send RequestResponse (op 7) for initial scene sync
                server_write_json(
                    &mut stream,
                    &json!({
                        "op": 7,
                        "d": {
                            "requestType": "GetCurrentProgramScene",
                            "requestId": "voxid-init-scene",
                            "requestStatus": { "result": true, "code": 100 },
                            "responseData": { "currentProgramSceneName": "Chat" }
                        }
                    }),
                );

                // Frame of EXACTLY MAX_OBS_FRAME_BYTES (65,536 bytes) must be accepted.
                let prefix = r#"{"op":5,"d":{"eventType":"CurrentProgramSceneChanged","eventData":{"sceneName":"LimitOK","pad":""#;
                let suffix = r#""}}}"#;
                let pad_len = MAX_OBS_FRAME_BYTES - prefix.len() - suffix.len();
                let mut exact_payload = String::with_capacity(MAX_OBS_FRAME_BYTES);
                exact_payload.push_str(prefix);
                exact_payload.extend(std::iter::repeat_n('x', pad_len));
                exact_payload.push_str(suffix);
                assert_eq!(exact_payload.len(), MAX_OBS_FRAME_BYTES);
                server_write_frame(&mut stream, 0x1, exact_payload.as_bytes());
                exact_srv.store(true, Ordering::SeqCst);

                // Frame of MAX_OBS_FRAME_BYTES + 1 (65,537 bytes) must cause disconnect + reconnect.
                let too_big = vec![b'a'; MAX_OBS_FRAME_BYTES + 1];
                server_write_frame(&mut stream, 0x1, &too_big);
            } else {
                server_write_json(
                    &mut stream,
                    &json!({
                        "op": 7,
                        "d": {
                            "requestType": "GetCurrentProgramScene",
                            "requestId": "voxid-init-scene",
                            "requestStatus": { "result": true, "code": 100 },
                            "responseData": { "currentProgramSceneName": "Reconnected" }
                        }
                    }),
                );
                thread::sleep(Duration::from_millis(120));
            }
        }
    });

    let cfg = ObsWebSocketConfig {
        enabled: true,
        url: format!("ws://127.0.0.1:{port}"),
        password: Some(password.to_string()),
        reconnect_initial_ms: 40,
        reconnect_max_ms: 120,
        ..ObsWebSocketConfig::default()
    };
    let client = ObsWebSocketClient::start(&cfg).unwrap().unwrap();
    let events = wait_for_events(&client, Duration::from_secs(5), |evs| {
        evs.iter().any(|e| {
            matches!(
                e,
                ObsInboundEvent::ProgramSceneChanged { scene_name } if scene_name == "Reconnected"
            )
        })
    });
    drop(client);
    srv.join().unwrap();

    assert!(exact_limit_ok.load(Ordering::SeqCst));
    assert_eq!(connections.load(Ordering::SeqCst), 2);
    assert!(events.iter().any(|e| matches!(
        e,
        ObsInboundEvent::ProgramSceneChanged { scene_name } if scene_name == "Chat"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ObsInboundEvent::ProgramSceneChanged { scene_name } if scene_name == "LimitOK"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ObsInboundEvent::Disconnected { reason } if reason == "frame_too_large"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ObsInboundEvent::ProgramSceneChanged { scene_name } if scene_name == "Reconnected"
    )));
}

#[test]
fn adr0161_i4_a2_scene_event_switches_via_reconciler_without_swap() {
    // Boundary checks on crossfade_ms
    for ok_ms in [0.0f32, 30.0, 500.0] {
        let mut c = sample_config();
        c.obs_websocket.crossfade_ms = ok_ms;
        c.validate().unwrap();
    }
    for bad_ms in [-1.0f32, 500.1, f32::NAN, f32::INFINITY] {
        let mut c = sample_config();
        c.obs_websocket.crossfade_ms = bad_ms;
        assert!(
            c.validate().is_err(),
            "expected invalid crossfade_ms {bad_ms}"
        );
    }

    let mut cfg = sample_config();
    cfg.obs_websocket.crossfade_ms = 30.0;
    cfg.obs_websocket.scene_bindings = vec![
        ObsSceneBinding {
            scene_name: "Talk".to_string(),
            config_profile_id: None,
            snapshot_id: Some("talk".to_string()),
            profile_id: None,
        },
        ObsSceneBinding {
            scene_name: "VoiceOnly".to_string(),
            config_profile_id: None,
            snapshot_id: None,
            profile_id: Some("cute".to_string()),
        },
        ObsSceneBinding {
            scene_name: "Both".to_string(),
            config_profile_id: None,
            snapshot_id: Some("game".to_string()),
            profile_id: Some("deep".to_string()),
        },
    ];

    // Unbound scene leaves config unchanged without error.
    assert!(
        apply_obs_scene_binding(&cfg, "UnknownScene", None, None)
            .unwrap()
            .is_none()
    );

    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();

    // 1. Snapshot-only binding via reconciler produces LiveCommands wrapped with SetSmoothingMs(30.0)
    let snap_talk = snapshot_with_gain("talk", -6.0);
    let desired_talk = apply_obs_scene_binding(rt.config(), "Talk", Some(&snap_talk), None)
        .unwrap()
        .unwrap();
    let plan = commit_config_on_runtime_with_crossfade(
        &mut rt,
        desired_talk,
        None,
        Some(cfg.obs_websocket.crossfade_ms),
    )
    .unwrap();
    match plan {
        ReconcilePlan::LiveCommands { commands, .. } => {
            assert_eq!(commands.first(), Some(&EngineCommand::SetSmoothingMs(30.0)));
            assert!(
                !commands
                    .iter()
                    .any(|c| matches!(c, EngineCommand::SwapCompiledGraph(_))),
                "scene switch must not emit SwapCompiledGraph"
            );
            assert!(
                commands
                    .iter()
                    .any(|c| matches!(c, EngineCommand::SetInputGainDb { .. }))
            );
        }
        other => panic!("expected LiveCommands, got {other:?}"),
    }
    assert_eq!(rt.config().active_snapshot.as_deref(), Some("talk"));

    // 2. Profile-only binding (metadata only when no VC node) stays non-structural
    let prof_cute = profile_with_pitch("cute", 4.0);
    let desired_prof = apply_obs_scene_binding(rt.config(), "VoiceOnly", None, Some(&prof_cute))
        .unwrap()
        .unwrap();
    let plan = commit_config_on_runtime_with_crossfade(
        &mut rt,
        desired_prof,
        None,
        Some(cfg.obs_websocket.crossfade_ms),
    )
    .unwrap();
    assert!(!matches!(plan, ReconcilePlan::Structural { .. }));
    assert_eq!(rt.config().active_profile.as_deref(), Some("cute"));

    // 3. Combined snapshot + profile binding switches both without SwapCompiledGraph
    let snap_game = snapshot_with_gain("game", -12.0);
    let prof_deep = profile_with_pitch("deep", -3.0);
    let desired_both =
        apply_obs_scene_binding(rt.config(), "Both", Some(&snap_game), Some(&prof_deep))
            .unwrap()
            .unwrap();
    let diff =
        EngineReconciler::diff_with_crossfade(rt.config(), &desired_both, Some(45.0)).unwrap();
    match diff {
        ReconcilePlan::LiveCommands { commands, .. } => {
            assert_eq!(commands.first(), Some(&EngineCommand::SetSmoothingMs(45.0)));
            assert!(
                !commands
                    .iter()
                    .any(|c| matches!(c, EngineCommand::SwapCompiledGraph(_)))
            );
        }
        other => panic!("expected LiveCommands for combined switch, got {other:?}"),
    }
    let _ =
        commit_config_on_runtime_with_crossfade(&mut rt, desired_both, None, Some(45.0)).unwrap();
    assert_eq!(rt.config().active_snapshot.as_deref(), Some("game"));
    assert_eq!(rt.config().active_profile.as_deref(), Some("deep"));
}

#[test]
fn adr0161_i5_a3_disconnect_keep_current_and_opt_in_fallback() {
    // Default policy is keep_current: disconnect must leave active_snapshot and active_profile intact.
    let mut cfg = sample_config();
    cfg.active_snapshot = Some("talk".to_string());
    cfg.active_profile = Some("moe".to_string());
    assert_eq!(
        cfg.obs_websocket.on_disconnect,
        ObsDisconnectPolicy::KeepCurrent
    );
    assert!(apply_obs_disconnect_policy(&cfg, None).unwrap().is_none());

    // Opt-in fallback_snapshot without ID must fail validation.
    let mut invalid_fb = cfg.clone();
    invalid_fb.obs_websocket.on_disconnect = ObsDisconnectPolicy::FallbackSnapshot;
    invalid_fb.obs_websocket.fallback_snapshot = None;
    assert!(invalid_fb.validate().is_err());

    // Valid opt-in fallback_snapshot switches cleanly when disconnected.
    let mut opt_in = cfg.clone();
    opt_in.obs_websocket.on_disconnect = ObsDisconnectPolicy::FallbackSnapshot;
    opt_in.obs_websocket.fallback_snapshot = Some("safe-backup".to_string());
    opt_in.validate().unwrap();
    let backup = snapshot_with_gain("safe-backup", -3.0);
    let next = apply_obs_disconnect_policy(&opt_in, Some(&backup))
        .unwrap()
        .unwrap();
    assert_eq!(next.active_snapshot.as_deref(), Some("safe-backup"));
}
