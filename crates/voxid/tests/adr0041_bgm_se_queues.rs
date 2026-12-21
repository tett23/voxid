use std::sync::Arc;

use voxid::config::{
    AudioFileSourceConfig, BgmDeckConfig, BgmTransitionMode, InputDevice, InputSourceKind,
    LocalBridgeConfig, MixerSend, OutputDevice, SeButtonConfig, SeQueueConfig, SendTap,
    VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineCommand, RuntimeMode};
#[cfg(feature = "ipc")]
use voxid::engine::{IpcRequest, IpcResponse, LocalBridgeServer};
use voxid::file_source::DecodedAudioClip;
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_const_clip(val: f32, frames: usize) -> DecodedAudioClip {
    DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: vec![[val, val]; frames].into(),
    }
}

fn make_bgm_se_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();

    let mut bgm1 = InputDevice::new("bgm-1", "BGM 1");
    bgm1.source_kind = InputSourceKind::LoopAudio;
    bgm1.audio_file = Some(AudioFileSourceConfig {
        path: "bgm1.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });

    let mut bgm2 = InputDevice::new("bgm-2", "BGM 2");
    bgm2.source_kind = InputSourceKind::LoopAudio;
    bgm2.audio_file = Some(AudioFileSourceConfig {
        path: "bgm2.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });

    let mut se_q1_in = InputDevice::new("se-q1", "SE Queue 1");
    se_q1_in.source_kind = InputSourceKind::SeQueue;
    let mut se_q2_in = InputDevice::new("se-q2", "SE Queue 2");
    se_q2_in.source_kind = InputSourceKind::SeQueue;

    cfg.inputs = vec![bgm1, bgm2, se_q1_in, se_q2_in];
    cfg.outputs = vec![OutputDevice::new("main", "Main")];
    for inp in ["bgm-1", "bgm-2", "se-q1", "se-q2"] {
        cfg.sends.push(MixerSend {
            input_id: inp.to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    cfg.bgm_deck = BgmDeckConfig {
        active_track_id: Some("bgm-1".to_string()),
        transition_mode: BgmTransitionMode::Fade,
        fade_seconds: 2.0,
    };
    cfg.se_queues = vec![
        SeQueueConfig {
            id: "se-q1".to_string(),
            name: "Jingles".to_string(),
            max_queue_len: 2,
        },
        SeQueueConfig {
            id: "se-q2".to_string(),
            name: "Foley".to_string(),
            max_queue_len: 4,
        },
    ];
    cfg.se_buttons = vec![
        SeButtonConfig {
            id: "btn-1".to_string(),
            label: "One".to_string(),
            queue_id: "se-q1".to_string(),
            asset_path: "se1.wav".to_string(),
            shortcut: Some("1".to_string()),
        },
        SeButtonConfig {
            id: "btn-2".to_string(),
            label: "Two".to_string(),
            queue_id: "se-q1".to_string(),
            asset_path: "se2.wav".to_string(),
            shortcut: Some("2".to_string()),
        },
        SeButtonConfig {
            id: "btn-3".to_string(),
            label: "Three".to_string(),
            queue_id: "se-q1".to_string(),
            asset_path: "se3.wav".to_string(),
            shortcut: Some("3".to_string()),
        },
        SeButtonConfig {
            id: "btn-foley".to_string(),
            label: "Foley".to_string(),
            queue_id: "se-q2".to_string(),
            asset_path: "foley.wav".to_string(),
            shortcut: None,
        },
    ];
    cfg.local_bridge = LocalBridgeConfig {
        enabled: false,
        port: 19_840,
        auth_token: None,
    };
    cfg
}

#[test]
fn adr0041_i1_a1_bgm_deck_fade_zero_alloc_and_clamping() {
    // Clamping boundaries
    assert!((BgmDeckConfig::clamp_fade_seconds(0.0) - 0.1).abs() < 1e-6);
    assert!((BgmDeckConfig::clamp_fade_seconds(0.1) - 0.1).abs() < 1e-6);
    assert!((BgmDeckConfig::clamp_fade_seconds(10.0) - 10.0).abs() < 1e-6);
    assert!((BgmDeckConfig::clamp_fade_seconds(99.0) - 10.0).abs() < 1e-6);
    assert!((BgmDeckConfig::clamp_fade_seconds(f32::NAN) - 2.0).abs() < 1e-6);

    let cfg = make_bgm_se_config();
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();

    // Load pre-decoded clips (bgm-1 = 0.2, bgm-2 = 0.8 with one NaN frame to test sanitization)
    let mut bgm2_frames = vec![[0.8, 0.8]; 48_000];
    bgm2_frames[10] = [f32::NAN, f32::INFINITY];
    let bgm2_clip = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(bgm2_frames),
    };
    rt.send_command(EngineCommand::BgmLoadClip {
        track_idx: 0,
        clip: make_const_clip(0.2, 48_000),
    })
    .unwrap();
    rt.send_command(EngineCommand::BgmLoadClip {
        track_idx: 1,
        clip: bgm2_clip,
    })
    .unwrap();

    // Instant play bgm-1
    rt.bgm_play(Some("bgm-1"), Some(BgmTransitionMode::Instant), None)
        .unwrap();

    let mut out = vec![[0.0, 0.0]; 256];
    let mut monitor = vec![[0.0, 0.0]; 256];

    let pan_center = 1.0_f32;

    // Warm up smoothing before counting allocations
    for _ in 0..8 {
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out];
        rt.process_block(&[], &mut out_slices, &mut monitor, 256);
    }
    assert!((out[255][0] - 0.2 * pan_center).abs() < 0.01);

    // Switch to bgm-2 with clamped fade_seconds = 0.0 (-> 0.1s = 4800 samples)
    rt.bgm_switch("bgm-2", Some(BgmTransitionMode::Fade), Some(0.0))
        .unwrap();

    reset_thread_counters();
    set_thread_counting(true);

    let mut mid_sample = 0.0f32;
    for blk in 0..20 {
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out];
        rt.process_block(&[], &mut out_slices, &mut monitor, 256);
        for frame in &out {
            assert!(frame[0].is_finite() && frame[1].is_finite());
        }
        if blk == 9 {
            // Around sample 2400 (50% of 4800 fade samples): ~0.5
            mid_sample = out[128][0];
        }
    }

    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0, "process_block must not allocate");
    assert_eq!(
        thread_dealloc_count(),
        0,
        "process_block must not deallocate"
    );

    assert!(
        mid_sample > 0.35 * pan_center && mid_sample < 0.65 * pan_center,
        "expected crossfade midpoint around {}, got {mid_sample}",
        0.5 * pan_center
    );
    // After 20 * 256 = 5120 samples (> 4800), fade is complete at 0.8 * pan_center
    assert!((out[255][0] - 0.8 * pan_center).abs() < 0.01);

    // Fade-out stop with clamped fade_seconds = 99.0 (-> 10.0s)
    rt.bgm_stop(Some(BgmTransitionMode::Fade), Some(99.0))
        .unwrap();
    let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out];
    rt.process_block(&[], &mut out_slices, &mut monitor, 256);
    assert!(out[0][0].is_finite() && out[0][0] > 0.7 * pan_center);
}

#[test]
fn adr0041_i2_a2_se_queue_fifo_parallel_and_overflow() {
    let cfg = make_bgm_se_config();
    cfg.validate().unwrap();
    let toml_text = cfg.to_toml_string().unwrap();
    let roundtrip = VoxidConfig::from_toml_str(&toml_text).unwrap();
    assert_eq!(roundtrip, cfg.normalized());

    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();

    // Load 3 distinct-amplitude clips onto se-q1 (length 256 frames each = 1 block) and 1 clip onto se-q2
    rt.send_command(EngineCommand::SeLoadClip {
        clip_idx: 0,
        clip: make_const_clip(0.15, 256),
    })
    .unwrap();
    rt.send_command(EngineCommand::SeLoadClip {
        clip_idx: 1,
        clip: make_const_clip(0.30, 256),
    })
    .unwrap();
    rt.send_command(EngineCommand::SeLoadClip {
        clip_idx: 2,
        clip: make_const_clip(0.45, 256),
    })
    .unwrap();
    rt.send_command(EngineCommand::SeLoadClip {
        clip_idx: 3,
        clip: make_const_clip(0.20, 512),
    })
    .unwrap();

    // Enqueue 3 items onto se-q1 (1 active + 2 queued = full capacity) + 1 overflow (4th)
    rt.se_enqueue("se-q1", "btn-1").unwrap();
    rt.se_enqueue("se-q1", "btn-2").unwrap();
    rt.se_enqueue("se-q1", "btn-3").unwrap();
    rt.se_enqueue("se-q1", "btn-1").unwrap(); // overflow on audio thread

    // Also enqueue onto se-q2 in parallel
    rt.se_enqueue("se-q2", "btn-foley").unwrap();

    let mut out = vec![[0.0, 0.0]; 256];
    let mut monitor = vec![[0.0, 0.0]; 256];

    // Warm up smoothing (process 1 block? No, gain smoothing is 0 dB default = 1.0 immediately, let's check!)
    reset_thread_counters();
    set_thread_counting(true);

    // Block 1: se-q1 plays btn-1 (0.15) + se-q2 plays foley (0.20) => 0.35
    {
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out];
        rt.process_block(&[], &mut out_slices, &mut monitor, 256);
    }
    let blk1 = out[128][0];

    // Block 2: se-q1 auto-advances to btn-2 (0.30) + se-q2 continues foley (0.20) => 0.50
    {
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out];
        rt.process_block(&[], &mut out_slices, &mut monitor, 256);
    }
    let blk2 = out[128][0];

    // Block 3: se-q1 auto-advances to btn-3 (0.45) + se-q2 finished (0.0) => 0.45
    {
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out];
        rt.process_block(&[], &mut out_slices, &mut monitor, 256);
    }
    let blk3 = out[128][0];

    // Block 4: all finished => 0.0
    {
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out];
        rt.process_block(&[], &mut out_slices, &mut monitor, 256);
    }
    let blk4 = out[128][0];

    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);

    let pan_center = 1.0_f32;
    assert!(
        (blk1 - 0.35 * pan_center).abs() < 0.02,
        "block 1 expected ~{}, got {blk1}",
        0.35 * pan_center
    );
    assert!(
        (blk2 - 0.50 * pan_center).abs() < 0.02,
        "block 2 expected ~{}, got {blk2}",
        0.50 * pan_center
    );
    assert!(
        (blk3 - 0.45 * pan_center).abs() < 0.02,
        "block 3 expected ~{}, got {blk3}",
        0.45 * pan_center
    );
    assert!(blk4.abs() < 0.01, "block 4 expected ~0.0, got {blk4}");

    let status = rt.se_queue_status(Some("se-q1")).unwrap();
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].active, 0);
    assert_eq!(status[0].queued, 0);
    assert_eq!(
        status[0].rejected, 1,
        "overflow must be counted as rejected"
    );
}

