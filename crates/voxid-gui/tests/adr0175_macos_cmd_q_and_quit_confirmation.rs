#![cfg(not(target_arch = "wasm32"))]

use gpui::{Keystroke, Modifiers};
use voxid::engine::RuntimeMode;
use voxid_gui::quit_guard::{
    DEFAULT_QUIT_GUARD_PREDICATES, QuitConfirmationChoice, QuitGuardContext, QuitGuardReason,
    QuitRequestOutcome, QuitRequestSource, QuitTargetMode, build_quit_confirmation_plan,
    evaluate_quit_guards, is_quit_shortcut, is_quit_shortcut_with_platform,
    resolve_quit_target_mode,
};

fn ks(key: &str, platform: bool, control: bool, alt: bool, shift: bool) -> Keystroke {
    Keystroke {
        modifiers: Modifiers {
            platform,
            control,
            alt,
            shift,
            ..Default::default()
        },
        key: key.to_string(),
        key_char: None,
    }
}

#[test]
fn adr0175_i1_a1_quit_shortcut_matches_macos_cmd_q_only() {
    let cmd_q_lower = ks("q", true, false, false, false);
    let cmd_q_upper = ks("Q", true, false, false, false);
    let plain_q = ks("q", false, false, false, false);
    let cmd_shift_q = ks("q", true, false, false, true);
    let cmd_alt_q = ks("q", true, false, true, false);
    let ctrl_q = ks("q", false, true, false, false);
    let cmd_ctrl_q = ks("q", true, true, false, false);
    let cmd_w = ks("w", true, false, false, false);

    assert!(is_quit_shortcut_with_platform(&cmd_q_lower, true));
    assert!(is_quit_shortcut_with_platform(&cmd_q_upper, true));
    assert!(!is_quit_shortcut_with_platform(&plain_q, true));
    assert!(!is_quit_shortcut_with_platform(&cmd_shift_q, true));
    assert!(!is_quit_shortcut_with_platform(&cmd_alt_q, true));
    assert!(!is_quit_shortcut_with_platform(&ctrl_q, true));
    assert!(!is_quit_shortcut_with_platform(&cmd_ctrl_q, true));
    assert!(!is_quit_shortcut_with_platform(&cmd_w, true));

    // Non-macOS must always return false.
    assert!(!is_quit_shortcut_with_platform(&cmd_q_lower, false));
    assert!(!is_quit_shortcut_with_platform(&cmd_q_upper, false));
    assert!(!is_quit_shortcut_with_platform(&ctrl_q, false));

    #[cfg(target_os = "macos")]
    {
        assert!(is_quit_shortcut(&cmd_q_lower));
        assert!(is_quit_shortcut(&cmd_q_upper));
        assert!(!is_quit_shortcut(&plain_q));
        assert!(!is_quit_shortcut(&cmd_shift_q));
        assert!(!is_quit_shortcut(&cmd_alt_q));
        assert!(!is_quit_shortcut(&ctrl_q));
    }
    #[cfg(not(target_os = "macos"))]
    {
        assert!(!is_quit_shortcut(&cmd_q_lower));
        assert!(!is_quit_shortcut(&ctrl_q));
    }
}

#[test]
fn adr0175_i2_a1_resolve_quit_target_mode_matrix() {
    let all_sources = [
        QuitRequestSource::CmdQ,
        QuitRequestSource::MenuQuit,
        QuitRequestSource::WindowClose,
        QuitRequestSource::TrayQuitGui,
        QuitRequestSource::TrayStopEngineAndQuit,
    ];

    for source in all_sources {
        // AttachedClient + connected
        let attached_connected =
            resolve_quit_target_mode(source, RuntimeMode::AttachedClient, true);
        let expected_ac_conn = match source {
            QuitRequestSource::TrayStopEngineAndQuit => Some(QuitTargetMode::StopEngine),
            _ => Some(QuitTargetMode::DetachKeepDaemon),
        };
        assert_eq!(
            attached_connected, expected_ac_conn,
            "AC+conn for {source:?}"
        );

        // AttachedClient + disconnected
        let attached_disconnected =
            resolve_quit_target_mode(source, RuntimeMode::AttachedClient, false);
        let expected_ac_disc = match source {
            QuitRequestSource::TrayQuitGui => None,
            _ => Some(QuitTargetMode::StopEngine),
        };
        assert_eq!(
            attached_disconnected, expected_ac_disc,
            "AC+disc for {source:?}"
        );

        // EmbeddedInGui (connected true and false)
        for connected in [true, false] {
            let embedded = resolve_quit_target_mode(source, RuntimeMode::EmbeddedInGui, connected);
            let expected_emb = match source {
                QuitRequestSource::TrayQuitGui => None,
                _ => Some(QuitTargetMode::StopEngine),
            };
            assert_eq!(
                embedded, expected_emb,
                "Embedded connected={connected} for {source:?}"
            );
        }
    }
}

