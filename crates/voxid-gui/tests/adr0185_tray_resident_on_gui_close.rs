#![cfg(not(target_arch = "wasm32"))]

use voxid::engine::RuntimeMode;
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::quit_guard::{QuitExecutionAction, QuitTargetMode, resolve_quit_execution_action};
use voxid_gui::tray::{
    DaemonLifecycleState, TRAY_LABEL_HIDE_WINDOW, TRAY_LABEL_SHOW_WINDOW, TrayAction, TrayBackend,
    TrayDispatchOutcome, TrayMenuSnapshot, TrayStatusInputs, build_tray_menu_snapshot,
};

#[derive(Default)]
struct MockTrayBackend {
    actions: std::collections::VecDeque<TrayAction>,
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
        config_revision: 0,
    }
}

#[test]
fn adr0185_i1_a1_resolve_quit_execution_action_matrix() {
    assert_eq!(
        resolve_quit_execution_action(QuitTargetMode::DetachKeepDaemon, true),
        QuitExecutionAction::EnterTrayResident
    );
    assert_eq!(
        resolve_quit_execution_action(QuitTargetMode::DetachKeepDaemon, false),
        QuitExecutionAction::DetachAndExitProcess
    );
    assert_eq!(
        resolve_quit_execution_action(QuitTargetMode::StopEngine, true),
        QuitExecutionAction::StopEngineAndExitProcess
    );
    assert_eq!(
        resolve_quit_execution_action(QuitTargetMode::StopEngine, false),
        QuitExecutionAction::StopEngineAndExitProcess
    );
}

#[test]
fn adr0185_i3_a1_tray_resident_snapshot_pure() {
    let st = base_status();
    let lifecycle = DaemonLifecycleState::Running { pid: Some(4242) };

    let resident_snap = build_tray_menu_snapshot(TrayStatusInputs {
        daemon_connected: true,
        daemon_lifecycle: &lifecycle,
        degraded: false,
        master_bypass: false,
        os_muted: false,
        window_visible: false,
        tray_resident: true,
        runtime_mode: RuntimeMode::AttachedClient,
        status: Some(&st),
        cpu_usage_pct: Some(0.5),
    });
    assert_eq!(resident_snap.window_toggle_label, TRAY_LABEL_SHOW_WINDOW);
    assert!(!resident_snap.quit_gui_enabled);

    let visible_snap = build_tray_menu_snapshot(TrayStatusInputs {
        daemon_connected: true,
        daemon_lifecycle: &lifecycle,
        degraded: false,
        master_bypass: false,
        os_muted: false,
        window_visible: true,
        tray_resident: false,
        runtime_mode: RuntimeMode::AttachedClient,
        status: Some(&st),
        cpu_usage_pct: Some(1.5),
    });
    assert_eq!(visible_snap.window_toggle_label, TRAY_LABEL_HIDE_WINDOW);
    assert!(visible_snap.quit_gui_enabled);
}

#[cfg(unix)]
mod unix_integration {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use gpui::{AppContext, TestAppContext};
    use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
    use voxid::engine::{
        AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
        negotiate_hello_response, socket_file_path,
    };
    use voxid::fs as vfs;
    use voxid::io::OsOutputMuteBackend;
    use voxid::ui_state::{ChannelId, WaveformBucket};
    use voxid_gui::app::{TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS, VoxidApp};
    use voxid_gui::quit_guard::{QuitConfirmationChoice, QuitRequestOutcome, QuitRequestSource};
    use voxid_gui::tooltip::{TooltipContent, TooltipPhase};

    #[derive(Clone)]
    struct MockOsMuteBackend {
        state: Arc<Mutex<MockOsMuteState>>,
    }

    struct MockOsMuteState {
        muted: bool,
        set_calls: Vec<bool>,
    }