#[cfg(feature = "ipc")]
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0041_i4_a4_cli_ipc_and_loopback_bridge() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{IpAddr, Ipv4Addr, TcpStream};
    let cfg = make_bgm_se_config();
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    rt.send_command(EngineCommand::BgmLoadClip {
        track_idx: 0,
        clip: make_const_clip(0.2, 1024),
    })
    .unwrap();
    rt.send_command(EngineCommand::BgmLoadClip {
        track_idx: 1,
        clip: make_const_clip(0.4, 1024),
    })
    .unwrap();

    // Start local bridge on ephemeral loopback port (0)
    let bridge = LocalBridgeServer::start(0).unwrap();
    let addr = bridge.local_addr();
    assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    let token = bridge.auth_token().to_string();

    // 1. HTTP POST /api/v1/command -> BgmSwitch
    let http_token = token.clone();
    let handle = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(addr).unwrap();
        let body = serde_json::to_string(&IpcRequest::BgmSwitch {
            track_id: "bgm-2".to_string(),
            mode: Some(BgmTransitionMode::Instant),
            fade_seconds: None,
        })
        .unwrap();
        let req = format!(
            "POST /api/v1/command HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {http_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        raw
    });

    // Poll bridge on control thread until HTTP client finishes
    let mut polled = 0;
    for _ in 0..50 {
        polled += bridge.poll(|req| {
            rt.handle_bgm_se_ipc_request(&req)
                .unwrap_or(IpcResponse::Error {
                    code: "unsupported".to_string(),
                    message: "unsupported".to_string(),
                })
        });
        if polled > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let http_raw = handle.join().unwrap();
    assert!(
        http_raw.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK, got: {http_raw}"
    );
    assert!(http_raw.contains("\"Ok\""));

    // 2. WebSocket handshake + invalid queue_id error check
    let ws_token = token;
    let ws_handle = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(addr).unwrap();
        let handshake = format!(
            "GET /ws HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {ws_token}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(handshake.as_bytes()).unwrap();
        stream.flush().unwrap();

        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut status_line = String::new();
        reader.read_line(&mut status_line).unwrap();
        assert!(status_line.contains("101 Switching Protocols"));
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
        }

        // Send masked text frame with invalid queue_id
        let payload = serde_json::to_vec(&IpcRequest::SeEnqueue {
            queue_id: "no-such-queue".to_string(),
            button_or_asset_id: "btn-1".to_string(),
        })
        .unwrap();
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        let mut frame = vec![0x81u8, 0x80 | (payload.len() as u8)];
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        stream.write_all(&frame).unwrap();
        stream.flush().unwrap();

        // Read unmasked server text frame
        let mut hdr = [0u8; 2];
        reader.read_exact(&mut hdr).unwrap();
        let mut len = usize::from(hdr[1] & 0x7F);
        if len == 126 {
            let mut ext = [0u8; 2];
            reader.read_exact(&mut ext).unwrap();
            len = usize::from(u16::from_be_bytes(ext));
        }
        let mut resp_bytes = vec![0u8; len];
        reader.read_exact(&mut resp_bytes).unwrap();
        serde_json::from_slice::<IpcResponse>(&resp_bytes).unwrap()
    });

    for _ in 0..50 {
        let n = bridge.poll(|req| {
            rt.handle_bgm_se_ipc_request(&req)
                .unwrap_or(IpcResponse::Error {
                    code: "unsupported".to_string(),
                    message: "unsupported".to_string(),
                })
        });
        if n > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let ws_resp = ws_handle.join().unwrap();
    assert!(
        matches!(ws_resp, IpcResponse::Error { .. }),
        "expected error response for unknown queue_id, got {ws_resp:?}"
    );
}