#[cfg(unix)]
mod unix_integration {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    use voxid_gui::app::VoxidApp;
    use voxid_gui::tray::{TrayAction, TrayDispatchOutcome};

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
        stop_recording_calls: Arc<AtomicUsize>,
        shutdown_calls: Arc<AtomicUsize>,
        fail_stop_recording: Arc<AtomicBool>,
    }

    impl MockDaemon {
        fn start(tag: &str, initial_recording: bool, elapsed_ms: u64) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos();
            let dir =
                PathBuf::from("/tmp").join(format!("vx175-{tag}-{}-{nanos}", std::process::id()));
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
            let recording_elapsed_ms = Arc::new(std::sync::atomic::AtomicU64::new(elapsed_ms));
            let elapsed_srv = Arc::clone(&recording_elapsed_ms);
            let stop_recording_calls = Arc::new(AtomicUsize::new(0));
            let stop_rec_srv = Arc::clone(&stop_recording_calls);
            let shutdown_calls = Arc::new(AtomicUsize::new(0));
            let shutdown_srv = Arc::clone(&shutdown_calls);
            let fail_stop_recording = Arc::new(AtomicBool::new(false));
            let fail_stop_srv = Arc::clone(&fail_stop_recording);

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
                                let mut st = rt.status();
                                st.recording_active = rec_srv.load(Ordering::Relaxed);
                                st.recording_elapsed_ms = elapsed_srv.load(Ordering::Relaxed);
                                IpcResponse::Status(st)
                            }
                            IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                            IpcRequest::StopRecording => {
                                stop_rec_srv.fetch_add(1, Ordering::SeqCst);
                                if fail_stop_srv.load(Ordering::Relaxed) {
                                    return IpcResponse::Error {
                                        code: "stop_recording_failed".to_string(),
                                        message: "simulated disk write failure".to_string(),
                                    };
                                }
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
                stop_recording_calls,
                shutdown_calls,
                fail_stop_recording,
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
    fn adr0175_i3_a2_recording_guard_blocks_all_sources_and_plans_buttons(cx: &mut TestAppContext) {
        // Test elapsed_ms == 0 as well.
        let daemon = MockDaemon::start("i3", true, 0);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));

        app.update(cx, |this, _| {
            assert_eq!(
                this.bridge_for_test().unwrap().mode(),
                RuntimeMode::AttachedClient
            );
            // Cached UI state says false, live IPC Status says true with elapsed_ms == 0.
            this.state.audio_status.recording_active = false;
            this.state.audio_status.recording_elapsed_ms = 0;

            for source in [
                QuitRequestSource::CmdQ,
                QuitRequestSource::MenuQuit,
                QuitRequestSource::WindowClose,
                QuitRequestSource::TrayQuitGui,
            ] {
                this.quit_confirmation = None;
                let outcome = this.request_quit(source);
                assert_eq!(
                    outcome,
                    QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon),
                    "source={source:?}"
                );
                let state = this.quit_confirmation.as_ref().expect("confirmation open");
                assert_eq!(state.plan.target_mode, QuitTargetMode::DetachKeepDaemon);
                assert_eq!(state.plan.cancel_label, "Cancel");
                assert_eq!(
                    state.plan.keep_running_label,
                    Some("Quit GUI (Keep Recording)")
                );
                assert_eq!(state.plan.stop_and_quit_label, "Stop Recording & Quit");
                assert_eq!(
                    state.plan.reasons,
                    vec![QuitGuardReason::RecordingActive { elapsed_ms: 0 }]
                );
            }

            // TrayStopEngineAndQuit => StopEngine 2-choice plan (keep_running_label == None).
            this.quit_confirmation = None;
            let outcome = this.request_quit(QuitRequestSource::TrayStopEngineAndQuit);
            assert_eq!(
                outcome,
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::StopEngine)
            );
            let state = this.quit_confirmation.as_ref().expect("confirmation open");
            assert_eq!(state.plan.keep_running_label, None);
            assert_eq!(state.plan.stop_and_quit_label, "Stop Recording & Quit");

            // Tray dispatch maps ShowConfirmation -> ShowQuitConfirmation and reveals window.
            this.quit_confirmation = None;
            this.window_visible = false;
            assert_eq!(
                this.dispatch_tray_action(TrayAction::QuitGuiKeepDaemon),
                TrayDispatchOutcome::ShowQuitConfirmation
            );
            assert!(this.window_visible);
            this.quit_confirmation = None;
            this.window_visible = false;
            assert_eq!(
                this.dispatch_tray_action(TrayAction::StopEngineAndQuit),
                TrayDispatchOutcome::ShowQuitConfirmation
            );
            assert!(this.window_visible);

            assert!(this.bridge_for_test().unwrap().is_connected());
            assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);
        });

        // Also verify EmbeddedInGui produces StopEngine 2-choice plan via cached/live recording.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let emb_dir =
            PathBuf::from("/tmp").join(format!("vx175-i3-emb-{}-{nanos}", std::process::id()));
        let emb_rt = emb_dir.join("rt");
        let emb_cfg = emb_dir.join("config.toml");
        let _ = fs::remove_dir_all(&emb_dir);
        fs::create_dir_all(&emb_rt).unwrap();
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.outputs.push(OutputDevice::new("out", "Stream"));
        vfs::save_config(&emb_cfg, &cfg).unwrap();

        let emb_plan = build_quit_confirmation_plan(
            QuitTargetMode::StopEngine,
            vec![QuitGuardReason::RecordingActive { elapsed_ms: 5_000 }],
        )
        .expect("plan");
        assert_eq!(emb_plan.keep_running_label, None);
        assert_eq!(emb_plan.stop_and_quit_label, "Stop Recording & Quit");
        assert!(emb_plan.message.contains("00:05"));

        let emb_app =
            cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, emb_cfg, emb_rt));
        emb_app.update(cx, |this, _| {
            assert_eq!(
                this.bridge_for_test().unwrap().mode(),
                RuntimeMode::EmbeddedInGui
            );
            assert_eq!(
                this.request_quit(QuitRequestSource::TrayQuitGui),
                QuitRequestOutcome::Ignored
            );
        });
        let _ = fs::remove_dir_all(&emb_dir);
    }

    #[gpui::test]
    fn adr0175_i4_a3_flush_and_os_mute_restore_follow_target_mode(cx: &mut TestAppContext) {
        // Case A: AttachedClient DetachKeepDaemon flushes config, does NOT restore OS mute, does NOT stop daemon.
        let daemon = MockDaemon::start("i4a", false, 0);
        let cfg_a = daemon.cfg_path.clone();
        let rt_a = daemon.rt_dir.clone();
        let (mock_mute_a, mute_state_a) = MockOsMuteBackend::new(false);
        let app_a = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_a, rt_a));
        app_a.update(cx, |this, _| {
            this.set_os_output_mute_backend_for_test(Box::new(mock_mute_a));
            this.toggle_os_output_mute();
            assert!(mute_state_a.lock().unwrap().muted);
            let set_calls_before = mute_state_a.lock().unwrap().set_calls.len();

            let mut edited = this.bridge_for_test().unwrap().config().clone();
            edited.inputs[0].gain_db = -6.0;
            this.bridge_mut_for_test().unwrap().commit(edited).unwrap();
            assert!(this.bridge_for_test().unwrap().pending_save());

            let outcome = this.request_quit(QuitRequestSource::CmdQ);
            assert_eq!(
                outcome,
                QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
            );
            assert!(!this.bridge_for_test().unwrap().pending_save());
            assert_eq!(
                mute_state_a.lock().unwrap().set_calls.len(),
                set_calls_before,
                "DetachKeepDaemon must not restore OS mute"
            );
            assert!(mute_state_a.lock().unwrap().muted);
            assert!(!this.stop_engine_on_exit);
        });
        drop(app_a);
        cx.run_until_parked();
        assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);
        assert!(
            mute_state_a.lock().unwrap().muted,
            "Drop in AttachedClient must not restore OS mute"
        );

        let saved_cfg = vfs::load_config(&daemon.cfg_path)
            .unwrap()
            .expect("config must exist");
        assert!((saved_cfg.inputs[0].gain_db - (-6.0)).abs() < 1e-4);

        // Case B: AttachedClient TrayStopEngineAndQuit flushes config, restores OS mute, sends Shutdown.
        let cfg_b = daemon.cfg_path.clone();
        let rt_b = daemon.rt_dir.clone();
        let (mock_mute_b, mute_state_b) = MockOsMuteBackend::new(false);
        let app_b = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_b, rt_b));
        app_b.update(cx, |this, _| {
            this.set_os_output_mute_backend_for_test(Box::new(mock_mute_b));
            this.toggle_os_output_mute();
            assert!(mute_state_b.lock().unwrap().muted);
            let set_calls_before = mute_state_b.lock().unwrap().set_calls.len();

            let mut edited = this.bridge_for_test().unwrap().config().clone();
            edited.inputs[0].gain_db = -9.0;
            this.bridge_mut_for_test().unwrap().commit(edited).unwrap();
            assert!(this.bridge_for_test().unwrap().pending_save());

            let outcome = this.request_quit(QuitRequestSource::TrayStopEngineAndQuit);
            assert_eq!(
                outcome,
                QuitRequestOutcome::ProceedQuit(QuitTargetMode::StopEngine)
            );
            assert!(!this.bridge_for_test().unwrap().pending_save());
            assert_eq!(
                mute_state_b.lock().unwrap().set_calls.len(),
                set_calls_before + 1,
                "StopEngine must restore OS mute once"
            );
            assert!(!mute_state_b.lock().unwrap().muted);
            assert!(this.stop_engine_on_exit);
        });
        assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 1);
        let saved_cfg_b = vfs::load_config(&daemon.cfg_path)
            .unwrap()
            .expect("config must exist");
        assert!((saved_cfg_b.inputs[0].gain_db - (-9.0)).abs() < 1e-4);
    }

    #[gpui::test]
    fn adr0175_i5_a2_repeat_cmd_q_and_escape_cancel_preserve_state(cx: &mut TestAppContext) {
        let daemon = MockDaemon::start("i5", true, 12_500);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));

        app.update(cx, |this, _| {
            let first = this.request_quit(QuitRequestSource::CmdQ);
            assert_eq!(
                first,
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
            );
            let first_snapshot = this.quit_confirmation.clone().expect("confirmation open");

            // Repeat Cmd+Q and other quit sources keep the existing confirmation intact.
            let repeat = this.request_quit(QuitRequestSource::CmdQ);
            assert_eq!(
                repeat,
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
            );
            assert_eq!(this.quit_confirmation.as_ref(), Some(&first_snapshot));

            let repeat_stop = this.request_quit(QuitRequestSource::TrayStopEngineAndQuit);
            assert_eq!(
                repeat_stop,
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
            );
            assert_eq!(this.quit_confirmation.as_ref(), Some(&first_snapshot));

            // Cancel via Escape helper clears confirmation and keeps recording running.
            assert!(this.cancel_quit_confirmation());
            assert!(this.quit_confirmation.is_none());
            assert!(this.bridge_for_test().unwrap().is_connected());
            assert!(daemon.recording_active.load(Ordering::Relaxed));
            assert_eq!(daemon.stop_recording_calls.load(Ordering::SeqCst), 0);
            assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);

            // Re-open and cancel via QuitConfirmationChoice::Cancel.
            assert_eq!(
                this.request_quit(QuitRequestSource::WindowClose),
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
            );
            assert_eq!(
                this.resolve_quit_confirmation(QuitConfirmationChoice::Cancel),
                QuitRequestOutcome::Ignored
            );
            assert!(this.quit_confirmation.is_none());
            assert!(daemon.recording_active.load(Ordering::Relaxed));
            assert_eq!(daemon.stop_recording_calls.load(Ordering::SeqCst), 0);
        });
    }

    #[gpui::test]
    fn adr0175_i6_a3_stop_recording_failure_aborts_quit(cx: &mut TestAppContext) {
        let daemon = MockDaemon::start("i6", true, 30_000);
        daemon.fail_stop_recording.store(true, Ordering::Relaxed);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));

        app.update(cx, |this, _| {
            this.last_error = None;
            assert_eq!(
                this.request_quit(QuitRequestSource::CmdQ),
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
            );
            let outcome = this.resolve_quit_confirmation(QuitConfirmationChoice::StopActiveAndQuit);
            assert_eq!(outcome, QuitRequestOutcome::Ignored);
            assert!(this.quit_confirmation.is_none());
            let err = this.last_error.as_deref().expect("last_error must be set");
            assert!(
                err.contains("simulated disk write failure"),
                "unexpected last_error: {err}"
            );
            assert!(this.bridge_for_test().unwrap().is_connected());
            assert_eq!(daemon.stop_recording_calls.load(Ordering::SeqCst), 1);
            assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);
            assert!(daemon.recording_active.load(Ordering::Relaxed));
        });
    }

    #[gpui::test]
    fn adr0175_i7_a4_extensible_quit_guard_predicates(cx: &mut TestAppContext) {
        let ctx_rec = QuitGuardContext {
            recording_active: true,
            recording_elapsed_ms: 10_000,
        };
        assert!(evaluate_quit_guards(&[], &ctx_rec).is_empty());
        assert_eq!(
            evaluate_quit_guards(DEFAULT_QUIT_GUARD_PREDICATES, &ctx_rec),
            vec![QuitGuardReason::RecordingActive { elapsed_ms: 10_000 }]
        );

        fn mock_network_send_guard(_ctx: &QuitGuardContext) -> Option<QuitGuardReason> {
            // Simulate an rc3 guard variant using the existing contract.
            Some(QuitGuardReason::RecordingActive { elapsed_ms: 99_000 })
        }

        let custom_preds: &[voxid_gui::quit_guard::QuitGuardPredicate] = &[mock_network_send_guard];
        let daemon = MockDaemon::start("i7", false, 0);
        let cfg_path = daemon.cfg_path.clone();
        let rt_dir = daemon.rt_dir.clone();
        let app = cx.new(move |cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, rt_dir));

        app.update(cx, |this, _| {
            // Default predicates allow immediate quit when not recording.
            // Custom predicate blocks quit through the same request_quit flow.
            let outcome = this.request_quit_with_predicates(QuitRequestSource::CmdQ, custom_preds);
            assert_eq!(
                outcome,
                QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
            );
            let state = this.quit_confirmation.as_ref().expect("confirmation open");
            assert_eq!(
                state.plan.reasons,
                vec![QuitGuardReason::RecordingActive { elapsed_ms: 99_000 }]
            );
            assert!(this.bridge_for_test().unwrap().is_connected());
            assert_eq!(daemon.shutdown_calls.load(Ordering::SeqCst), 0);

            // Empty predicate list proceeds immediately without confirmation.
            this.quit_confirmation = None;
            let open_outcome = this.request_quit_with_predicates(QuitRequestSource::CmdQ, &[]);
            assert_eq!(
                open_outcome,
                QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
            );
        });
    }
}

#[test]
fn adr0175_i7_a4_extensible_quit_guard_predicates_multi_reason_plan() {
    let reasons = vec![
        QuitGuardReason::RecordingActive { elapsed_ms: 65_000 },
        QuitGuardReason::RecordingActive {
            elapsed_ms: 120_000,
        },
    ];
    let detach_plan =
        build_quit_confirmation_plan(QuitTargetMode::DetachKeepDaemon, reasons.clone())
            .expect("multi-reason detach plan");
    assert_eq!(
        detach_plan.keep_running_label,
        Some("Quit GUI (Keep Running)")
    );
    assert_eq!(detach_plan.stop_and_quit_label, "Stop All & Quit");
    assert!(detach_plan.message.contains("01:05"));
    assert!(detach_plan.message.contains("02:00"));

    let stop_plan =
        build_quit_confirmation_plan(QuitTargetMode::StopEngine, reasons).expect("stop plan");
    assert_eq!(stop_plan.keep_running_label, None);
    assert_eq!(stop_plan.stop_and_quit_label, "Stop All & Quit");
}
