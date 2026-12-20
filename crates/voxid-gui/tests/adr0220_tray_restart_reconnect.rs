#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::config::VoxidConfig;
use voxid::engine::{
    EngineError, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    negotiate_hello_response, socket_file_path,
};
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::app::{BridgeEffect, VoxidApp};
use voxid_gui::bridge::{DaemonAttachPolicy, GuiEngineBridge};
use voxid_gui::degraded::DegradedAction;
use voxid_gui::tray::{
    TRAY_LABEL_RESTARTING_DAEMON, TrayAction, TrayBackend, TrayDispatchOutcome, TrayIconState,
    TrayMenuSnapshot,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir =
        PathBuf::from("/tmp").join(format!("vx220-{label}-{}-{n}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_valid_config(path: &Path) -> VoxidConfig {
    let cfg = VoxidConfig::default().normalized();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, toml::to_string_pretty(&cfg).unwrap()).unwrap();
    cfg
}

fn failing_spawner(_cfg: &Path, _rt: &Path) -> Result<(), EngineError> {
    Err(EngineError::NotRunning)
}

fn noop_spawner(_cfg: &Path, _rt: &Path) -> Result<(), EngineError> {
    Ok(())
}

fn sample_status() -> AudioEngineStatus {
    AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 64,
        estimated_latency_ms: 3.2,
        latency_metrics: voxid::ui_state::DeviceLatencyMetrics::default(),
        clock_mode: voxid::ui_state::IoClockMode::default(),
        howling_mode: voxid::config::HowlingProtectionMode::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active: false,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: None,
        config_revision: 0,
    }
}

#[derive(Default)]
struct MockTrayBackend {
    actions: VecDeque<TrayAction>,
    snapshots: Vec<TrayMenuSnapshot>,
}

impl MockTrayBackend {
    fn push_action(&mut self, action: TrayAction) {
        self.actions.push_back(action);
    }

    fn last_snapshot(&self) -> Option<&TrayMenuSnapshot> {
        self.snapshots.last()
    }
}

impl TrayBackend for MockTrayBackend {
    fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot) {
        self.snapshots.push(snapshot.clone());
    }

    fn try_recv_action(&mut self) -> Option<TrayAction> {
        self.actions.pop_front()
    }
}

