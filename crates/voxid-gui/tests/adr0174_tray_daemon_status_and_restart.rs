#![cfg(not(target_arch = "wasm32"))]

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{AppContext, TestAppContext};
use voxid::engine::RuntimeMode;
use voxid::io::OsOutputMuteBackend;
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{DaemonRestartController, DaemonRestartError, DaemonRestartOutcome};
use voxid_gui::tray::{
    DaemonLifecycleState, TRAY_LABEL_RESTART_DAEMON, TRAY_LABEL_RESTARTING_DAEMON,
    TRAY_MENU_ID_RESTART_DAEMON, TrayAction, TrayDispatchOutcome, TrayIconState, TrayStatusInputs,
    build_tray_menu_snapshot, format_daemon_status_row, map_menu_id_to_action,
};

fn base_status() -> AudioEngineStatus {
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
        recording_start_path: None,
        recording_error: None,
        config_revision: 0,
    }
}

#[derive(Clone)]
struct MockRestartController {
    calls: Arc<AtomicUsize>,
    delay: Duration,
    result: Arc<Mutex<Result<(), String>>>,
    on_restart: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl MockRestartController {
    fn new(delay: Duration) -> (Self, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                calls: Arc::clone(&calls),
                delay,
                result: Arc::new(Mutex::new(Ok(()))),
                on_restart: None,
            },
            calls,
        )
    }

    fn with_hook(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_restart = Some(Arc::new(hook));
        self
    }
}

impl DaemonRestartController for MockRestartController {
    fn restart_and_wait(
        &self,
        _: &Path,
        _: &Path,
        _: Option<voxid::daemon::ExpectedDaemon>,
    ) -> Result<(), DaemonRestartError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        if let Some(hook) = &self.on_restart {
            hook();
        }
        self.result.lock().unwrap().clone().map_err(Into::into)
    }
}

#[derive(Clone)]
struct MockOsMuteBackend {
    state: Arc<Mutex<bool>>,
}

