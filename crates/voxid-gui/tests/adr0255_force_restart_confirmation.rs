//! root ADR 0255: the GUI offers to end a daemon only after a restart of the user found that it
//! does not exit, and never without a confirmation.

#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, TestAppContext};
use voxid::config::VoxidConfig;
use voxid::daemon::ExpectedDaemon;
use voxid::engine::{
    AudioEngineRuntime, EngineError, EngineStateFile, IpcRequest, IpcResponse, IpcServer,
    LockHolder, PreviewPhase, PreviewSnapshot, RuntimeLock, RuntimeMode, engine_endpoint,
    negotiate_hello_response,
};
use voxid::file_source::DecodedAudioClip;
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::app::{OverlayKind, OverlayState, VoxidApp, WaveformEditorSession};
use voxid_gui::bridge::{DaemonRestartController, DaemonRestartError};
use voxid_gui::degraded::DegradedAction;
use voxid_gui::tray::{TrayAction, TrayBackend, TrayDispatchOutcome, TrayMenuSnapshot};

/// Longest wait for something that needs no time of its own; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(60);

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vx255g-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        voxid::fs::save_config(&dir.join("config.toml"), &VoxidConfig::default()).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    silent: AtomicBool,
    /// The daemon keeps the lock, but takes no connection.
    refuses: AtomicBool,
    recording_ms: AtomicU64,
}

impl Shared {
    fn answer(&self, req: &IpcRequest, base: &AudioEngineStatus) -> IpcResponse {
        match req {
            IpcRequest::Hello { protocol_version } => {
                negotiate_hello_response(*protocol_version, None, 0)
            }
            IpcRequest::Status => {
                let recording_ms = self.recording_ms.load(Ordering::Relaxed);
                IpcResponse::Status(AudioEngineStatus {
                    running: true,
                    recording_active: recording_ms > 0,
                    recording_elapsed_ms: recording_ms,
                    ..base.clone()
                })
            }
            IpcRequest::PreviewPlay { .. } => IpcResponse::Preview(PreviewSnapshot {
                preview_id: 1,
                phase: PreviewPhase::Playing,
                cursor_frames: 0,
                total_frames: 48_000 * 600,
                monitor_audible: true,
                error: None,
            }),
            IpcRequest::GetConfig => IpcResponse::Config(VoxidConfig::default().normalized()),
            _ => IpcResponse::Ok,
        }
    }
}

