#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, EngineError, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, IpcServer,
    RuntimeLock, RuntimeMode, TelemetryShmWriter, commit_config_on_runtime,
    negotiate_hello_response, send_ipc_request, socket_file_path,
};
use voxid::fs as vfs;
use voxid::ui_state::{ChannelId, WaveformBucket};
use voxid_gui::bridge::{DaemonAttachPolicy, GuiEngineBridge, resolve_daemon_attach_policy};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx162g-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Stream"));
    cfg
}

fn spawn_mock_daemon(
    rt_dir: &Path,
    cfg: VoxidConfig,
    shm_spec: Option<String>,
) -> (
    Arc<Mutex<AudioEngineRuntime>>,
    Arc<AtomicBool>,
    Arc<AtomicUsize>,
    std::thread::JoinHandle<()>,
) {
    let _lock = RuntimeLock::acquire(rt_dir).expect("acquire lock");
    let sock_path = socket_file_path(rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind server");
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let rt_srv = Arc::clone(&runtime);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let shutdown_count = Arc::new(AtomicUsize::new(0));
    let shutdown_srv = Arc::clone(&shutdown_count);

    let handle = std::thread::spawn(move || {
        let _keep_lock = _lock;
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                let mut rt = rt_srv.lock().unwrap();
                match req {
                    IpcRequest::Hello { protocol_version } => negotiate_hello_response(
                        protocol_version,
                        shm_spec.clone(),
                        rt.config_revision(),
                    ),
                    IpcRequest::Status => IpcResponse::Status(rt.status()),
                    IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                    IpcRequest::LiveCommit(payload) => {
                        match voxid::engine::apply_live_commit_on_runtime(&mut rt, &payload, None) {
                            Ok(Ok(ack)) => IpcResponse::Ack(ack),
                            Ok(Err(mm)) => IpcResponse::RevisionMismatch(mm),
                            Err(err) => IpcResponse::Error {
                                code: "live_commit_failed".to_string(),
                                message: err.to_string(),
                            },
                        }
                    }
                    IpcRequest::CommitConfig { config } => {
                        match commit_config_on_runtime(&mut rt, *config, None) {
                            Ok(_) => IpcResponse::Config(rt.config().clone()),
                            Err(err) => IpcResponse::Error {
                                code: "commit_failed".to_string(),
                                message: err.to_string(),
                            },
                        }
                    }
                    IpcRequest::Shutdown => {
                        shutdown_srv.fetch_add(1, Ordering::SeqCst);
                        IpcResponse::Ok
                    }
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    (runtime, stop, shutdown_count, handle)
}

#[test]
fn adr0162_i3_a3_attached_client_detach_keeps_daemon_alive() {
    let dir = temp_dir("detach");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let cfg = sample_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let (daemon_rt, stop, shutdown_count, handle) = spawn_mock_daemon(&rt_dir, cfg.clone(), None);

    {
        let mut attached = GuiEngineBridge::startup_with_policy_and_spawner(
            cfg_path.clone(),
            rt_dir.clone(),
            DaemonAttachPolicy::AttachOrAutoStart,
            Duration::from_secs(1),
            |_, _| Err(EngineError::Ipc("should not spawn".to_string())),
        )
        .unwrap();
        assert_eq!(attached.mode(), RuntimeMode::AttachedClient);

        let mut next = cfg.clone();
        next.inputs[0].gain_db = -6.0;
        attached.commit(next.clone()).unwrap();
        assert_eq!(
            attached.config_revision(),
            daemon_rt.lock().unwrap().config_revision()
        );
        assert_eq!(daemon_rt.lock().unwrap().config().inputs[0].gain_db, -6.0);

        // Explicit shutdown + Drop must NEVER send IpcRequest::Shutdown.
        attached.shutdown().unwrap();
    }

    assert_eq!(
        shutdown_count.load(Ordering::SeqCst),
        0,
        "AttachedClient shutdown/drop must never send IpcRequest::Shutdown"
    );

    let sock_path = socket_file_path(&rt_dir);
    let st = send_ipc_request(&sock_path, &IpcRequest::Status).unwrap();
    match st {
        IpcResponse::Status(s) => assert!(s.running, "daemon must remain running"),
        other => panic!("expected Status, got {other:?}"),
    }

    // Reconnecting GUI sees the updated config and revision immediately.
    let mut reattached = GuiEngineBridge::startup_with_policy_and_spawner(
        cfg_path,
        rt_dir,
        DaemonAttachPolicy::AttachOrAutoStart,
        Duration::from_secs(1),
        |_, _| Err(EngineError::Ipc("should not spawn".to_string())),
    )
    .unwrap();
    assert_eq!(reattached.mode(), RuntimeMode::AttachedClient);
    assert_eq!(reattached.config().inputs[0].gain_db, -6.0);
    assert_eq!(
        reattached.config_revision(),
        daemon_rt.lock().unwrap().config_revision()
    );

    // Explicit stop_engine_and_shutdown DOES send IpcRequest::Shutdown.
    reattached.stop_engine_and_shutdown().unwrap();
    assert_eq!(shutdown_count.load(Ordering::SeqCst), 1);

    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0162_i4_a3_attached_client_receives_live_waveform_buckets() {
    let dir = temp_dir("waveform");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let shm_path = dir.join("telemetry.shm");
    let cfg = sample_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let mut writer = TelemetryShmWriter::create_file(&shm_path).unwrap();
    let shm_spec = format!("file:{}", shm_path.display());

    let (_daemon_rt, stop, _shutdown_count, handle) =
        spawn_mock_daemon(&rt_dir, cfg, Some(shm_spec));

    let mut attached = GuiEngineBridge::startup_with_policy_and_spawner(
        cfg_path,
        rt_dir,
        DaemonAttachPolicy::AttachOrAutoStart,
        Duration::from_secs(1),
        |_, _| Err(EngineError::Ipc("should not spawn".to_string())),
    )
    .unwrap();
    assert_eq!(attached.mode(), RuntimeMode::AttachedClient);

    let expected = vec![
        WaveformBucket {
            channel_id: ChannelId(0),
            seq: 0,
            peak_l_linear: 0.25,
            peak_r_linear: 0.5,
            rms_l_linear: 0.1,
            rms_r_linear: 0.2,
            true_peak_dbtp: -6.0,
            lufs_momentary: -18.0,
            clipped: false,
        },
        WaveformBucket {
            channel_id: ChannelId(1),
            seq: 1,
            peak_l_linear: 0.9,
            peak_r_linear: 0.95,
            rms_l_linear: 0.6,
            rms_r_linear: 0.7,
            true_peak_dbtp: -0.5,
            lufs_momentary: -9.0,
            clipped: true,
        },
    ];
    for b in &expected {
        writer.push(*b);
    }

    let mut received = Vec::new();
    attached.drain_waveform_buckets(|b| received.push(b));
    assert_eq!(received, expected);

    attached.shutdown().unwrap();
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0162_i5_a4_autostart_embedded_flag_and_mismatch_policy() {
    assert_eq!(
        resolve_daemon_attach_policy(true, false, None),
        DaemonAttachPolicy::EmbeddedOnly
    );
    assert_eq!(
        resolve_daemon_attach_policy(false, false, Some("1")),
        DaemonAttachPolicy::EmbeddedOnly
    );
    assert_eq!(
        resolve_daemon_attach_policy(false, true, None),
        DaemonAttachPolicy::AttachOrAutoStartWithFallback
    );
    assert_eq!(
        resolve_daemon_attach_policy(false, false, None),
        DaemonAttachPolicy::AttachOrAutoStart
    );

    let dir = temp_dir("policy");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let cfg = sample_config();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    // 1. Auto-start spawns daemon when not running and attaches as AttachedClient.
    let spawn_holder = Arc::new(Mutex::new(None));
    let holder_cb = Arc::clone(&spawn_holder);
    let rt_cb = rt_dir.clone();
    let cfg_cb = cfg.clone();
    let mut autostarted = GuiEngineBridge::startup_with_policy_and_spawner(
        cfg_path.clone(),
        rt_dir.clone(),
        DaemonAttachPolicy::AttachOrAutoStart,
        Duration::from_secs(3),
        move |_c, _r| {
            let spawned = spawn_mock_daemon(&rt_cb, cfg_cb, None);
            *holder_cb.lock().unwrap() = Some(spawned);
            Ok(())
        },
    )
    .expect("autostart attaches");
    assert_eq!(autostarted.mode(), RuntimeMode::AttachedClient);
    autostarted.shutdown().unwrap();
    if let Some((_rt, stop, _cnt, handle)) = spawn_holder.lock().unwrap().take() {
        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
    }

    // 2. --embedded launches EmbeddedInGui directly.
    let emb_rt = dir.join("rt-emb");
    let mut embedded = GuiEngineBridge::startup_with_policy(
        cfg_path.clone(),
        emb_rt,
        DaemonAttachPolicy::EmbeddedOnly,
    )
    .unwrap();
    assert_eq!(embedded.mode(), RuntimeMode::EmbeddedInGui);
    embedded.shutdown().unwrap();

    // 3. Protocol mismatch MUST NOT fall back to EmbeddedInGui even under fallback policy.
    let mm_rt = dir.join("rt-mismatch");
    let mm_sock = socket_file_path(&mm_rt);
    let mm_server = IpcServer::bind(&mm_sock).unwrap();
    let mm_stop = Arc::new(AtomicBool::new(false));
    let mm_stop_srv = Arc::clone(&mm_stop);
    let mm_thread = std::thread::spawn(move || {
        while !mm_stop_srv.load(Ordering::Relaxed) {
            let _ = mm_server.poll(|req| match req {
                IpcRequest::Hello { .. } => IpcResponse::Hello {
                    protocol_version: IPC_PROTOCOL_VERSION + 99,
                    engine_version: "9.9.9".to_string(),
                    shm_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION,
                    telemetry_shm_name: None,
                    config_revision: 0,
                },
                _ => IpcResponse::Ok,
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let err = GuiEngineBridge::startup_with_policy_and_spawner(
        cfg_path.clone(),
        mm_rt,
        DaemonAttachPolicy::AttachOrAutoStartWithFallback,
        Duration::from_millis(200),
        |_, _| panic!("must not auto-start on protocol mismatch"),
    )
    .err()
    .expect("protocol mismatch must error");
    assert!(
        matches!(err, EngineError::ProtocolMismatch { .. }),
        "expected ProtocolMismatch, got {err:?}"
    );
    mm_stop.store(true, Ordering::Relaxed);
    mm_thread.join().unwrap();

    // 4. AttachOrAutoStart fails (does not fall back) if auto-start fails.
    let fail_rt = dir.join("rt-fail");
    let fail_err = GuiEngineBridge::startup_with_policy_and_spawner(
        cfg_path,
        fail_rt,
        DaemonAttachPolicy::AttachOrAutoStart,
        Duration::from_millis(100),
        |_, _| Err(EngineError::Ipc("spawn disabled".to_string())),
    );
    assert!(fail_err.is_err());

    let _ = fs::remove_dir_all(&dir);
}