impl MockOsMuteBackend {
    fn new(initial: bool) -> (Self, Arc<Mutex<bool>>) {
        let state = Arc::new(Mutex::new(initial));
        (
            Self {
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

impl OsOutputMuteBackend for MockOsMuteBackend {
    fn default_output_uid(&self) -> Option<String> {
        Some("mock-speaker".to_string())
    }

    fn is_mute_settable(&self, uid: &str) -> bool {
        uid == "mock-speaker"
    }

    fn get_mute(&self, _uid: &str) -> Result<bool, String> {
        Ok(*self.state.lock().unwrap())
    }

    fn set_mute(&self, _uid: &str, muted: bool) -> Result<(), String> {
        *self.state.lock().unwrap() = muted;
        Ok(())
    }
}

#[test]
fn adr0174_i1_a1_format_daemon_status_row_boundaries() {
    assert_eq!(
        format_daemon_status_row(&DaemonLifecycleState::Running { pid: Some(1234) }),
        "Daemon: Running (PID 1234)"
    );
    assert_eq!(
        format_daemon_status_row(&DaemonLifecycleState::Running { pid: None }),
        "Daemon: Running"
    );
    assert_eq!(
        format_daemon_status_row(&DaemonLifecycleState::Stopped),
        "Daemon: Stopped"
    );
    assert_eq!(
        format_daemon_status_row(&DaemonLifecycleState::Restarting),
        "Daemon: Restarting..."
    );
    assert_eq!(
        format_daemon_status_row(&DaemonLifecycleState::Embedded),
        "Daemon: Embedded"
    );
    assert_eq!(
        format_daemon_status_row(&DaemonLifecycleState::Disconnected),
        "Daemon: Disconnected"
    );

    // Empty error message -> no trailing colon.
    let empty_err = format_daemon_status_row(&DaemonLifecycleState::Error {
        message: String::new(),
    });
    assert_eq!(empty_err, "Daemon: Error");
    assert!(!empty_err.contains('\n') && !empty_err.contains('\r'));

    // Multi-line error message -> normalized to single line.
    let multiline = format_daemon_status_row(&DaemonLifecycleState::Error {
        message: "a\nb\r\nc".to_string(),
    });
    assert_eq!(multiline, "Daemon: Error: a b c");
    assert!(!multiline.contains('\n') && !multiline.contains('\r'));

    // Overlong error message -> suffix truncated to <= 64 chars ending with "...".
    let long = format_daemon_status_row(&DaemonLifecycleState::Error {
        message: "x".repeat(200),
    });
    let suffix = long.strip_prefix("Daemon: Error: ").expect("error prefix");
    assert_eq!(suffix.chars().count(), 64);
    assert!(suffix.ends_with("..."));
    assert!(!long.contains('\n') && !long.contains('\r'));

    // Menu ID mapping includes restart_daemon.
    assert_eq!(
        map_menu_id_to_action(TRAY_MENU_ID_RESTART_DAEMON),
        Some(TrayAction::RestartDaemon)
    );
}

#[test]
fn adr0174_i2_a1_restart_and_quit_enablement_matrix() {
    let st = base_status();
    let states = [
        DaemonLifecycleState::Running { pid: Some(42) },
        DaemonLifecycleState::Stopped,
        DaemonLifecycleState::Restarting,
        DaemonLifecycleState::Embedded,
        DaemonLifecycleState::Disconnected,
        DaemonLifecycleState::Error {
            message: "boom".to_string(),
        },
    ];
    let modes = [
        RuntimeMode::AttachedClient,
        RuntimeMode::AttachedClient,
        RuntimeMode::WasmInProcess,
    ];

    for mode in modes {
        for state in &states {
            let snap = build_tray_menu_snapshot(TrayStatusInputs {
                daemon_connected: state.is_connected(),
                daemon_lifecycle: state,
                degraded: false,
                master_bypass: false,
                os_muted: false,
                window_visible: true,
                tray_resident: false,
                runtime_mode: mode,
                status: Some(&st),
                cpu_usage_pct: Some(1.0),
            });
            let is_restarting = matches!(state, DaemonLifecycleState::Restarting);
            let expected_restart_enabled = mode == RuntimeMode::AttachedClient && !is_restarting;
            assert_eq!(
                snap.restart_daemon_enabled, expected_restart_enabled,
                "mode={mode:?} state={state:?}"
            );
            assert_eq!(
                snap.restart_daemon_label,
                if is_restarting {
                    TRAY_LABEL_RESTARTING_DAEMON
                } else {
                    TRAY_LABEL_RESTART_DAEMON
                },
                "mode={mode:?} state={state:?}"
            );
            if is_restarting {
                assert!(
                    !snap.quit_gui_enabled,
                    "quit_gui_enabled must be false while restarting"
                );
                assert_eq!(snap.icon_state, TrayIconState::Disconnected);
            }
        }
    }
}

#[cfg(unix)]
#[gpui::test]
fn adr0174_i3_a1_restart_while_recording_requests_confirmation(cx: &mut TestAppContext) {
    use std::fs;
    use std::path::PathBuf;
    use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
    use voxid::engine::{
        AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
        negotiate_hello_response, socket_file_path,
    };
    use voxid::fs as vfs;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx174-i3-{}-{nanos}", std::process::id()));
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Stream"));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let lock = RuntimeLock::acquire(&rt_dir).expect("acquire lock");
    let sock_path = socket_file_path(&rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind server");
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let rt_srv = Arc::clone(&runtime);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let recording_live = Arc::new(AtomicBool::new(true));
    let rec_srv = Arc::clone(&recording_live);

    let handle = std::thread::spawn(move || {
        let _keep_lock = lock;
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                let rt = rt_srv.lock().unwrap();
                match req {
                    IpcRequest::Hello { protocol_version } => {
                        negotiate_hello_response(protocol_version, None, rt.config_revision())
                    }
                    IpcRequest::Status => {
                        let mut st = rt.status();
                        st.recording_active = rec_srv.load(Ordering::Relaxed);
                        st.recording_elapsed_ms = 42_000;
                        IpcResponse::Status(st)
                    }
                    IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let (controller, calls) = MockRestartController::new(Duration::ZERO);
    let app =
        cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app.update(cx, |this, _| {
        this.bridge_mut_for_test()
            .unwrap()
            .set_daemon_restart_controller_for_test(controller);
        // Even if cached audio_status says false, live IPC Status says recording=true!
        this.state.audio_status.recording_active = false;
        this.resident_mut_for_test().hide();

        let outcome = this.dispatch_tray_action(TrayAction::RestartDaemon);
        assert_eq!(outcome, TrayDispatchOutcome::ConfirmRestartWhileRecording);
        assert!(
            this.resident().is_visible(),
            "window must be shown for confirmation"
        );
        let confirm = this
            .ui
            .restart_confirmation()
            .expect("restart confirmation state must be set");
        assert_eq!(confirm.recording_elapsed_ms, 42_000);
        assert_ne!(
            this.bridge_for_test().unwrap().daemon_lifecycle_state(),
            &DaemonLifecycleState::Restarting
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Cancel clears prompt without calling restart.
        this.cancel_restart_daemon();
        assert!(this.ui.restart_confirmation().is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    });

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[gpui::test]
fn adr0174_i4_a2_restart_flushes_config_dedups_and_keeps_os_mute(cx: &mut TestAppContext) {
    use std::fs;
    use std::path::PathBuf;
    use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
    use voxid::engine::{
        AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
        negotiate_hello_response, socket_file_path,
    };
    use voxid::fs as vfs;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx174-i4-{}-{nanos}", std::process::id()));
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Stream"));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let lock = RuntimeLock::acquire(&rt_dir).expect("acquire lock");
    let sock_path = socket_file_path(&rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind server");
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let rt_srv = Arc::clone(&runtime);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);

    let handle = std::thread::spawn(move || {
        let _keep_lock = lock;
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                let rt = rt_srv.lock().unwrap();
                match req {
                    IpcRequest::Hello { protocol_version } => {
                        negotiate_hello_response(protocol_version, None, rt.config_revision())
                    }
                    IpcRequest::Status => IpcResponse::Status(rt.status()),
                    IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let (controller, calls) = MockRestartController::new(Duration::from_millis(80));
    let (mock_mute, mute_state) = MockOsMuteBackend::new(false);
    let app =
        cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));

    app.update(cx, |this, _| {
        this.set_os_output_mute_backend_for_test(Box::new(mock_mute));
        this.bridge_mut_for_test()
            .unwrap()
            .set_daemon_restart_controller_for_test(controller);

        // Engage OS Mute and mark config dirty (pending_save = true).
        this.toggle_os_output_mute();
        assert!(*mute_state.lock().unwrap());
        let saves_before = this.bridge_for_test().unwrap().config_save_count();
        let mut edited = this.bridge_for_test().unwrap().config().clone();
        edited.inputs[0].gain_db = -3.0;
        this.bridge_mut_for_test().unwrap().commit(edited).unwrap();
        assert!(this.bridge_for_test().unwrap().pending_save());

        // First restart starts non-blocking, flushes pending save, preserves OS mute.
        assert_eq!(
            this.dispatch_tray_action(TrayAction::RestartDaemon),
            TrayDispatchOutcome::RestartDaemonStarted
        );
        assert_eq!(
            this.bridge_for_test().unwrap().daemon_lifecycle_state(),
            &DaemonLifecycleState::Restarting
        );
        assert!(
            !this.bridge_for_test().unwrap().pending_save(),
            "pending_save must be flushed before restarting daemon"
        );
        assert!(
            this.bridge_for_test().unwrap().config_save_count() > saves_before,
            "config_save_count must increment after flush"
        );
        assert!(
            !this.tray_menu_snapshot().quit_gui_enabled,
            "quit_gui_enabled must be false while restarting"
        );
        assert!(
            !this.tray_menu_snapshot().restart_daemon_enabled,
            "restart_daemon_enabled must be false while restarting"
        );

        // Second restart while Restarting must be ignored (dedup).
        assert_eq!(
            this.dispatch_tray_action(TrayAction::RestartDaemon),
            TrayDispatchOutcome::None
        );

        // Poll until completion.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut finished = false;
        while std::time::Instant::now() < deadline {
            if this.poll_daemon_restart() {
                finished = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(finished, "daemon restart did not complete in time");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            matches!(
                this.bridge_for_test().unwrap().daemon_lifecycle_state(),
                DaemonLifecycleState::Running { .. }
            ),
            "expected Running after restart, got {:?}",
            this.bridge_for_test().unwrap().daemon_lifecycle_state()
        );
        assert!(
            *mute_state.lock().unwrap(),
            "OS Mute guard must remain engaged across daemon restart"
        );
        assert!(this.os_output_mute_presentation().1);
    });

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[gpui::test]
fn adr0174_i5_a2_restart_reconnects_hello_resets_shm_epoch_and_refuses_fallback(
    cx: &mut TestAppContext,
) {
    use std::fs;
    use std::path::PathBuf;
    use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
    use voxid::engine::{
        AudioEngineRuntime, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
        TelemetryShmWriter, negotiate_hello_response, socket_file_path,
    };
    use voxid::fs as vfs;
    use voxid::ui_state::{ChannelId, WaveformBucket};

    fn make_bucket(seq: u64, peak: f32) -> WaveformBucket {
        WaveformBucket {
            channel_id: ChannelId(1),
            seq,
            peak_l_linear: peak,
            peak_r_linear: peak,
            rms_l_linear: peak * 0.5,
            rms_r_linear: peak * 0.5,
            true_peak_dbtp: -6.0,
            lufs_momentary: -18.0,
            clipped: false,
        }
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx174-i5-{}-{nanos}", std::process::id()));
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let shm_path = dir.join("telemetry.shm");
    let shm_spec = format!("file:{}", shm_path.display());
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&rt_dir).unwrap();

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Stream"));
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let shm_writer = Arc::new(Mutex::new(
        TelemetryShmWriter::create_file(&shm_path).expect("create telemetry shm"),
    ));
    let initial_epoch = shm_writer.lock().unwrap().epoch();
    // Push two initial buckets so reader advances last_seq > 0 before restart.
    {
        let mut w = shm_writer.lock().unwrap();
        w.push(make_bucket(1, 0.25));
        w.push(make_bucket(2, 0.35));
    }

    let lock = RuntimeLock::acquire(&rt_dir).expect("acquire lock");
    let sock_path = socket_file_path(&rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind server");
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let rt_srv = Arc::clone(&runtime);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let mismatch_mode = Arc::new(AtomicBool::new(false));
    let mismatch_srv = Arc::clone(&mismatch_mode);
    let shm_spec_srv = shm_spec.clone();

    let handle = std::thread::spawn(move || {
        let _keep_lock = lock;
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| {
                let rt = rt_srv.lock().unwrap();
                match req {
                    IpcRequest::Hello { protocol_version } => {
                        if mismatch_srv.load(Ordering::Relaxed) {
                            IpcResponse::Hello {
                                protocol_version: IPC_PROTOCOL_VERSION + 99,
                                engine_version: "mock".to_string(),
                                shm_protocol_version: 1,
                                telemetry_shm_name: None,
                                config_revision: rt.config_revision(),
                            }
                        } else {
                            negotiate_hello_response(
                                protocol_version,
                                Some(shm_spec_srv.clone()),
                                rt.config_revision(),
                            )
                        }
                    }
                    IpcRequest::Status => IpcResponse::Status(rt.status()),
                    IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                    _ => IpcResponse::Ok,
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    // Case 1: Restart bumps SHM epoch and resets write_seq to 0; bridge resets last_seq to 0 and reads new bucket.
    let writer_for_hook = Arc::clone(&shm_writer);
    let (ctrl_ok, _) = MockRestartController::new(Duration::from_millis(20));
    let ctrl_ok = ctrl_ok.with_hook(move || {
        let mut w = writer_for_hook.lock().unwrap();
        let next_epoch = w.restart_epoch(9999);
        assert!(next_epoch > initial_epoch);
        w.push(make_bucket(1, 0.75));
    });

    let cfg_path_a = cfg_path.clone();
    let rt_dir_a = rt_dir.clone();
    let app = cx.new(move |cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path_a, rt_dir_a)
    });

    app.update(cx, |this, _| {
        let mut drained_before = 0usize;
        this.bridge_mut_for_test()
            .unwrap()
            .drain_waveform_buckets(|_| drained_before += 1);
        assert_eq!(drained_before, 2);
        let (ep_before, seq_before) = this.bridge_for_test().unwrap().attached_telemetry_cursor();
        assert_eq!(ep_before, initial_epoch);
        assert_eq!(seq_before, 2);

        this.bridge_mut_for_test()
            .unwrap()
            .set_daemon_restart_controller_for_test(ctrl_ok);
        assert!(
            this.bridge_mut_for_test()
                .unwrap()
                .begin_daemon_restart()
                .unwrap()
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut outcome = None;
        while std::time::Instant::now() < deadline {
            if let Some((out, _)) = this.bridge_mut_for_test().unwrap().poll_daemon_restart() {
                outcome = Some(out);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(outcome, Some(DaemonRestartOutcome::Restarted(_))));
        let (ep_after, seq_after) = this.bridge_for_test().unwrap().attached_telemetry_cursor();
        assert!(ep_after > initial_epoch, "epoch must advance after restart");
        assert_eq!(seq_after, 0, "last_seq must reset to 0 after restart");

        let mut received = Vec::new();
        this.bridge_mut_for_test()
            .unwrap()
            .drain_waveform_buckets(|b| received.push(b));
        assert_eq!(received.len(), 1);
        assert!((received[0].peak_l_linear - 0.75).abs() < 1e-5);

        // Case 2: protocol_mismatch transitions to Error and NEVER falls back to an in-process engine.
        mismatch_mode.store(true, Ordering::Relaxed);
        let (ctrl_mm, _) = MockRestartController::new(Duration::from_millis(10));
        this.bridge_mut_for_test()
            .unwrap()
            .set_daemon_restart_controller_for_test(ctrl_mm);
        assert!(
            this.bridge_mut_for_test()
                .unwrap()
                .begin_daemon_restart()
                .unwrap()
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut mm_outcome = None;
        while std::time::Instant::now() < deadline {
            if let Some((out, _)) = this.bridge_mut_for_test().unwrap().poll_daemon_restart() {
                mm_outcome = Some(out);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            mm_outcome,
            Some(DaemonRestartOutcome::ProtocolMismatch { .. })
        ));
        assert_eq!(
            this.bridge_for_test().unwrap().mode(),
            RuntimeMode::AttachedClient,
            "must never fall back to an in-process engine on protocol_mismatch"
        );
        assert!(matches!(
            this.bridge_for_test().unwrap().daemon_lifecycle_state(),
            DaemonLifecycleState::Error { .. }
        ));
        assert!(!this.bridge_for_test().unwrap().is_connected());
    });

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&dir);
}