    impl MockOsMuteBackend {
        fn new(initial_muted: bool) -> (Self, Arc<Mutex<MockOsMuteState>>) {
            let state = Arc::new(Mutex::new(MockOsMuteState {
                muted: initial_muted,
                set_calls: Vec::new(),
            }));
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
            Ok(self.state.lock().unwrap().muted)
        }

        fn set_mute(&self, _uid: &str, muted: bool) -> Result<(), String> {
            let mut st = self.state.lock().unwrap();
            st.muted = muted;
            st.set_calls.push(muted);
            Ok(())
        }
    }

    struct MockDaemon {
        dir: PathBuf,
        rt_dir: PathBuf,
        cfg_path: PathBuf,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
        recording_active: Arc<AtomicBool>,
        recording_elapsed_ms: Arc<AtomicU64>,
        status_calls: Arc<AtomicUsize>,
        poll_telemetry_calls: Arc<AtomicUsize>,
        shutdown_calls: Arc<AtomicUsize>,
        stop_recording_calls: Arc<AtomicUsize>,
    }

    impl MockDaemon {
        fn stop_server(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            let _ = fs::remove_file(socket_file_path(&self.rt_dir));
        }

        fn start(tag: &str, initial_recording: bool, elapsed_ms: u64) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos();
            let dir =
                PathBuf::from("/tmp").join(format!("vx185-{tag}-{}-{nanos}", std::process::id()));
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
            let recording_active = Arc::new(AtomicBool::new(initial_recording));
            let rec_srv = Arc::clone(&recording_active);
            let recording_elapsed_ms = Arc::new(AtomicU64::new(elapsed_ms));
            let elapsed_srv = Arc::clone(&recording_elapsed_ms);
            let status_calls = Arc::new(AtomicUsize::new(0));
            let status_srv = Arc::clone(&status_calls);
            let poll_telemetry_calls = Arc::new(AtomicUsize::new(0));
            let telemetry_srv = Arc::clone(&poll_telemetry_calls);
            let shutdown_calls = Arc::new(AtomicUsize::new(0));
            let shutdown_srv = Arc::clone(&shutdown_calls);
            let stop_recording_calls = Arc::new(AtomicUsize::new(0));
            let stop_rec_srv = Arc::clone(&stop_recording_calls);