fn spawn_delayed_mock_daemon(
    rt_dir: PathBuf,
    cfg: VoxidConfig,
    delay: Duration,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let sock_path = socket_file_path(&rt_dir);
    let status = sample_status();

    let handle = std::thread::spawn(move || {
        let _lock = RuntimeLock::acquire(&rt_dir).expect("acquire mock daemon lock");
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        if stop_srv.load(Ordering::Relaxed) {
            return;
        }
        let server = IpcServer::bind(&sock_path).expect("bind mock daemon socket");
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| match req {
                IpcRequest::Hello { protocol_version } => {
                    negotiate_hello_response(protocol_version, None, 0)
                }
                IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
                IpcRequest::Status => IpcResponse::Status(status.clone()),
                IpcRequest::PollTelemetry { .. } => IpcResponse::TelemetryBatch {
                    epoch: 1,
                    latest_seq: 0,
                    buckets: Vec::new(),
                },
                IpcRequest::IoDiagnostics => IpcResponse::Error {
                    code: "unsupported".to_string(),
                    message: "not implemented in mock".to_string(),
                },
                _ => IpcResponse::Ok,
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    (stop, handle)
}

#[gpui::test]
fn adr0220_i1_tray_restart_enablement_when_bridge_none(cx: &mut gpui::TestAppContext) {
    let root = temp_dir("i1-enable");
    let rt_attach = root.join("rt-attach");
    let rt_embedded = root.join("rt-embedded");
    fs::create_dir_all(&rt_attach).unwrap();
    fs::create_dir_all(&rt_embedded).unwrap();

    let cfg_attach = root.join("attach").join("config.toml");
    write_valid_config(&cfg_attach);

    let (view_attach, cx_attach) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_and_policy_for_test(
            cx,
            cfg_attach.clone(),
            rt_attach.clone(),
            DaemonAttachPolicy::AttachOrAutoStart,
            Some(failing_spawner),
        )
    });

    cx_attach.update(|_window, app| {
        let model = view_attach.read(app);
        assert!(
            model.bridge_mode().is_none(),
            "expected bridge == None after failed spawner"
        );
        let snap = model.tray_menu_snapshot();
        assert!(snap.restart_daemon_enabled);
        assert_eq!(snap.daemon_status_label, "Daemon: Disconnected");
    });

    let cfg_embedded = root.join("embedded").join("config.toml");
    fs::create_dir_all(cfg_embedded.parent().unwrap()).unwrap();
    fs::write(&cfg_embedded, "invalid = [toml\n").unwrap();

    let (view_embedded, cx_embedded) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_and_policy_for_test(
            cx,
            cfg_embedded.clone(),
            rt_embedded.clone(),
            DaemonAttachPolicy::EmbeddedOnly,
            Some(failing_spawner),
        )
    });

    view_embedded.update(cx_embedded, |app, _cx| {
        assert!(
            app.bridge_mode().is_none(),
            "expected bridge == None for invalid TOML"
        );
        let snap = app.tray_menu_snapshot();
        assert!(!snap.restart_daemon_enabled);
        assert!(!app.confirm_restart_daemon());
        assert!(!app.dispatch_effect(BridgeEffect::StartDaemonRestart));
        assert!(!app.is_bridge_reinit_in_progress());
    });

    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0220_i2_i3_tray_restart_transitions_restarting_to_running_and_dedups(
    cx: &mut gpui::TestAppContext,
) {
    let root = temp_dir("i2-i3-running");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();
    let cfg_path = root.join("config.toml");
    let cfg = write_valid_config(&cfg_path);

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_and_policy_for_test(
            cx,
            cfg_path.clone(),
            rt_dir.clone(),
            DaemonAttachPolicy::AttachOrAutoStart,
            Some(failing_spawner),
        )
    });

    // Wait-free mock daemon that holds engine.lock immediately and binds engine.sock after 150ms.
    let (stop_srv, srv_handle) =
        spawn_delayed_mock_daemon(rt_dir.clone(), cfg, Duration::from_millis(150));

    // Wait briefly so the mock daemon acquires engine.lock before RestartDaemon runs.
    let lock_deadline = Instant::now() + Duration::from_secs(2);
    while !voxid::engine::is_runtime_lock_held(&rt_dir) {
        assert!(
            Instant::now() < lock_deadline,
            "mock daemon did not acquire lock"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let mut tray = MockTrayBackend::default();
    view.update(cx, |app, _cx| {
        assert!(app.bridge_mode().is_none());
        assert!(!app.degraded_diagnosis_modal.open);
        assert!(app.degraded_diagnosis_modal.feedback.is_none());

        tray.push_action(TrayAction::RestartDaemon);
        let outcomes = app.poll_tray_backend(&mut tray);
        assert_eq!(outcomes, vec![TrayDispatchOutcome::RestartDaemonStarted]);
        assert!(app.bridge_reinit_op_id.is_some());

        let snap = tray.last_snapshot().expect("tray snapshot");
        assert_eq!(snap.daemon_status_label, "Daemon: Restarting...");
        assert_eq!(snap.restart_daemon_label, TRAY_LABEL_RESTARTING_DAEMON);
        assert!(!snap.restart_daemon_enabled);

        // Deduplication across all entry paths while reinit is in progress.
        assert_eq!(
            app.dispatch_tray_action(TrayAction::RestartDaemon),
            TrayDispatchOutcome::None
        );
        assert!(!app.dispatch_effect(BridgeEffect::StartDaemonRestart));
        assert!(!app.trigger_degraded_action(DegradedAction::RetryAudioIo));
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = view.update(cx, |app, _cx| {
            let _ = app.poll_tray_backend(&mut tray);
            app.bridge_mode().is_some() && !app.is_bridge_reinit_in_progress()
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "tray restart reconnect timed out"
        );
        std::thread::sleep(Duration::from_millis(15));
    }

    cx.update(|_window, app| {
        let model = view.read(app);
        assert!(model.bridge_mode().is_some());
        let snap = tray.last_snapshot().expect("final tray snapshot");
        assert!(
            snap.daemon_status_label.starts_with("Daemon: Running"),
            "unexpected status label: {}",
            snap.daemon_status_label
        );
        assert_ne!(snap.icon_state, TrayIconState::Disconnected);
        assert!(
            model.degraded_diagnosis_modal.feedback.is_none(),
            "closed modal feedback must not be polluted"
        );
    });

    stop_srv.store(true, Ordering::Relaxed);
    let _ = srv_handle.join();
    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0220_i3_i4_tray_restart_error_and_clean_embedded_without_creating_config(
    cx: &mut gpui::TestAppContext,
) {
    let root = temp_dir("i3-i4-err-clean");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();
    let cfg_dir = root.join("nested");
    let cfg_path = cfg_dir.join("config.toml");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(&cfg_path, "invalid = [toml\n").unwrap();

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_and_policy_for_test(
            cx,
            cfg_path.clone(),
            rt_dir.clone(),
            DaemonAttachPolicy::AttachOrAutoStart,
            Some(failing_spawner),
        )
    });

    let mut tray = MockTrayBackend::default();
    view.update(cx, |app, _cx| {
        assert!(app.bridge_mode().is_none());
        tray.push_action(TrayAction::RestartDaemon);
        let outcomes = app.poll_tray_backend(&mut tray);
        assert_eq!(outcomes, vec![TrayDispatchOutcome::RestartDaemonStarted]);
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = view.update(cx, |app, _cx| {
            let _ = app.poll_tray_backend(&mut tray);
            !app.is_bridge_reinit_in_progress()
        });
        if done {
            break;
        }
        assert!(Instant::now() < deadline, "error reinit timed out");
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|_window, app| {
        let model = view.read(app);
        assert!(model.bridge_mode().is_none());
        let snap = tray.last_snapshot().expect("error snapshot");
        assert!(
            snap.daemon_status_label.starts_with("Daemon: Error:"),
            "unexpected error status label: {}",
            snap.daemon_status_label
        );
        assert!(snap.restart_daemon_enabled);
        assert!(model.degraded_diagnosis_modal.feedback.is_none());
    });

    // Remove config.toml and its parent dir; restarting must succeed as EmbeddedInGui without recreating it.
    fs::remove_dir_all(&cfg_dir).unwrap();
    view.update(cx, |app, _cx| {
        tray.push_action(TrayAction::RestartDaemon);
        let outcomes = app.poll_tray_backend(&mut tray);
        assert_eq!(outcomes, vec![TrayDispatchOutcome::RestartDaemonStarted]);
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = view.update(cx, |app, _cx| {
            let _ = app.poll_tray_backend(&mut tray);
            app.bridge_mode().is_some() && !app.is_bridge_reinit_in_progress()
        });
        if done {
            break;
        }
        assert!(Instant::now() < deadline, "clean embedded reinit timed out");
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|_window, app| {
        let model = view.read(app);
        assert!(model.bridge_mode().is_some());
        assert_eq!(model.bridge_mode(), Some(RuntimeMode::EmbeddedInGui));
        let snap = tray.last_snapshot().expect("embedded snapshot");
        assert_eq!(snap.daemon_status_label, "Daemon: Embedded");
        assert!(!cfg_path.exists() && !cfg_dir.exists());
    });

    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0220_i4_tray_restart_while_recording_when_bridge_none(cx: &mut gpui::TestAppContext) {
    let root = temp_dir("i4-rec");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();
    let cfg_path = root.join("config.toml");
    write_valid_config(&cfg_path);

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_and_policy_for_test(
            cx,
            cfg_path.clone(),
            rt_dir.clone(),
            DaemonAttachPolicy::AttachOrAutoStart,
            Some(failing_spawner),
        )
    });

    view.update(cx, |app, _cx| {
        assert!(app.bridge_mode().is_none());
        app.state.audio_status.recording_active = true;
        app.state.audio_status.recording_elapsed_ms = 4_200;

        assert_eq!(
            app.dispatch_tray_action(TrayAction::RestartDaemon),
            TrayDispatchOutcome::ConfirmRestartWhileRecording
        );
        assert!(app.bridge_reinit_op_id.is_none());
        assert!(app.confirm_restart_daemon());
        assert!(app.bridge_reinit_op_id.is_some());
    });

    // Drain worker thread before removing temp dir.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = view.update(cx, |app, _cx| {
            let _ = app.tick_loading();
            !app.is_bridge_reinit_in_progress()
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "recording confirm reinit timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn adr0220_i5_reinit_avoids_duplicate_spawn_when_runtime_lock_held() {
    // Subcase A: lock held, socket binds before timeout -> AttachedClient, 0 spawns.
    {
        let root = temp_dir("i5-attach");
        let rt_dir = root.join("rt");
        fs::create_dir_all(&rt_dir).unwrap();
        let cfg_path = root.join("config.toml");
        let cfg = write_valid_config(&cfg_path);

        let (stop_srv, srv_handle) =
            spawn_delayed_mock_daemon(rt_dir.clone(), cfg, Duration::from_millis(100));
        let lock_deadline = Instant::now() + Duration::from_secs(2);
        while !voxid::engine::is_runtime_lock_held(&rt_dir) {
            assert!(Instant::now() < lock_deadline, "lock not acquired");
            std::thread::sleep(Duration::from_millis(5));
        }

        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_cb = Arc::clone(&spawns);
        let mut bridge = GuiEngineBridge::startup_with_policy_and_spawner(
            cfg_path,
            rt_dir,
            DaemonAttachPolicy::AttachOrAutoStart,
            Duration::from_secs(2),
            move |cfg, rt| {
                spawns_cb.fetch_add(1, Ordering::SeqCst);
                noop_spawner(cfg, rt)
            },
        )
        .expect("should attach to delayed daemon");

        assert_eq!(spawns.load(Ordering::SeqCst), 0);
        assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
        let _ = bridge.shutdown();
        stop_srv.store(true, Ordering::Relaxed);
        let _ = srv_handle.join();
        let _ = fs::remove_dir_all(&root);
    }

    // Subcase B: lock held throughout timeout -> AlreadyRunning even with AttachOrAutoStartWithFallback, 0 spawns.
    {
        let root = temp_dir("i5-already-running");
        let rt_dir = root.join("rt");
        fs::create_dir_all(&rt_dir).unwrap();
        let cfg_path = root.join("config.toml");
        write_valid_config(&cfg_path);

        let _lock = RuntimeLock::acquire(&rt_dir).expect("acquire lock");
        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_cb = Arc::clone(&spawns);
        let err = GuiEngineBridge::startup_with_policy_and_spawner(
            cfg_path,
            rt_dir,
            DaemonAttachPolicy::AttachOrAutoStartWithFallback,
            Duration::from_millis(120),
            move |cfg, rt| {
                spawns_cb.fetch_add(1, Ordering::SeqCst);
                noop_spawner(cfg, rt)
            },
        )
        .err()
        .expect("must return AlreadyRunning when lock stays held");

        assert_eq!(spawns.load(Ordering::SeqCst), 0);
        assert!(
            matches!(err, EngineError::AlreadyRunning),
            "expected AlreadyRunning, got {err:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    // Subcase C: lock held initially, then released before timeout -> NotRunning, 0 spawns.
    {
        let root = temp_dir("i5-released");
        let rt_dir = root.join("rt");
        fs::create_dir_all(&rt_dir).unwrap();
        let cfg_path = root.join("config.toml");
        write_valid_config(&cfg_path);

        let lock = RuntimeLock::acquire(&rt_dir).expect("acquire lock");
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(lock);
        });

        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_cb = Arc::clone(&spawns);
        let err = GuiEngineBridge::startup_with_policy_and_spawner(
            cfg_path,
            rt_dir,
            DaemonAttachPolicy::AttachOrAutoStart,
            Duration::from_millis(200),
            move |cfg, rt| {
                spawns_cb.fetch_add(1, Ordering::SeqCst);
                noop_spawner(cfg, rt)
            },
        )
        .err()
        .expect("must return NotRunning after lock release without socket");

        let _ = releaser.join();
        assert_eq!(spawns.load(Ordering::SeqCst), 0);
        assert!(
            matches!(err, EngineError::NotRunning),
            "expected NotRunning, got {err:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
