//! root ADR 0260: the GUI shows a daemon that is still starting, and does not call it silent.

#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use gpui::{Entity, TestAppContext, VisualTestContext};
use voxid::config::{AudioTrackConfig, InputDevice, OutputDevice, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, EngineStateFile, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
    RuntimeMode, STARTUP_GRACE, engine_endpoint, engine_state_path, negotiate_hello_response,
};
use voxid::ui_state::ChannelId;
use voxid_gui::app::VoxidApp;
use voxid_gui::degraded::DegradedAction;
use voxid_gui::tray::{TrayAction, TrayBackend, TrayMenuSnapshot};

const MIC: ChannelId = ChannelId(0);
const PATIENCE: Duration = Duration::from_secs(60);

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vx260g-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), toml::to_string(&config()).unwrap()).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config() -> VoxidConfig {
    VoxidConfig {
        inputs: vec![InputDevice::new("mic", "Mic")],
        outputs: vec![OutputDevice::new("out-1", "Main Out")],
        ..VoxidConfig::default()
    }
    .normalized()
}

/// Daemon that answers until it is silent.
struct FakeDaemon {
    stop: Arc<AtomicBool>,
    silent: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &Path) -> Self {
        let lock = RuntimeLock::acquire(dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(dir)).unwrap();
        let mut status = AudioEngineRuntime::new_in_process(config(), RuntimeMode::HeadlessDaemon)
            .unwrap()
            .status();
        status.running = true;
        let (stop, silent) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
        let thread = std::thread::spawn({
            let (stop, silent) = (Arc::clone(&stop), Arc::clone(&silent));
            move || {
                let _lock = lock;
                while !stop.load(Ordering::Relaxed) {
                    if !silent.load(Ordering::Relaxed) {
                        let _ = server.poll(|req| match req {
                            IpcRequest::Hello { protocol_version } => {
                                negotiate_hello_response(protocol_version, None, 0)
                            }
                            IpcRequest::Status => IpcResponse::Status(status.clone()),
                            IpcRequest::GetConfig => IpcResponse::Config(config()),
                            _ => IpcResponse::Ok,
                        });
                    }
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Self {
            stop,
            silent,
            thread: Some(thread),
        }
    }

    fn set_silent(&self, is_silent: bool) {
        self.silent.store(is_silent, Ordering::Relaxed);
        // The answers of a `poll` that already runs are written before the silence.
        sleep(Duration::from_millis(50));
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

fn open_app<'a>(
    cx: &'a mut TestAppContext,
    dir: &TempDir,
) -> (Entity<VoxidApp>, &'a mut VisualTestContext) {
    let (config_path, runtime_dir) = (dir.0.join("config.toml"), dir.0.clone());
    cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, runtime_dir)
    })
}

fn tick_at(app: &mut VoxidApp, now_ms: u64) -> &'static str {
    app.set_now_ms_override_for_test(Some(now_ms));
    let _ = app.tick_ui_outcome();
    app.audio_status_state_label()
}

fn tick_until(app: &mut VoxidApp, now_ms: u64, what: &str, done: impl Fn(&VoxidApp) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        tick_at(app, now_ms);
        if done(app) {
            return;
        }
        assert!(Instant::now() < deadline, "{what} never happens");
        sleep(Duration::from_millis(5));
    }
}

/// Makes the attached daemon silent. The first question without an answer is of 20,000 ms.
fn silence(app: &mut VoxidApp, daemon: &FakeDaemon) {
    tick_until(app, 10_000, "the answers", |app| {
        !app.is_waiting_for_daemon_for_test()
    });
    daemon.set_silent(true);
    tick_at(app, 20_000);
}

#[derive(Default)]
struct RecordingTray(Vec<TrayMenuSnapshot>);

impl TrayBackend for RecordingTray {
    fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot) {
        self.0.push(snapshot.clone());
    }

    fn try_recv_action(&mut self) -> Option<TrayAction> {
        None
    }
}

#[gpui::test]
fn adr0260_i4_starting_daemon_is_shown_as_starting(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir.0);
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        silence(app, &daemon);
        let state = EngineStateFile::starting(&dir.0);
        assert_eq!(tick_at(app, 22_999), "ACTIVE");
        assert_eq!(tick_at(app, 23_000), "STARTING");
        assert!(app.is_top_bar_degraded());

        let mut tray = RecordingTray::default();
        app.poll_tray_backend(&mut tray);
        let row = &tray.0.last().unwrap().daemon_status_label;
        assert_eq!(row, "Daemon: Starting...");

        let diagnosis = app.current_degraded_diagnosis();
        let reason = &diagnosis.reasons[0];
        assert_eq!(reason.title, "Audio service is starting");
        assert!(
            reason.explanation.ends_with("Wait for it to finish."),
            "{}",
            reason.explanation
        );
        let mut actions = diagnosis.actions.iter();
        assert!(actions.any(|action| action.label == "Restart Daemon" && action.enabled));

        // An operation is refused, and changes nothing.
        app.apply_channel_gain_db(MIC, -9.0);
        let error = app.last_error.clone().unwrap();
        assert!(
            error.contains(
                "the audio daemon is still starting, so nothing was changed; try again when it is ready"
            ),
            "{error}"
        );
        assert_eq!(app.state.channel(MIC).unwrap().gain_db, 0.0);

        // Longer than a question waits for its answer.
        for step in 1..=100 {
            assert_eq!(tick_at(app, 23_000 + step * 250), "STARTING");
            sleep(Duration::from_millis(60));
        }

        // An answer returns to the state before, and the reason for the refusal disappears.
        state.mark_ready();
        daemon.set_silent(false);
        tick_until(app, 48_250, "attached again", |app| {
            app.audio_status_state_label() == "ACTIVE"
        });
        assert_eq!(app.last_error, None);
    });
}