            let handle = std::thread::spawn(move || {
                let _keep_lock = lock;
                while !stop_srv.load(Ordering::Relaxed) {
                    let _ = server.poll(|req| {
                        let rt = rt_srv.lock().unwrap();
                        match req {
                            IpcRequest::Hello { protocol_version } => negotiate_hello_response(
                                protocol_version,
                                None,
                                rt.config_revision(),
                            ),
                            IpcRequest::Status => {
                                status_srv.fetch_add(1, Ordering::SeqCst);
                                let mut st = rt.status();
                                st.recording_active = rec_srv.load(Ordering::Relaxed);
                                st.recording_elapsed_ms = elapsed_srv.load(Ordering::Relaxed);
                                IpcResponse::Status(st)
                            }
                            IpcRequest::PollTelemetry { .. } => {
                                telemetry_srv.fetch_add(1, Ordering::SeqCst);
                                IpcResponse::TelemetryBatch {
                                    epoch: 1,
                                    latest_seq: 0,
                                    buckets: Vec::new(),
                                }
                            }
                            IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                            IpcRequest::StopRecording => {
                                stop_rec_srv.fetch_add(1, Ordering::SeqCst);
                                rec_srv.store(false, Ordering::Relaxed);
                                let mut st = rt.status();
                                st.recording_active = false;
                                st.recording_elapsed_ms = elapsed_srv.load(Ordering::Relaxed);
                                IpcResponse::Status(st)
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

            Self {
                dir,
                rt_dir,
                cfg_path,
                stop,
                handle: Some(handle),
                recording_active,
                recording_elapsed_ms,
                status_calls,
                poll_telemetry_calls,
                shutdown_calls,
                stop_recording_calls,
            }
        }
    }

    impl Drop for MockDaemon {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[gpui::test]
    fn adr0185_i2_a1_enter_tray_resident_keeps_bridge_and_flushes_config(cx: &mut TestAppContext) {
        let daemon = MockDaemon::start("i2", false, 0);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let (mock_mute, mute_state) = MockOsMuteBackend::new(false);
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));

        app.update(cx, |this, _| {
            this.tray_active = true;
            this.set_os_output_mute_backend_for_test(Box::new(mock_mute));
            this.toggle_os_output_mute();
            assert!(mute_state.lock().unwrap().muted);
            let set_calls_before = mute_state.lock().unwrap().set_calls.len();

            for (idx, source) in [
                QuitRequestSource::CmdQ,
                QuitRequestSource::MenuQuit,
                QuitRequestSource::WindowClose,
                QuitRequestSource::TrayQuitGui,
            ]
            .into_iter()
            .enumerate()
            {
                this.window_visible = true;
                this.tray_resident = false;
                let mut edited = this.bridge_for_test().unwrap().config().clone();
                edited.inputs[0].gain_db = -1.0 - idx as f32;
                this.bridge_mut_for_test().unwrap().commit(edited).unwrap();
                assert!(this.bridge_for_test().unwrap().pending_save());

                let outcome = this.request_quit(source);
                assert_eq!(
                    outcome,
                    QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon),
                    "source={source:?}"
                );
                assert!(!this.bridge_for_test().unwrap().pending_save());
                assert!(this.bridge_for_test().unwrap().is_connected());
                assert!(!this.window_visible);
                assert!(this.tray_resident);
                assert!(!this.stop_engine_on_exit);
                assert_eq!(
                    mute_state.lock().unwrap().set_calls.len(),
                    set_calls_before,
                    "EnterTrayResident must not restore OS mute"
                );
                assert!(mute_state.lock().unwrap().muted);
                assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);

                // Subsequent request_quit while tray_resident must still work (quit_committed == false).
                this.window_visible = true;
                this.tray_resident = false;
            }

            // TrayAction::QuitGuiKeepDaemon returns EnterTrayResident.
            let outcome = this.dispatch_tray_action(TrayAction::QuitGuiKeepDaemon);
            assert_eq!(outcome, TrayDispatchOutcome::EnterTrayResident);
            assert!(!this.window_visible);
            assert!(this.tray_resident);
            assert!(this.bridge_for_test().unwrap().is_connected());

            // Recording + QuitKeepDaemonRunning also lands in EnterTrayResident.
            this.window_visible = true;
            this.tray_resident = false;
            daemon.recording_active.store(true, Ordering::Relaxed);
            daemon.recording_elapsed_ms.store(15_000, Ordering::Relaxed);
            assert_eq!(
                this.request_quit(QuitRequestSource::CmdQ),
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
            );
            assert_eq!(
                this.resolve_quit_confirmation(QuitConfirmationChoice::QuitKeepDaemonRunning),
                QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
            );
            assert!(this.quit_confirmation.is_none());
            assert!(!this.window_visible);
            assert!(this.tray_resident);
            assert!(this.bridge_for_test().unwrap().is_connected());
            assert!(daemon.recording_active.load(Ordering::Relaxed));
            assert_eq!(daemon.stop_recording_calls.load(Ordering::SeqCst), 0);
            assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);
        });

        let saved_cfg = vfs::load_config(&daemon.cfg_path)
            .unwrap()
            .expect("config must exist");
        assert!((saved_cfg.inputs[0].gain_db - (-4.0)).abs() < 1e-4);
    }

    #[gpui::test]
    fn adr0185_i3_a1_tray_resident_snapshot_and_show_window(cx: &mut TestAppContext) {
        let daemon = MockDaemon::start("i3", false, 0);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));
        let mut tray = MockTrayBackend::default();