struct FakeDaemon {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &TempDir, silent: bool) -> Self {
        let lock = RuntimeLock::acquire(&dir.0).unwrap();
        let server = IpcServer::bind(engine_endpoint(&dir.0)).unwrap();
        let config = VoxidConfig::default().normalized();
        let base = AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon)
            .unwrap()
            .status();
        let shared = Arc::new(Shared::default());
        shared.silent.store(silent, Ordering::Relaxed);
        let thread = std::thread::spawn({
            let shared = Arc::clone(&shared);
            let dir = dir.0.clone();
            move || {
                let _lock = lock;
                let state = EngineStateFile::starting(&dir);
                state.mark_ready();
                let mut server = Some(server);
                while !shared.stop.load(Ordering::Relaxed) {
                    if shared.refuses.load(Ordering::Relaxed) {
                        server = None;
                    }
                    if !shared.silent.load(Ordering::Relaxed)
                        && let Some(server) = &server
                    {
                        let _ = server.poll(|req| shared.answer(&req, &base));
                    }
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    fn set_silent(&self, silent: bool) {
        self.shared.silent.store(silent, Ordering::Relaxed);
        // The answers of a `poll` that already runs are written before this returns.
        sleep(Duration::from_millis(50));
    }

    fn refuse_connections(&self) {
        self.shared.refuses.store(true, Ordering::Relaxed);
        // Let the server close its socket before asking for a restart.
        sleep(Duration::from_millis(50));
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

type Answer = Result<(), DaemonRestartError>;

/// Remembers the `force` of every call, and answers without touching any process.
#[derive(Clone)]
struct FakeRestart {
    forces: Arc<Mutex<Vec<bool>>>,
    answer: Arc<dyn Fn(bool) -> Answer + Send + Sync>,
}

impl FakeRestart {
    fn new(answer: impl Fn(bool) -> Answer + Send + Sync + 'static) -> Self {
        Self {
            forces: Arc::default(),
            answer: Arc::new(answer),
        }
    }

    fn forces(&self) -> Vec<bool> {
        self.forces.lock().unwrap().clone()
    }
}

impl DaemonRestartController for FakeRestart {
    fn restart_and_wait(&self, _: &Path, dir: &Path, force: Option<ExpectedDaemon>) -> Answer {
        if let Some(expected) = force {
            // The one that the prompt has shown, and not just any daemon.
            let identity = LockHolder::find(dir).unwrap().identity;
            assert_eq!(expected, ExpectedDaemon(Some(identity.unwrap())));
        }
        self.forces.lock().unwrap().push(force.is_some());
        (self.answer)(force.is_some())
    }
}

fn still_running() -> Answer {
    Err(DaemonRestartError::StillRunning {
        message: "did not exit".to_string(),
    })
}

fn never_spawn(_: &Path, _: &Path, _: bool) -> Result<(), EngineError> {
    Err(EngineError::NotRunning)
}

fn open_app(cx: &mut TestAppContext, dir: &TempDir) -> Entity<VoxidApp> {
    cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_and_spawner_for_test(
            cx,
            dir.0.join("config.toml"),
            dir.0.clone(),
            Some(never_spawn),
        )
    })
}

fn use_restart(app: &mut VoxidApp, restart: &FakeRestart) {
    app.bridge_mut_for_test()
        .unwrap()
        .set_daemon_restart_controller_for_test(restart.clone());
}

fn tick_until(app: &mut VoxidApp, what: &str, done: impl Fn(&VoxidApp) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(app) {
        assert!(Instant::now() < deadline, "timed out: {what}");
        let _ = app.tick_ui_outcome();
        sleep(Duration::from_millis(1));
    }
}

fn is_asked(app: &VoxidApp) -> bool {
    app.active_overlay_kind() == OverlayKind::ForceRestartConfirmation
}

fn is_restarting(app: &VoxidApp) -> bool {
    app.tray_menu_snapshot().daemon_status_label == "Daemon: Restarting..."
}

fn prompt(app: &VoxidApp) -> String {
    app.ui.force_restart_confirmation().unwrap().message()
}

fn tick_for(app: &mut VoxidApp, time: Duration) {
    let until = Instant::now() + time;
    while Instant::now() < until {
        let _ = app.tick_ui_outcome();
        sleep(Duration::from_millis(1));
    }
}

#[gpui::test]
fn adr0255_i5_i6_forced_only_after_the_prompt_that_tells_of_the_recording(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir, false);
    let app = open_app(cx, &dir);
    let restart = FakeRestart::new(|_| still_running());
    app.update(cx, |app, _| {
        use_restart(app, &restart);
        daemon.shared.recording_ms.store(754_000, Ordering::Relaxed);
        tick_until(app, "recording", |app| {
            app.state.audio_status.recording_active
        });
        daemon.refuse_connections();
        assert_eq!(
            app.dispatch_tray_action(TrayAction::RestartDaemon),
            TrayDispatchOutcome::ConfirmRestartWhileRecording
        );
        assert!(app.confirm_restart_daemon());
        tick_until(app, "prompt", is_asked);
        let pid = std::process::id();
        let expected = format!(
            "The daemon (PID {pid}) did not stop. It was recording (12:34) when it last answered. Force Restart ends the daemon and the recording now. The file is kept, but up to about 5 seconds at its end can be missing. voxid record repair can recover part of them."
        );
        assert_eq!(prompt(app), expected);

        assert!(app.cancel_force_restart());
        assert!(!app.confirm_force_restart(), "nothing is confirmed");
        tick_for(app, Duration::from_millis(200));
        assert!(!is_asked(app));
        assert_eq!(restart.forces(), [false]);

        // The GUI has forgotten the recording of a daemon that it lost, but not the last answer.
        assert_eq!(
            app.dispatch_tray_action(TrayAction::RestartDaemon),
            TrayDispatchOutcome::RestartDaemonStarted
        );
        tick_until(app, "prompt again", is_asked);
        assert_eq!(prompt(app), expected);
        assert!(app.confirm_force_restart());
        tick_until(app, "the end of the forced restart", |app| {
            !is_restarting(app)
        });
        assert_eq!(restart.forces(), [false, false, true]);
        // To offer again what has just failed would not help.
        assert!(!is_asked(app));
        assert_eq!(app.last_error.as_deref(), Some("did not exit"));
    });
}

#[gpui::test]
fn adr0255_i5_no_prompt_after_another_failure(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let _daemon = FakeDaemon::start(&dir, false);
    let app = open_app(cx, &dir);
    let restart = FakeRestart::new(|_| Err("cannot start".to_string().into()));
    app.update(cx, |app, _| {
        use_restart(app, &restart);
        app.dispatch_tray_action(TrayAction::RestartDaemon);
        tick_until(app, "the end of the restart", |app| !is_restarting(app));
        assert!(!is_asked(app));
        assert_eq!(app.last_error.as_deref(), Some("cannot start"));
        assert_eq!(restart.forces(), [false]);
    });
}

#[derive(Default)]
struct IdleTray;

impl TrayBackend for IdleTray {
    fn apply_snapshot(&mut self, _: &TrayMenuSnapshot) {}

    fn try_recv_action(&mut self) -> Option<TrayAction> {
        None
    }
}

#[gpui::test]
fn adr0255_prompt_shows_the_hidden_window_and_closes_with_the_daemon(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir, false);
    let app = open_app(cx, &dir);
    let restart = FakeRestart::new(|_| still_running());
    app.update(cx, |app, _| {
            use_restart(app, &restart);
            app.activate_tray();
            app.resident_mut_for_test().enter_tray_resident();
            daemon.refuse_connections();
            app.dispatch_tray_action(TrayAction::RestartDaemon);
            let mut shown = 0;
            let deadline = Instant::now() + PATIENCE;
            while shown == 0 {
                assert!(Instant::now() < deadline, "the window stays hidden");
                let _ = app.tick_ui_outcome();
                shown += app
                    .poll_tray_backend(&mut IdleTray)
                    .iter()
                    .filter(|outcome| **outcome == TrayDispatchOutcome::ShowWindowFromTray)
                    .count();
                sleep(Duration::from_millis(1));
            }
            assert!(is_asked(app) && app.resident().is_visible());
            assert!(app.poll_tray_backend(&mut IdleTray).is_empty());
            let pid = std::process::id();
            assert_eq!(
                prompt(app),
                format!(
                    "The daemon (PID {pid}) did not stop. Force Restart ends it now, and audio stops until the new daemon starts. If a recording started after the last answer, up to about 5 seconds at its end can be missing."
                )
            );
        });
    drop(daemon);
    app.update(cx, |app, _| {
        // It exited after the CLI gave up, so the restart that the user asked for goes on.
        tick_until(app, "the restart goes on", |_| restart.forces().len() == 2);
        assert!(!is_asked(app));
        tick_until(app, "the restart ends", |app| !is_restarting(app));
        assert_eq!(restart.forces(), [false, false]);
        assert!(app.last_error.is_some());
    });
}

#[gpui::test]
fn adr0255_i5_diagnosis_offers_to_force(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir, false);
    let app = open_app(cx, &dir);
    let restart = FakeRestart::new(|_| still_running());
    app.update(cx, |app, _| {
        use_restart(app, &restart);
        daemon.set_silent(true);
        app.set_now_ms_override_for_test(Some(100_000));
        let _ = app.tick_ui_outcome();
        app.set_now_ms_override_for_test(Some(103_000));
        let _ = app.tick_ui_outcome();
        assert_eq!(app.audio_status_state_label(), "NOT RESPONDING");
        let reasons = app.current_degraded_diagnosis().reasons;
        assert!(
            reasons.iter().any(|reason| reason.explanation.ends_with(
                "If it does not recover, press Restart Daemon. If the daemon does not stop, you can then force it. Restarting stops the audio and any recording."
            )),
            "{reasons:?}"
        );
        app.open_degraded_diagnosis_modal();
        assert!(app.trigger_degraded_action(DegradedAction::RestartDaemon));
        tick_until(app, "prompt", is_asked);
        daemon.set_silent(false);
        tick_until(app, "the prompt closes after an answer", |app| {
            !is_asked(app)
        });
        assert_eq!(restart.forces(), [false]);
        // It takes the `Shutdown` that waited for it.
        drop(daemon);
        tick_until(app, "the restart goes on", |_| restart.forces().len() == 2);
        assert_eq!(restart.forces(), [false, false]);
    });
}

