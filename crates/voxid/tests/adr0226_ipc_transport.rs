//! root ADR 0226 `I11`-`I14`: the engine IPC transport (Unix domain socket or
//! Windows named pipe), `engine.lock`, the per-runtime-directory endpoint, and
//! the telemetry shared memory behave the same on every OS.
#![cfg(all(any(unix, windows), feature = "ipc"))]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::engine::{
    EngineError, HelloFailure, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, IpcServer,
    PeerCredentials, PeerUserId, PersistentIpcClient, RuntimeLock, TELEMETRY_SHM_CAPACITY,
    TelemetryShmReader, TelemetryShmWriter, engine_endpoint, negotiate_hello_response,
    send_ipc_request,
};
use voxid::telemetry::{ChannelId, WaveformBucket};

fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = std::env::temp_dir().join(format!(
        "vx226-{label}-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn foreign_identity() -> PeerUserId {
    #[cfg(unix)]
    {
        voxid::engine::current_euid().wrapping_add(1)
    }
    #[cfg(windows)]
    {
        // NT AUTHORITY\SYSTEM: never the test user.
        "S-1-5-18".to_string()
    }
}

/// Serves `server` on a thread until `stop` is set.
fn serve(server: IpcServer, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<IpcServer> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let _ = server.poll(|req| match req {
                IpcRequest::Hello { protocol_version } => {
                    negotiate_hello_response(protocol_version, None, 0)
                }
                _ => IpcResponse::Ok,
            });
            let _ = server.wait_for_readiness(Duration::from_millis(10), None);
        }
        server
    })
}