/// A daemon that finished its start gets the usual 3 seconds before it counts as silent.
#[gpui::test]
fn adr0260_i4_silence_after_the_start_is_not_responding(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir.0);
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        silence(app, &daemon);
        let state = EngineStateFile::starting(&dir.0);
        assert_eq!(tick_at(app, 23_000), "STARTING");
        state.mark_ready();
        // The files are read once a second.
        assert_eq!(tick_at(app, 23_999), "STARTING");
        assert_eq!(tick_at(app, 24_000), "STARTING");
        assert_eq!(tick_at(app, 26_999), "STARTING");
        assert_eq!(tick_at(app, 27_000), "NOT RESPONDING");
        drop(state);
        daemon.set_silent(false);
    });
}

/// Without `engine.state`, with one of an ended start, and with one that is too old, the display
/// is as before.
#[gpui::test]
fn adr0260_i4_other_silent_daemons_are_not_responding(cx: &mut TestAppContext) {
    for case in ["none", "ready", "overdue"] {
        let dir = TempDir::new();
        let daemon = FakeDaemon::start(&dir.0);
        let (app, cx) = cx.add_window_view(|_window, cx| {
            let (config_path, runtime_dir) = (dir.0.join("config.toml"), dir.0.clone());
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, runtime_dir)
        });
        app.update(cx, |app, _| {
            silence(app, &daemon);
            let state = (case != "none").then(|| EngineStateFile::starting(&dir.0));
            if let Some(state) = &state {
                if case == "ready" {
                    state.mark_ready();
                } else {
                    let file = fs::File::options()
                        .write(true)
                        .open(engine_state_path(&dir.0))
                        .unwrap();
                    file.set_modified(SystemTime::now() - STARTUP_GRACE)
                        .unwrap();
                }
            }
            assert_eq!(tick_at(app, 22_999), "ACTIVE", "{case}");
            assert_eq!(tick_at(app, 23_000), "NOT RESPONDING", "{case}");
            daemon.set_silent(false);
        });
    }
}

/// The patience for a daemon that decodes audio files is not for one that is starting.
#[gpui::test]
fn adr0260_i4_starting_daemon_is_shown_while_audio_files_load(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start(&dir.0);
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        silence(app, &daemon);
        let bridge = app.bridge_mut_for_test().unwrap();
        let mut next = bridge.config().clone();
        next.bgm_deck.tracks.push(AudioTrackConfig {
            id: "a".to_string(),
            name: "A".to_string(),
            path: "a.wav".to_string(),
            playback_mode: Default::default(),
        });
        bridge.commit(next).unwrap();
        assert!(bridge.is_background_commit_pending());
        assert_eq!(tick_at(app, 22_999), "ACTIVE");
        assert_eq!(tick_at(app, 24_000), "ACTIVE");
        let state = EngineStateFile::starting(&dir.0);
        // The files are read once a second.
        assert_eq!(tick_at(app, 25_000), "STARTING");
        drop(state);
        daemon.set_silent(false);
    });
}

/// A GUI that is not attached gives the start of the daemon as the reason when it cannot connect.
#[gpui::test]
fn adr0260_failed_reconnection_names_the_starting_daemon(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let lock = RuntimeLock::acquire(&dir.0).unwrap();
    let state = EngineStateFile::starting(&dir.0);
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        assert!(app.bridge().is_none());
        for is_starting in [true, false] {
            if !is_starting {
                state.mark_ready();
            }
            app.last_error = None;
            assert!(app.trigger_degraded_action(DegradedAction::RetryAudioIo));
            assert!(app.is_bridge_reinit_in_progress());
            tick_until(app, 10_000, "the failure", |app| {
                !app.is_bridge_reinit_in_progress()
            });
            let error = app.last_error.clone().unwrap();
            assert_eq!(
                error.contains("The audio service is still starting and does not answer yet."),
                is_starting,
                "{error}"
            );
        }
    });
    drop(state);
    drop(lock);
}