/// A GUI that has never been connected asks after the reconnection of the user, not after the
/// automatic ones, and reconnects after the forced restart.
#[gpui::test]
fn adr0255_i5_never_connected(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    let daemon = FakeDaemon::start(&dir, true);
    let shared = Arc::clone(&daemon.shared);
    let restart = FakeRestart::new(move |_| {
        shared.silent.store(false, Ordering::Relaxed);
        Ok(())
    });
    app.update(cx, |app, _| {
        assert!(app.bridge_mode().is_none());
        let link = app.bridge_link_mut_for_test();
        link.set_auto_attach_interval_for_test(Duration::from_millis(10));
        link.set_restart_controller_for_test(restart.clone());
        // An automatic attempt waits 5 s for the answer.
        tick_for(app, Duration::from_secs(7));
        assert!(!is_asked(app));

        assert!(app.trigger_degraded_action(DegradedAction::RetryAudioIo));
        tick_until(app, "prompt", is_asked);
        let pid = std::process::id();
        assert_eq!(
            prompt(app),
            format!(
                "The daemon (PID {pid}) is running but does not answer. Force Restart ends it now. If it is recording, up to about 5 seconds at the end of the file can be missing."
            )
        );
        assert!(restart.forces().is_empty());

        assert!(app.confirm_force_restart());
        tick_until(app, "attached", |app| app.bridge_mode().is_some());
        assert_eq!(restart.forces(), [true]);
        assert_eq!(app.last_error, None);
        assert!(!is_asked(app));
    });
}

