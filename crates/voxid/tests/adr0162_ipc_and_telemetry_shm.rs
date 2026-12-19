#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use voxid::engine::{
    IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, IpcServer, PeerCredentials,
    TELEMETRY_SHM_CAPACITY, TelemetryHistoryBuffer, TelemetryShmReader, TelemetryShmWriter,
    current_euid, default_telemetry_shm_name, negotiate_hello_response, read_peer_credentials,
    send_ipc_request, socket_file_path,
};
use voxid::ui_state::{ChannelId, WaveformBucket};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx162-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_bucket(channel: u32, seq: u64, clipped: bool) -> WaveformBucket {
    let v = (seq as f32) * 0.001;
    WaveformBucket {
        channel_id: ChannelId(channel),
        seq,
        peak_l_linear: v,
        peak_r_linear: v + 0.1,
        rms_l_linear: v * 0.5,
        rms_r_linear: v * 0.6,
        true_peak_dbtp: -6.0 + (seq % 10) as f32,
        lufs_momentary: -18.0 + (seq % 5) as f32,
        clipped,
    }
}

#[test]
fn adr0162_i2_a2_ipc_permissions_peer_cred_and_hello_negotiation() {
    // 1. Default telemetry SHM name strictly respects macOS 31-byte limit even for u32::MAX.
    let name_max = default_telemetry_shm_name(u32::MAX);
    assert!(
        name_max.len() < 31,
        "telemetry shm name must be < 31 bytes, got {} ({name_max})",
        name_max.len()
    );
    let my_uid = current_euid();
    assert_eq!(
        default_telemetry_shm_name(my_uid),
        format!("/voxid-telemetry-{my_uid}-v1")
    );

    // 2. Directory mode 0o700 and socket mode 0o600.
    let dir = temp_dir("ipc-perms");
    let rt_dir = dir.join("rt");
    let sock_path = socket_file_path(&rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind IpcServer");

    let dir_mode = fs::metadata(&rt_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        dir_mode, 0o700,
        "runtime_dir must be 0o700, got {dir_mode:o}"
    );
    let sock_mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        sock_mode, 0o600,
        "engine.sock must be 0o600, got {sock_mode:o}"
    );

    // 3. Real peer credential check accepts same UID and negotiates Hello version.
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = Arc::clone(&calls);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let sock_srv = sock_path.clone();

    let server_thread = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                calls_srv.fetch_add(1, Ordering::SeqCst);
                match req {
                    IpcRequest::Hello { protocol_version } => negotiate_hello_response(
                        protocol_version,
                        Some("/voxid-telemetry-test-v1".to_string()),
                        7,
                    ),
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(sock_srv);
    });

    // Matching Hello succeeds.
    let ok_resp = send_ipc_request(
        &sock_path,
        &IpcRequest::Hello {
            protocol_version: IPC_PROTOCOL_VERSION,
        },
    )
    .expect("hello request");
    assert_eq!(
        ok_resp,
        IpcResponse::Hello {
            protocol_version: IPC_PROTOCOL_VERSION,
            engine_version: voxid::VERSION.to_string(),
            shm_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION,
            telemetry_shm_name: Some("/voxid-telemetry-test-v1".to_string()),
            config_revision: 7,
        }
    );

    // Mismatched Hello returns protocol_mismatch error.
    let mismatch_resp = send_ipc_request(
        &sock_path,
        &IpcRequest::Hello {
            protocol_version: IPC_PROTOCOL_VERSION + 1,
        },
    )
    .expect("mismatch hello request");
    match mismatch_resp {
        IpcResponse::Error { code, .. } => assert_eq!(code, "protocol_mismatch"),
        other => panic!("expected protocol_mismatch error, got {other:?}"),
    }

    stop.store(true, Ordering::Relaxed);
    server_thread.join().unwrap();

    // 4. Spoofed mismatched UID is rejected WITHOUT calling handler.
    let sock_path2 = dir.join("rt2").join("engine.sock");
    let server2 = IpcServer::bind(&sock_path2).expect("bind second server");
    let bogus_uid = my_uid.wrapping_add(1);
    let handler_calls = Arc::new(AtomicUsize::new(0));
    let handler_calls_srv = Arc::clone(&handler_calls);
    let sock2_client = sock_path2.clone();

    let client_thread = std::thread::spawn(move || {
        // Real OS credentials read succeeds on connected client.
        let stream = std::os::unix::net::UnixStream::connect(&sock2_client).unwrap();
        let creds = read_peer_credentials(&stream).unwrap();
        assert_eq!(creds.uid, my_uid);
        // Attempt sending request; server should close without replying.
        let _ = send_ipc_request(
            &sock2_client,
            &IpcRequest::Hello {
                protocol_version: IPC_PROTOCOL_VERSION,
            },
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut seen_accepts = 0usize;
    while seen_accepts < 1 && std::time::Instant::now() < deadline {
        seen_accepts += server2
            .poll_with_peer_reader(
                |_| {
                    Ok(PeerCredentials {
                        uid: bogus_uid,
                        pid: Some(99999),
                    })
                },
                &mut |_req| {
                    handler_calls_srv.fetch_add(1, Ordering::SeqCst);
                    IpcResponse::Ok
                },
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    client_thread.join().unwrap();
    assert_eq!(
        handler_calls.load(Ordering::SeqCst),
        0,
        "handler must never be invoked for mismatched peer UID"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0162_i4_telemetry_shm_empty_single_exact_and_overflow() {
    let dir = temp_dir("shm-ring");
    let path = dir.join("telemetry.shm");

    let mut writer = TelemetryShmWriter::create_file(&path).expect("create telemetry file");
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o600,
        "telemetry shm file must be 0o600, got {mode:o}"
    );

    let mut r1 = TelemetryShmReader::open_file(&path).expect("open reader 1");
    let mut r2 = TelemetryShmReader::open_file(&path).expect("open reader 2");

    // Empty ring: both readers get 0 buckets and last_seq stays 0.
    let mut got1 = Vec::new();
    let mut got2 = Vec::new();
    assert_eq!(r1.drain_into(|b| got1.push(b)), 0);
    assert_eq!(r2.drain_into(|b| got2.push(b)), 0);
    assert_eq!(r1.last_seq(), 0);
    assert_eq!(r2.last_seq(), 0);

    // Single item: both readers independently read the exact bucket.
    let b0 = make_bucket(3, 0, true);
    assert_eq!(writer.push(b0), 0);
    r1.drain_into(|b| got1.push(b));
    r2.drain_into(|b| got2.push(b));
    assert_eq!(got1, vec![b0]);
    assert_eq!(got2, vec![b0]);
    assert_eq!(r1.last_seq(), 1);
    assert_eq!(r2.last_seq(), 1);

    // Exact capacity (4096 total on a fresh ring): both readers get all 4096 in order.
    let path_exact = dir.join("telemetry-exact.shm");
    let mut w_exact = TelemetryShmWriter::create_file(&path_exact).unwrap();
    let mut e1 = TelemetryShmReader::open_file(&path_exact).unwrap();
    let mut e2 = TelemetryShmReader::open_file(&path_exact).unwrap();
    for i in 0..TELEMETRY_SHM_CAPACITY as u64 {
        w_exact.push(make_bucket(1, i, i % 100 == 0));
    }
    let mut ev1 = Vec::new();
    let mut ev2 = Vec::new();
    e1.drain_into(|b| ev1.push(b));
    e2.drain_into(|b| ev2.push(b));
    assert_eq!(ev1.len(), TELEMETRY_SHM_CAPACITY);
    assert_eq!(ev1, ev2);
    assert_eq!(ev1.first().unwrap().seq, 0);
    assert_eq!(ev1.last().unwrap().seq, (TELEMETRY_SHM_CAPACITY - 1) as u64);

    // Overflow (capacity + 1 = 4097 writes before read): reader skips seq 0 and reads 1..4097.
    let path_ov = dir.join("telemetry-overflow.shm");
    let mut w_ov = TelemetryShmWriter::create_file(&path_ov).unwrap();
    let mut o1 = TelemetryShmReader::open_file(&path_ov).unwrap();
    for i in 0..=(TELEMETRY_SHM_CAPACITY as u64) {
        w_ov.push(make_bucket(2, i, false));
    }
    let mut ov = Vec::new();
    o1.drain_into(|b| ov.push(b));
    assert_eq!(ov.len(), TELEMETRY_SHM_CAPACITY);
    assert_eq!(ov.first().unwrap().seq, 1);
    assert_eq!(ov.last().unwrap().seq, TELEMETRY_SHM_CAPACITY as u64);

    // Also verify PollTelemetry history buffer semantics.
    let mut hist = TelemetryHistoryBuffer::new(1, 4);
    for i in 0..5 {
        hist.push(make_bucket(0, i, false));
    }
    let (epoch, latest, polled) = hist.poll(1, 2, 10);
    assert_eq!(epoch, 1);
    assert_eq!(latest, 5);
    assert_eq!(
        polled.iter().map(|b| b.seq).collect::<Vec<_>>(),
        vec![2, 3, 4]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0162_i4_telemetry_shm_epoch_change_resets_reader() {
    let dir = temp_dir("shm-epoch");
    let path = dir.join("telemetry.shm");

    let mut writer = TelemetryShmWriter::create_file(&path).unwrap();
    let epoch1 = writer.epoch();
    let mut reader = TelemetryShmReader::open_file(&path).unwrap();

    writer.push(make_bucket(1, 0, false));
    writer.push(make_bucket(1, 1, false));
    let mut batch1 = Vec::new();
    reader.drain_into(|b| batch1.push(b));
    assert_eq!(batch1.len(), 2);
    assert_eq!(reader.last_seq(), 2);
    assert_eq!(reader.last_epoch(), epoch1);

    // Simulate daemon restart on the same mapping with a new epoch and PID.
    let epoch2 = writer.restart_epoch(std::process::id().wrapping_add(42));
    assert!(epoch2 > epoch1);
    let new_bucket = make_bucket(9, 0, true);
    writer.push(new_bucket);

    let mut batch2 = Vec::new();
    reader.drain_into(|b| batch2.push(b));
    assert_eq!(reader.last_epoch(), epoch2);
    assert_eq!(reader.last_seq(), 1);
    assert_eq!(batch2, vec![new_bucket]);

    let _ = fs::remove_dir_all(&dir);
}