#[cfg(feature = "ipc")]
fn send_raw_http_request(addr: std::net::SocketAddr, raw_req: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    stream.write_all(raw_req.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    raw
}

#[cfg(feature = "ipc")]
#[test]
fn adr0157_i3_local_bridge_requires_bearer_token() {
    let bridge = LocalBridgeServer::start(0).unwrap();
    let addr = bridge.local_addr();
    let token = bridge.auth_token().to_string();
    assert_eq!(
        token.len(),
        64,
        "auto-generated token should be 64 hex chars"
    );

    // 1. Missing Authorization on GET /api/v1/status -> 401 Unauthorized
    let resp_no_auth = send_raw_http_request(
        addr,
        &format!("GET /api/v1/status HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    );
    assert!(
        resp_no_auth.starts_with("HTTP/1.1 401 Unauthorized"),
        "expected 401, got: {resp_no_auth}"
    );
    assert_eq!(bridge.poll(|_| IpcResponse::Ok), 0);

    // 2. Wrong Bearer token on POST -> 401 Unauthorized
    let body = serde_json::to_string(&IpcRequest::Status).unwrap();
    let resp_bad_auth = send_raw_http_request(
        addr,
        &format!(
            "POST /api/v1/command HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer wrong-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(
        resp_bad_auth.starts_with("HTTP/1.1 401 Unauthorized"),
        "expected 401, got: {resp_bad_auth}"
    );
    assert_eq!(bridge.poll(|_| IpcResponse::Ok), 0);

    // 3. Missing Authorization on WebSocket Upgrade -> 401 Unauthorized
    let resp_ws_no_auth = send_raw_http_request(
        addr,
        &format!(
            "GET /ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        ),
    );
    assert!(
        resp_ws_no_auth.starts_with("HTTP/1.1 401 Unauthorized"),
        "expected 401 on WS without auth, got: {resp_ws_no_auth}"
    );

    // 4. Valid Bearer token passes through to poll()
    let handle = std::thread::spawn(move || {
        send_raw_http_request(
            addr,
            &format!(
                "GET /api/v1/status HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            ),
        )
    });
    let mut polled = 0;
    for _ in 0..50 {
        polled += bridge.poll(|_| IpcResponse::Ok);
        if polled > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(polled, 1);
    let resp_ok = handle.join().unwrap();
    assert!(
        resp_ok.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK with valid token, got: {resp_ok}"
    );
}

#[cfg(feature = "ipc")]
#[test]
fn adr0157_i4_a2_local_bridge_enforces_origin_host_and_header_bounds() {
    use std::io::Read;
    use std::net::TcpStream;
    use voxid::engine::local_bridge::{
        MAX_CONCURRENT_CONNECTIONS, MAX_HEADER_COUNT, MAX_HEADER_LINE_BYTES,
    };

    let bridge = LocalBridgeServer::start_with_token(0, Some("test-secret-token")).unwrap();
    assert_eq!(bridge.auth_token(), "test-secret-token");
    let addr = bridge.local_addr();

    // 1. Non-loopback Origin -> 403 Forbidden
    let bad_origin = send_raw_http_request(
        addr,
        &format!(
            "GET /api/v1/status HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.example\r\nAuthorization: Bearer test-secret-token\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        bad_origin.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 for bad Origin, got: {bad_origin}"
    );
    assert!(bad_origin.contains("forbidden_origin"));

    // 2. Mismatched Host -> 403 Forbidden
    let bad_host = send_raw_http_request(
        addr,
        "GET /api/v1/status HTTP/1.1\r\nHost: evil.example:8080\r\nAuthorization: Bearer test-secret-token\r\nConnection: close\r\n\r\n",
    );
    assert!(
        bad_host.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 for bad Host, got: {bad_host}"
    );
    assert!(bad_host.contains("forbidden_host"));

    // 3. Oversized header line (MAX_HEADER_LINE_BYTES + 1) -> 431
    let big_val = "a".repeat(MAX_HEADER_LINE_BYTES + 1);
    let oversized_line = send_raw_http_request(
        addr,
        &format!(
            "GET /api/v1/status HTTP/1.1\r\nHost: {addr}\r\nX-Big: {big_val}\r\nAuthorization: Bearer test-secret-token\r\n\r\n"
        ),
    );
    assert!(
        oversized_line.starts_with("HTTP/1.1 431 Request Header Fields Too Large"),
        "expected 431 for oversized header line, got: {oversized_line}"
    );

    // 4. Too many header lines (MAX_HEADER_COUNT + 1) -> 431
    let mut many_headers = format!("GET /api/v1/status HTTP/1.1\r\nHost: {addr}\r\n");
    for i in 0..MAX_HEADER_COUNT {
        many_headers.push_str(&format!("X-H-{i}: v\r\n"));
    }
    many_headers.push_str("Authorization: Bearer test-secret-token\r\n\r\n");
    let too_many = send_raw_http_request(addr, &many_headers);
    assert!(
        too_many.starts_with("HTTP/1.1 431 Request Header Fields Too Large"),
        "expected 431 for too many headers, got: {too_many}"
    );

    // 5. Invalid Content-Length -> 400 Bad Request (invalid_content_length)
    let bad_cl = send_raw_http_request(
        addr,
        &format!(
            "POST /api/v1/command HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-secret-token\r\nContent-Length: abc\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        bad_cl.starts_with("HTTP/1.1 400 Bad Request"),
        "expected 400 for invalid Content-Length, got: {bad_cl}"
    );
    assert!(bad_cl.contains("invalid_content_length"));

    // 6. Concurrent connection limit (MAX_CONCURRENT_CONNECTIONS): 33rd connection is closed immediately
    let mut held = Vec::with_capacity(MAX_CONCURRENT_CONNECTIONS);
    for _ in 0..MAX_CONCURRENT_CONNECTIONS {
        let s = TcpStream::connect(addr).unwrap();
        held.push(s);
    }
    // Give accept_loop a moment to accept all 32 sockets into handler threads.
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut overflow = TcpStream::connect(addr).unwrap();
    overflow
        .set_read_timeout(Some(std::time::Duration::from_millis(500)))
        .unwrap();
    let mut overflow_resp = String::new();
    assert!(
        matches!(overflow.read_to_string(&mut overflow_resp), Ok(0)),
        "33rd concurrent connection should be closed immediately without response, got: {overflow_resp}"
    );
    drop(held);
    assert_eq!(bridge.poll(|_| IpcResponse::Ok), 0);
}