#[gpui::test]
fn adr0255_refused_connection_alone_does_not_close_the_prompt(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir, false);
    let app = open_app(cx, &dir);
    let restart = FakeRestart::new(|_| still_running());
    app.update(cx, |app, _| {
        use_restart(app, &restart);
        daemon.refuse_connections();
        app.dispatch_tray_action(TrayAction::RestartDaemon);
        tick_until(app, "prompt", is_asked);
        app.set_now_ms_override_for_test(Some(100_000));
        tick_for(app, Duration::from_millis(50));
        app.set_now_ms_override_for_test(Some(104_000));
        tick_for(app, Duration::from_millis(50));
        assert!(is_asked(app), "the daemon still holds the lock");

        assert!(app.cancel_force_restart());
        drop(daemon);
        app.set_now_ms_override_for_test(Some(106_000));
        tick_for(app, Duration::from_millis(50));
        assert_eq!(restart.forces(), [false], "the user has given it up");
    });
}

#[gpui::test]
fn adr0255_prompt_does_not_wait_for_the_preview_to_stop(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir, false);
    let app = open_app(cx, &dir);
    let restart = FakeRestart::new(|_| still_running());
    app.update(cx, |app, _| {
        use_restart(app, &restart);
        let clip = DecodedAudioClip {
            frames: vec![[0.1, 0.1]; 480].into(),
            sample_rate_hz: 48_000,
        };
        app.ui
            .open_overlay(OverlayState::FoleyEditor(Box::new(
                WaveformEditorSession::from_clip(dir.0.join("a.wav"), "a".to_string(), clip),
            )))
            .unwrap();
        let bridge = app.bridge_mut_for_test().unwrap();
        bridge.start_asset_preview(&dir.0.join("a.wav")).unwrap();
        assert!(bridge.is_foley_preview_playing());
        daemon.set_silent(true);
        app.dispatch_tray_action(TrayAction::RestartDaemon);
        let mut longest = Duration::ZERO;
        while !is_asked(app) {
            let began = Instant::now();
            let _ = app.tick_ui_outcome();
            longest = longest.max(began.elapsed());
            sleep(Duration::from_millis(1));
        }
        assert!(longest < Duration::from_secs(2), "a tick takes {longest:?}");
        assert!(!app.bridge_for_test().unwrap().is_foley_preview_playing());
    });
}