#[test]
fn adr0226_i11_rejects_foreign_peer() {
    let dir = temp_dir("i11");
    let endpoint = engine_endpoint(&dir.join("rt"));
    let server = IpcServer::bind(&endpoint).expect("bind");
    let handler_calls = Arc::new(AtomicUsize::new(0));

    let client_endpoint = endpoint.clone();
    let client = std::thread::spawn(move || {
        send_ipc_request(
            &client_endpoint,
            &IpcRequest::Hello {
                protocol_version: IPC_PROTOCOL_VERSION,
            },
        )
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    while !client.is_finished() && Instant::now() < deadline {
        let calls = Arc::clone(&handler_calls);
        server
            .poll_with_peer_reader(
                |_| {
                    Ok(PeerCredentials {
                        uid: foreign_identity(),
                        pid: Some(1),
                    })
                },
                &mut |_req| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    IpcResponse::Ok
                },
            )
            .expect("poll");
        std::thread::sleep(Duration::from_millis(5));
    }
    let result = client.join().expect("client thread");
    assert!(
        result.is_err(),
        "a foreign peer must be disconnected without a response, got {result:?}"
    );
    assert_eq!(handler_calls.load(Ordering::SeqCst), 0);
    assert_eq!(server.accept_count(), 0, "rejected peers are not accepted");

    // The real OS identity check accepts a peer of the same user.
    let stop = Arc::new(AtomicBool::new(false));
    let handle = serve(server, Arc::clone(&stop));
    let resp = send_ipc_request(
        &endpoint,
        &IpcRequest::Hello {
            protocol_version: IPC_PROTOCOL_VERSION,
        },
    );
    stop.store(true, Ordering::Relaxed);
    let server = handle.join().unwrap();
    assert!(matches!(resp, Ok(IpcResponse::Hello { .. })), "{resp:?}");
    assert_eq!(server.accept_count(), 1);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0226_i12_second_lock_is_already_running() {
    let dir = temp_dir("i12");
    let rt = dir.join("rt");
    let first = RuntimeLock::acquire(&rt).expect("first lock");
    assert!(voxid::engine::is_runtime_lock_held(&rt));
    match RuntimeLock::acquire(&rt) {
        Err(EngineError::AlreadyRunning) => {}
        other => panic!("expected AlreadyRunning, got {other:?}"),
    }
    drop(first);
    let again = RuntimeLock::acquire(&rt).expect("lock after release");
    drop(again);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0226_i13_endpoints_differ_per_runtime_dir() {
    let dir = temp_dir("i13");
    let a = engine_endpoint(&dir.join("a"));
    let b = engine_endpoint(&dir.join("b"));
    assert_ne!(a, b);
    assert_eq!(
        a,
        engine_endpoint(&dir.join("a")),
        "endpoint is deterministic"
    );

    let stop = Arc::new(AtomicBool::new(false));
    let sa = serve(IpcServer::bind(&a).expect("bind a"), Arc::clone(&stop));
    let sb = serve(IpcServer::bind(&b).expect("bind b"), Arc::clone(&stop));
    let hello = IpcRequest::Hello {
        protocol_version: IPC_PROTOCOL_VERSION,
    };
    let ra = send_ipc_request(&a, &hello);
    let rb = send_ipc_request(&b, &hello);
    stop.store(true, Ordering::Relaxed);
    drop(sa.join().unwrap());
    drop(sb.join().unwrap());
    assert!(matches!(ra, Ok(IpcResponse::Hello { .. })), "{ra:?}");
    assert!(matches!(rb, Ok(IpcResponse::Hello { .. })), "{rb:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn adr0226_i13_windows_pipe_name_uses_sid_and_runtime_dir_hash() {
    let name = voxid::engine::ipc::transport::engine_pipe_name(
        "S-1-5-21-1-2-3-1001",
        std::path::Path::new(r"C:\Users\a\AppData\Local\voxid\run"),
    );
    assert!(name.starts_with(r"\\.\pipe\voxid-engine-S-1-5-21-1-2-3-1001-"));
    let hash = name.rsplit('-').next().unwrap();
    assert_eq!(hash.len(), 16);
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
}

fn bucket(i: u64) -> WaveformBucket {
    WaveformBucket {
        channel_id: ChannelId((i % 7) as u32),
        seq: 0,
        peak_l_linear: i as f32,
        peak_r_linear: 0.5,
        rms_l_linear: 0.25,
        rms_r_linear: 0.125,
        true_peak_dbtp: -1.0,
        lufs_momentary: -23.0,
        clipped: i.is_multiple_of(2),
    }
}

fn telemetry_spec(label: &str) -> (String, PathBuf) {
    let dir = temp_dir(label);
    #[cfg(windows)]
    let spec = format!(
        "Local\\voxid-telemetry-test-{}-{}",
        std::process::id(),
        dir.file_name().unwrap().to_string_lossy()
    );
    #[cfg(unix)]
    let spec = format!("file:{}", dir.join("telemetry.shm").display());
    (spec, dir)
}

#[test]
fn adr0226_i14_telemetry_shm_roundtrip() {
    let cap = TELEMETRY_SHM_CAPACITY as u64;
    for (count, expected) in [(0u64, 0u64), (1, 1), (cap, cap), (cap + 1, cap)] {
        let (spec, dir) = telemetry_spec("i14");
        let mut writer = TelemetryShmWriter::create_from_spec(&spec).expect("writer");
        let mut reader = TelemetryShmReader::open_from_spec(&writer.shm_name()).expect("reader");
        for i in 0..count {
            writer.push(bucket(i));
        }
        let mut got = Vec::new();
        reader.drain_into(|b| got.push(b));
        assert_eq!(got.len() as u64, expected, "count={count}");
        let first = count - expected;
        for (k, b) in got.iter().enumerate() {
            let i = first + k as u64;
            assert_eq!(b.seq, i, "order for count={count}");
            assert_eq!(b.peak_l_linear, i as f32);
            assert_eq!(b.clipped, i.is_multiple_of(2));
        }
        drop(reader);
        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Waiting for a daemon may continue after a missing or silent daemon (root ADR 0226 section 1).
#[test]
fn adr0226_i6_hello_without_an_answer_is_unanswered() {
    let dir = temp_dir("i6h");
    let mut client = PersistentIpcClient::new(engine_endpoint(&dir))
        .with_timeouts(Duration::from_millis(50), Duration::from_millis(50));
    assert_eq!(
        client.try_hello(),
        Err(HelloFailure::Unanswered(EngineError::NotRunning)),
        "no endpoint"
    );

    let silent = IpcServer::bind(engine_endpoint(&dir)).expect("bind endpoint");
    let failure = client.try_hello().expect_err("the server never answers");
    assert!(
        matches!(failure, HelloFailure::Unanswered(EngineError::Ipc(_))),
        "got {failure:?}"
    );
    drop(silent);
    let _ = std::fs::remove_dir_all(&dir);
}