        app.update(cx, |this, _| {
            this.tray_active = true;
            this.state.audio_status = base_status();

            // Enter tray-resident mode via QuitGuiKeepDaemon.
            tray.push_action(TrayAction::QuitGuiKeepDaemon);
            let outcomes = this.poll_tray_backend(&mut tray);
            assert_eq!(outcomes, vec![TrayDispatchOutcome::EnterTrayResident]);
            assert!(!this.window_visible);
            assert!(this.tray_resident);
            let snap = tray.last_snapshot().unwrap();
            assert_eq!(snap.window_toggle_label, TRAY_LABEL_SHOW_WINDOW);
            assert!(!snap.quit_gui_enabled);

            // Show Window restores both window_visible and tray_resident=false with ShowWindowFromTray.
            tray.push_action(TrayAction::ToggleWindowVisibility);
            let outcomes = this.poll_tray_backend(&mut tray);
            assert_eq!(outcomes, vec![TrayDispatchOutcome::ShowWindowFromTray]);
            assert!(this.window_visible);
            assert!(!this.tray_resident);
            let snap = tray.last_snapshot().unwrap();
            assert_eq!(snap.window_toggle_label, TRAY_LABEL_HIDE_WINDOW);
            assert!(snap.quit_gui_enabled);

            // Hide Window keeps tray_resident=false and emits SetWindowVisible(false).
            tray.push_action(TrayAction::ToggleWindowVisibility);
            let outcomes = this.poll_tray_backend(&mut tray);
            assert_eq!(outcomes, vec![TrayDispatchOutcome::SetWindowVisible(false)]);
            assert!(!this.window_visible);
            assert!(!this.tray_resident);
            assert_eq!(
                tray.last_snapshot().unwrap().window_toggle_label,
                TRAY_LABEL_SHOW_WINDOW
            );

            // Returning from Hide Window emits SetWindowVisible(true).
            tray.push_action(TrayAction::ToggleWindowVisibility);
            let outcomes = this.poll_tray_backend(&mut tray);
            assert_eq!(outcomes, vec![TrayDispatchOutcome::SetWindowVisible(true)]);
            assert!(this.window_visible);
            assert!(!this.tray_resident);
        });
    }

