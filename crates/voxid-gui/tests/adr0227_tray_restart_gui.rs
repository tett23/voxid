#![cfg(not(target_arch = "wasm32"))]

use std::time::{Duration, Instant};

use voxid_gui::gui_restart::{
    GuiRestartLauncher, OsGuiRestartLauncher, plan_gui_restart_command, wait_for_pid_exit,
};

#[test]
fn root_adr0227_i6_os_launcher_reports_missing_executable() {
    let missing =
        std::env::temp_dir().join(format!("voxid-adr0227-missing-{}-gui", std::process::id()));
    let command = plan_gui_restart_command(missing, Vec::new(), std::process::id());
    let mut launcher = OsGuiRestartLauncher;
    assert!(launcher.launch(&command).is_err());
}

/// `started` is taken before the child, which lives for at least 300 ms, is spawned.
fn assert_waits_until_child_exits(started: Instant, mut child: std::process::Child) {
    let pid = child.id();
    // Reap the child on another thread, as the previous GUI's parent would, so the
    // PID disappears once the child exits.
    let reaper = std::thread::spawn(move || {
        let _ = child.wait();
    });
    let observed_exit = wait_for_pid_exit(pid, Duration::from_secs(10));
    let waited = started.elapsed();
    assert!(observed_exit, "wait_for_pid_exit timed out for PID {pid}");
    reaper.join().expect("reaper thread");
    // Compare with the child's own lifetime: on Windows the exit wakes both waiting threads
    // at once, so their clocks can be read in either order. Allow one 16 ms timer tick.
    assert!(
        waited >= Duration::from_millis(280),
        "wait returned after {waited:?}, before the child exited"
    );
}

#[cfg(unix)]
#[test]
fn root_adr0227_a4_wait_returns_after_sleeping_child_exits_unix() {
    let started = Instant::now();
    let child = std::process::Command::new("sleep")
        .arg("0.3")
        .spawn()
        .expect("spawn sleep");
    assert_waits_until_child_exits(started, child);
}