    #[gpui::test]
    fn adr0185_i4_a2_hidden_tick_ui_skips_waveform_and_notify(cx: &mut TestAppContext) {
        let daemon = MockDaemon::start("i4", false, 0);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));

        app.update(cx, |this, _| {
            this.tray_active = true;
            this.set_now_ms_override_for_test(Some(1_000));
            this.begin_tooltip_hover(
                "test-btn",
                Some(TooltipContent {
                    title: "Test".to_string(),
                    description: "Desc".to_string(),
                }),
                10.0,
                10.0,
            );
            assert!(matches!(
                this.tooltip_state.phase(),
                TooltipPhase::Pending { .. }
            ));

            // Inject a completed buffer-switch receiver so tick_loading() would consume it if called.
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(voxid_gui::bridge::BufferSwitchOutcome::RolledBack {
                restored_frames: 64,
                driver: None,
                error: "simulated switch rollback".to_string(),
            })
            .unwrap();
            this.inject_buffer_switch_rx_for_test(128, rx);
            let loading_frame_before = this.state.loading_tracker.animation_frame();

            // Push a waveform bucket into the producer ring.
            this.push_waveform_bucket_for_test(WaveformBucket {
                channel_id: ChannelId(0),
                seq: 1,
                peak_l_linear: 0.5,
                peak_r_linear: 0.5,
                rms_l_linear: 0.25,
                rms_r_linear: 0.25,
                true_peak_dbtp: -6.0,
                lufs_momentary: -14.0,
                clipped: false,
            });
            let history_len_before: usize =
                this.state.histories.values().map(|h| h.buckets.len()).sum();

            // Enter hidden mode.
            assert_eq!(
                this.dispatch_tray_action(TrayAction::QuitGuiKeepDaemon),
                TrayDispatchOutcome::EnterTrayResident
            );
            let telemetry_before = daemon.poll_telemetry_calls.load(Ordering::SeqCst);

            // Advance time well past tooltip delay and call tick_ui 10 times.
            for i in 0..10_u64 {
                this.set_now_ms_override_for_test(Some(1_000 + (i + 1) * 200));
                assert!(!this.tick_ui(), "hidden tick_ui must return false");
            }

            assert_eq!(
                daemon.poll_telemetry_calls.load(Ordering::SeqCst),
                telemetry_before,
                "hidden tick_ui must not poll telemetry"
            );
            let history_len_after: usize =
                this.state.histories.values().map(|h| h.buckets.len()).sum();
            assert_eq!(
                history_len_after, history_len_before,
                "hidden tick_ui must not accumulate waveform history"
            );
            assert!(
                matches!(this.tooltip_state.phase(), TooltipPhase::Pending { .. }),
                "hidden tick_ui must not tick tooltip state"
            );
            assert_eq!(
                this.state.loading_tracker.active_count(),
                1,
                "hidden tick_ui must not consume buffer_switch completion"
            );
            assert_eq!(
                this.state.loading_tracker.animation_frame(),
                loading_frame_before,
                "hidden tick_ui must not advance loading spinner animation"
            );

            // Restoring window resumes tick_loading and tooltip ticking.
            this.restore_window_from_hidden();
            assert!(this.tick_ui());
            assert_eq!(this.state.loading_tracker.active_count(), 0);
            assert!(matches!(
                this.tooltip_state.phase(),
                TooltipPhase::Visible { .. }
            ));
        });
    }

    #[gpui::test]
    fn adr0185_i5_a2_hidden_status_poll_throttled_to_1000ms(cx: &mut TestAppContext) {
        let mut daemon = MockDaemon::start("i5", false, 0);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));
        let mut tray = MockTrayBackend::default();

        app.update(cx, |this, _| {
            this.tray_active = true;
            this.set_now_ms_override_for_test(Some(0));
            assert_eq!(
                this.dispatch_tray_action(TrayAction::QuitGuiKeepDaemon),
                TrayDispatchOutcome::EnterTrayResident
            );
            let before = daemon.status_calls.load(Ordering::SeqCst);

            // First hidden poll at 0ms triggers 1 Status call.
            this.poll_tray_backend(&mut tray);
            assert_eq!(daemon.status_calls.load(Ordering::SeqCst), before + 1);

            // 0ms and 999ms must skip.
            this.poll_tray_backend(&mut tray);
            assert_eq!(daemon.status_calls.load(Ordering::SeqCst), before + 1);
            this.set_now_ms_override_for_test(Some(TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS - 1));
            this.poll_tray_backend(&mut tray);
            assert_eq!(daemon.status_calls.load(Ordering::SeqCst), before + 1);

            // Exactly 1000ms triggers 1 Status call and picks up recording change.
            daemon.recording_active.store(true, Ordering::Relaxed);
            this.set_now_ms_override_for_test(Some(TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS));
            this.poll_tray_backend(&mut tray);
            assert_eq!(daemon.status_calls.load(Ordering::SeqCst), before + 2);
            assert!(this.state.audio_status.recording_active);

            // Next 1000ms after stopping the daemon updates daemon_lifecycle_state to Disconnected.
            daemon.stop_server();
            this.set_now_ms_override_for_test(Some(TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS * 2));
            this.poll_tray_backend(&mut tray);
            assert!(!this.bridge_for_test().unwrap().is_connected());
            assert_eq!(
                this.bridge_for_test().unwrap().daemon_lifecycle_state(),
                &DaemonLifecycleState::Disconnected
            );
        });
    }

    #[gpui::test]
    fn adr0185_i6_a3_stop_engine_and_no_tray_preserve_exit_contract(cx: &mut TestAppContext) {
        // Case A: AttachedClient + tray_active == false -> DetachAndExitProcess (bridge shut down).
        let daemon = MockDaemon::start("i6a", false, 0);
        let cfg_a = daemon.cfg_path.clone();
        let rt_a = daemon.rt_dir.clone();
        let app_a = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_a, rt_a));
        app_a.update(cx, |this, _| {
            assert!(!this.tray_active);
            let outcome = this.dispatch_tray_action(TrayAction::QuitGuiKeepDaemon);
            assert_eq!(outcome, TrayDispatchOutcome::QuitGuiKeepDaemon);
            assert!(!this.tray_resident);
            assert!(!this.bridge_for_test().unwrap().is_connected());
            assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);
        });

        // Case B: AttachedClient + tray_active == true + TrayStopEngineAndQuit -> StopEngine & shutdown.
        let cfg_b = daemon.cfg_path.clone();
        let rt_b = daemon.rt_dir.clone();
        let (mock_mute, mute_state) = MockOsMuteBackend::new(false);
        let app_b = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_b, rt_b));
        app_b.update(cx, |this, _| {
            this.tray_active = true;
            this.set_os_output_mute_backend_for_test(Box::new(mock_mute));
            this.toggle_os_output_mute();
            assert!(mute_state.lock().unwrap().muted);

            let outcome = this.dispatch_tray_action(TrayAction::StopEngineAndQuit);
            assert_eq!(outcome, TrayDispatchOutcome::StopEngineAndQuit);
            assert!(!this.tray_resident);
            assert!(this.stop_engine_on_exit);
            assert!(!mute_state.lock().unwrap().muted);
            assert!(!this.bridge_for_test().unwrap().is_connected());
        });
        assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 1);

        // Case C: EmbeddedInGui + tray_active == true -> StopEngine & exit.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let emb_dir =
            PathBuf::from("/tmp").join(format!("vx185-i6c-{}-{nanos}", std::process::id()));
        let emb_rt = emb_dir.join("rt");
        let emb_cfg = emb_dir.join("config.toml");
        let _ = fs::remove_dir_all(&emb_dir);
        fs::create_dir_all(&emb_rt).unwrap();
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.outputs.push(OutputDevice::new("out", "Stream"));
        vfs::save_config(&emb_cfg, &cfg).unwrap();

        let app_c =
            cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, emb_cfg, emb_rt));
        app_c.update(cx, |this, _| {
            this.tray_active = true;
            assert_eq!(
                this.bridge_for_test().unwrap().mode(),
                RuntimeMode::EmbeddedInGui
            );
            let outcome = this.request_quit(QuitRequestSource::CmdQ);
            assert_eq!(
                outcome,
                QuitRequestOutcome::ProceedQuit(QuitTargetMode::StopEngine)
            );
            assert!(!this.tray_resident);
            assert!(this.stop_engine_on_exit);
            assert!(!this.bridge_for_test().unwrap().is_connected());
        });
        let _ = fs::remove_dir_all(&emb_dir);
    }

    #[gpui::test]
    fn adr0185_i7_a3_hidden_confirmation_restores_window_visibility(cx: &mut TestAppContext) {
        let daemon = MockDaemon::start("i7", true, 5_000);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));

        app.update(cx, |this, _| {
            this.tray_active = true;

            // StopEngineAndQuit while recording and hidden restores window_visible=true, tray_resident=false.
            this.window_visible = false;
            this.tray_resident = true;
            assert_eq!(
                this.dispatch_tray_action(TrayAction::StopEngineAndQuit),
                TrayDispatchOutcome::ShowQuitConfirmation
            );
            assert!(this.window_visible);
            assert!(!this.tray_resident);
            assert!(this.quit_confirmation.is_some());
            this.cancel_quit_confirmation();

            // RestartDaemon while recording and hidden restores window_visible=true, tray_resident=false.
            this.window_visible = false;
            this.tray_resident = true;
            assert_eq!(
                this.dispatch_tray_action(TrayAction::RestartDaemon),
                TrayDispatchOutcome::ConfirmRestartWhileRecording
            );
            assert!(this.window_visible);
            assert!(!this.tray_resident);
            assert!(this.restart_confirmation.is_some());
        });
    }
}