#[cfg(windows)]
#[test]
fn root_adr0227_a4_wait_returns_after_sleeping_child_exits_windows() {
    let started = Instant::now();
    // Two echo requests are one second apart. PowerShell is not used, because its start alone
    // can take longer than the 10 s limit on a busy CI runner.
    let child = std::process::Command::new("ping")
        .args(["-n", "2", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("spawn ping");
    assert_waits_until_child_exits(started, child);
}

#[test]
fn root_adr0227_a4_wait_times_out_while_process_lives() {
    let started = Instant::now();
    assert!(!wait_for_pid_exit(
        std::process::id(),
        Duration::from_millis(200)
    ));
    // Windows waits in timer ticks of about 16 ms and can return up to one tick early.
    assert!(started.elapsed() >= Duration::from_millis(180));
}

#[cfg(unix)]
mod app {
    use super::*;
    use std::collections::VecDeque;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use voxid::config::VoxidConfig;
    use voxid::engine::EngineError;
    use voxid_gui::app::VoxidApp;
    use voxid_gui::bridge::TestDaemon;
    use voxid_gui::gui_restart::{GUI_RESTART_WAIT_PID_ENV, GuiRestartCommand};
    use voxid_gui::quit_guard::{DEFAULT_QUIT_GUARD_PREDICATES, QuitRequestSource};
    use voxid_gui::tray::{TrayAction, TrayBackend, TrayDispatchOutcome, TrayMenuSnapshot};

    /// Records every launch and answers with a fixed result.
    #[derive(Default)]
    struct RecordingLauncher {
        calls: Vec<GuiRestartCommand>,
        fail_with: Option<String>,
    }

    impl RecordingLauncher {
        fn failing(reason: &str) -> Self {
            Self {
                calls: Vec::new(),
                fail_with: Some(reason.to_string()),
            }
        }
    }

    impl GuiRestartLauncher for RecordingLauncher {
        fn launch(&mut self, command: &GuiRestartCommand) -> Result<(), String> {
            self.calls.push(command.clone());
            self.fail_with.clone().map_or(Ok(()), Err)
        }
    }

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let dir =
            std::env::temp_dir().join(format!("vx227-{label}-{}-{n}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_valid_config(path: &Path) {
        let cfg = VoxidConfig::default().normalized();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, toml::to_string_pretty(&cfg).unwrap()).unwrap();
    }

    fn failing_spawner(_cfg: &Path, _rt: &Path, _config_exists: bool) -> Result<(), EngineError> {
        Err(EngineError::NotRunning)
    }

    #[derive(Default)]
    struct MockTrayBackend {
        actions: VecDeque<TrayAction>,
        snapshots: Vec<TrayMenuSnapshot>,
    }

    impl TrayBackend for MockTrayBackend {
        fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot) {
            self.snapshots.push(snapshot.clone());
        }

        fn try_recv_action(&mut self) -> Option<TrayAction> {
            self.actions.pop_front()
        }
    }

    /// Routes `RestartGui` through the mock tray backend, as the tray loop does.
    fn select_restart_gui(app: &mut VoxidApp) -> TrayDispatchOutcome {
        let mut tray = MockTrayBackend::default();
        tray.actions.push_back(TrayAction::RestartGui);
        let outcomes = app.poll_tray_backend(&mut tray);
        assert_eq!(outcomes.len(), 1);
        outcomes[0]
    }

    fn start_recording(app: &mut VoxidApp, elapsed_ms: u64) {
        app.state.audio_status.recording_active = true;
        app.state.audio_status.recording_elapsed_ms = elapsed_ms;
    }

    /// Opens the restart-GUI confirmation through the tray while recording.
    fn open_gui_restart_confirmation(app: &mut VoxidApp) {
        start_recording(app, 5_000);
        assert_eq!(
            app.dispatch_tray_action(TrayAction::RestartGui),
            TrayDispatchOutcome::ShowGuiRestartConfirmation
        );
        assert!(app.ui.gui_restart_confirmation().is_some());
    }

    /// Builds a `VoxidApp` whose bridge is `None` (no daemon answers).
    fn with_detached_app(
        label: &str,
        cx: &mut gpui::TestAppContext,
        f: impl FnOnce(&mut VoxidApp),
    ) {
        let root = temp_dir(label);
        let rt_dir = root.join("rt");
        fs::create_dir_all(&rt_dir).unwrap();
        let cfg_path = root.join("config.toml");
        write_valid_config(&cfg_path);
        let (view, cx) = cx.add_window_view(|_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_and_spawner_for_test(
                cx,
                cfg_path.clone(),
                rt_dir.clone(),
                Some(failing_spawner),
            )
        });
        view.update(cx, |app, _cx| {
            assert!(app.bridge_mode().is_none());
            f(app);
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn root_adr0227_i4_restarting_ignores_restart_gui(cx: &mut gpui::TestAppContext) {
        with_detached_app("i4", cx, |app| {
            start_recording(app, 1_000);
            // A bridge reinitialization in flight projects `Restarting` (ADR 0174).
            app.bridge_link_mut_for_test()
                .set_reinit_op_id_for_test(Some(1));
            assert!(!app.tray_menu_snapshot().restart_gui_enabled);
            assert_eq!(select_restart_gui(app), TrayDispatchOutcome::None);
            assert!(!app.is_quit_committed());
            assert!(app.bridge_mode().is_none());
            assert!(app.ui.gui_restart_confirmation().is_none());
            app.bridge_link_mut_for_test()
                .set_reinit_op_id_for_test(None);
        });
    }

    #[gpui::test]
    fn root_adr0227_i4_committed_quit_ignores_restart_gui(cx: &mut gpui::TestAppContext) {
        with_detached_app("i4-committed", cx, |app| {
            let mut launcher = RecordingLauncher::default();
            assert!(app.execute_gui_restart(&mut launcher));
            start_recording(app, 1_000);
            assert_eq!(select_restart_gui(app), TrayDispatchOutcome::None);
            assert!(app.ui.gui_restart_confirmation().is_none());
            assert_eq!(launcher.calls.len(), 1);
        });
    }

    #[gpui::test]
    fn root_adr0227_i9_recording_opens_confirmation_from_tray_resident(
        cx: &mut gpui::TestAppContext,
    ) {
        with_detached_app("i9", cx, |app| {
            start_recording(app, 0);
            app.resident_mut_for_test().enter_tray_resident();
            assert_eq!(
                select_restart_gui(app),
                TrayDispatchOutcome::ShowGuiRestartConfirmation
            );
            let plan = app
                .ui
                .gui_restart_confirmation()
                .cloned()
                .expect("confirmation");
            assert_eq!(plan.title, "Restart GUI While Recording?");
            assert!(plan.message.contains("00:00"), "{}", plan.message);
            assert!(app.resident().is_visible());
            assert!(!app.resident().is_tray_resident());
            assert!(!app.is_quit_committed());
        });
    }

    #[gpui::test]
    fn root_adr0227_i10_not_recording_restarts_without_confirmation(cx: &mut gpui::TestAppContext) {
        with_detached_app("i10", cx, |app| {
            assert!(!app.state.audio_status.recording_active);
            assert_eq!(select_restart_gui(app), TrayDispatchOutcome::RestartGui);
            assert!(app.ui.gui_restart_confirmation().is_none());
            assert!(!app.is_quit_committed());
        });
    }

    #[gpui::test]
    fn root_adr0227_i13_reselecting_keeps_single_confirmation(cx: &mut gpui::TestAppContext) {
        with_detached_app("i13-self", cx, |app| {
            open_gui_restart_confirmation(app);
            let before = app.ui.gui_restart_confirmation().cloned();
            app.resident_mut_for_test().hide();
            assert_eq!(
                select_restart_gui(app),
                TrayDispatchOutcome::ShowGuiRestartConfirmation
            );
            assert_eq!(app.ui.gui_restart_confirmation(), before.as_ref());
            assert!(app.resident().is_visible());
        });
    }

    #[gpui::test]
    fn root_adr0227_i13_open_quit_confirmation_is_kept(cx: &mut gpui::TestAppContext) {
        with_detached_app("i13-quit", cx, |app| {
            start_recording(app, 3_000);
            let _ = app.request_quit(QuitRequestSource::CmdQ);
            let quit_before = app.ui.quit_confirmation().cloned();
            assert!(quit_before.is_some());
            assert_eq!(
                select_restart_gui(app),
                TrayDispatchOutcome::ShowWindowFromTray
            );
            assert_eq!(app.ui.quit_confirmation(), quit_before.as_ref());
            assert!(app.ui.gui_restart_confirmation().is_none());
        });
    }

    #[gpui::test]
    fn root_adr0227_i13_open_daemon_restart_confirmation_is_kept(cx: &mut gpui::TestAppContext) {
        with_detached_app("i13-daemon", cx, |app| {
            start_recording(app, 3_000);
            assert_eq!(
                app.dispatch_tray_action(TrayAction::RestartDaemon),
                TrayDispatchOutcome::ConfirmRestartWhileRecording
            );
            let restart_before = app.ui.restart_confirmation();
            assert!(restart_before.is_some());
            assert_eq!(
                select_restart_gui(app),
                TrayDispatchOutcome::ShowWindowFromTray
            );
            assert_eq!(app.ui.restart_confirmation(), restart_before);
            assert!(app.ui.gui_restart_confirmation().is_none());
        });
    }

    #[gpui::test]
    fn root_adr0227_i14_quit_requests_close_gui_restart_confirmation(
        cx: &mut gpui::TestAppContext,
    ) {
        with_detached_app("i14-quit", cx, |app| {
            for source in [
                QuitRequestSource::CmdQ,
                QuitRequestSource::MenuQuit,
                QuitRequestSource::WindowClose,
                QuitRequestSource::TrayQuitGui,
                QuitRequestSource::TrayStopEngineAndQuit,
            ] {
                let _ = app.cancel_quit_confirmation();
                open_gui_restart_confirmation(app);
                let _ = app.request_quit_with_predicates(source, DEFAULT_QUIT_GUARD_PREDICATES);
                assert!(app.ui.gui_restart_confirmation().is_none(), "{source:?}");
            }
        });
    }

    #[gpui::test]
    fn root_adr0227_i14_daemon_restart_closes_gui_restart_confirmation(
        cx: &mut gpui::TestAppContext,
    ) {
        with_detached_app("i14-daemon", cx, |app| {
            open_gui_restart_confirmation(app);
            let _ = app.dispatch_tray_action(TrayAction::RestartDaemon);
            assert!(app.ui.gui_restart_confirmation().is_none());
        });
    }

    #[gpui::test]
    fn root_adr0227_i11_cancel_closes_without_launching(cx: &mut gpui::TestAppContext) {
        with_detached_app("i11", cx, |app| {
            open_gui_restart_confirmation(app);
            assert!(app.cancel_gui_restart());
            assert!(app.ui.gui_restart_confirmation().is_none());
            assert!(!app.is_quit_committed());
            assert!(!app.cancel_gui_restart());
        });
    }

    #[gpui::test]
    fn root_adr0227_i11_escape_closes_confirmation(cx: &mut gpui::TestAppContext) {
        with_detached_app("i11-esc", cx, |app| {
            open_gui_restart_confirmation(app);
            assert_ne!(app.handle_escape_key(), voxid_gui::app::EscapeOutcome::None);
            assert!(app.ui.gui_restart_confirmation().is_none());
            assert!(!app.is_quit_committed());
        });
    }

    #[gpui::test]
    fn root_adr0227_i12_confirm_launches_once_while_still_recording(cx: &mut gpui::TestAppContext) {
        with_detached_app("i12-ok", cx, |app| {
            open_gui_restart_confirmation(app);
            let mut launcher = RecordingLauncher::default();
            assert!(app.confirm_gui_restart(&mut launcher));
            assert_eq!(launcher.calls.len(), 1);
            assert!(app.ui.gui_restart_confirmation().is_none());
            assert!(app.is_quit_committed());
            let command = &launcher.calls[0];
            assert_eq!(command.program, std::env::current_exe().unwrap());
            assert_eq!(
                command.args,
                std::env::args_os().skip(1).collect::<Vec<_>>()
            );
            assert_eq!(
                command.env,
                vec![(
                    GUI_RESTART_WAIT_PID_ENV.into(),
                    std::process::id().to_string().into()
                )]
            );
        });
    }

    #[gpui::test]
    fn root_adr0227_i12_confirm_skips_launch_when_restarting(cx: &mut gpui::TestAppContext) {
        with_detached_app("i12-restarting", cx, |app| {
            open_gui_restart_confirmation(app);
            app.bridge_link_mut_for_test()
                .set_reinit_op_id_for_test(Some(1));
            let mut launcher = RecordingLauncher::default();
            assert!(!app.confirm_gui_restart(&mut launcher));
            assert!(launcher.calls.is_empty());
            assert!(app.ui.gui_restart_confirmation().is_none());
            assert!(!app.is_quit_committed());
            app.bridge_link_mut_for_test()
                .set_reinit_op_id_for_test(None);
        });
    }

    #[gpui::test]
    fn root_adr0227_i5_commit_keeps_engine_running_when_detached(cx: &mut gpui::TestAppContext) {
        with_detached_app("i5", cx, |app| {
            let mut launcher = RecordingLauncher::default();
            assert!(app.execute_gui_restart(&mut launcher));
            assert_eq!(launcher.calls.len(), 1);
            assert!(!app.resident().stops_engine_on_exit());
            assert!(app.is_quit_committed());
        });
    }

    #[gpui::test]
    fn root_adr0227_i6_launch_failure_keeps_gui_when_detached(cx: &mut gpui::TestAppContext) {
        with_detached_app("i6", cx, |app| {
            app.last_error = None;
            let mut launcher = RecordingLauncher::failing("spawn failed");
            assert!(!app.execute_gui_restart(&mut launcher));
            assert!(!app.is_quit_committed());
            let err = app.last_error.clone().expect("last_error");
            assert!(err.contains("spawn failed"), "{err}");
        });
    }

    /// Builds a `VoxidApp` attached to an in-process daemon (root ADR 0226 section 11).
    fn with_attached_app(
        label: &str,
        cx: &mut gpui::TestAppContext,
        f: impl FnOnce(&mut VoxidApp, &Path),
    ) {
        let root = temp_dir(label);
        let rt_dir = root.join("rt");
        fs::create_dir_all(&rt_dir).unwrap();
        let cfg_path = root.join("config.toml");
        write_valid_config(&cfg_path);
        let daemon = TestDaemon::start(&cfg_path, &rt_dir).expect("test daemon");
        let (view, cx) = cx.add_window_view(|_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_and_spawner_for_test(
                cx,
                cfg_path.clone(),
                rt_dir.clone(),
                Some(failing_spawner),
            )
        });
        view.update(cx, |app, _cx| {
            assert!(app.bridge().is_some_and(|b| b.is_connected()));
            f(app, &rt_dir);
        });
        drop(daemon);
        let _ = fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn root_adr0227_i5_commit_detaches_without_stopping_daemon(cx: &mut gpui::TestAppContext) {
        with_attached_app("i5-attached", cx, |app, rt_dir| {
            let mut launcher = RecordingLauncher::default();
            assert!(app.execute_gui_restart(&mut launcher));
            assert!(!app.resident().stops_engine_on_exit());
            assert!(app.is_quit_committed());
            assert!(app.bridge().is_some());
            // The daemon still holds its runtime lock: no StopEngine was sent.
            std::thread::sleep(Duration::from_millis(200));
            assert!(voxid::engine::is_runtime_lock_held(rt_dir));
        });
    }

    #[gpui::test]
    fn root_adr0227_i6_launch_failure_keeps_bridge_connected(cx: &mut gpui::TestAppContext) {
        with_attached_app("i6-attached", cx, |app, _rt_dir| {
            let mut launcher = RecordingLauncher::failing("spawn failed");
            assert!(!app.execute_gui_restart(&mut launcher));
            assert!(!app.is_quit_committed());
            assert!(app.bridge().is_some_and(|b| b.is_connected()));
            assert!(app.last_error.is_some());
        });
    }

    #[gpui::test]
    fn root_adr0227_i11_cancel_keeps_bridge_connected(cx: &mut gpui::TestAppContext) {
        with_attached_app("i11-attached", cx, |app, _rt_dir| {
            // The test daemon is not recording, so place the confirmation directly.
            app.ui
                .open_overlay(voxid_gui::app::OverlayState::GuiRestartConfirmation(
                    voxid_gui::quit_guard::build_gui_restart_confirmation_plan(vec![
                        voxid_gui::quit_guard::QuitGuardReason::RecordingActive { elapsed_ms: 0 },
                    ])
                    .unwrap(),
                ))
                .unwrap();
            assert!(app.cancel_gui_restart());
            assert!(app.ui.gui_restart_confirmation().is_none());
            assert!(!app.is_quit_committed());
            assert!(app.bridge().is_some_and(|b| b.is_connected()));
        });
    }
}
