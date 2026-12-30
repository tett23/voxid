//! root ADR 0253: a GUI that started without a daemon attaches to it as soon as it answers.
//! The fake daemon uses the endpoint of the OS, so the tests run on Unix and Windows.

#![cfg(not(target_family = "wasm"))]

mod deck_support;

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, TestAppContext};
use voxid::config::{SeQueueConfig, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, EngineError, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, IpcServer,
    RuntimeLock, RuntimeMode, engine_endpoint, negotiate_hello_response,
};
use voxid::ui_state::AudioEngineStatus;
use voxid_gui::app::{DegradedRecoveryFeedback, VoxidApp};
use voxid_gui::state_actions::StateAction;
use voxid_gui::tray::{
    DaemonLifecycleState, TrayAction, TrayBackend, TrayDispatchOutcome, TrayMenuSnapshot,
};

/// Longest wait for something that needs no time of its own; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(60);
/// Wait between two attempts, instead of 2 s.
const INTERVAL: Duration = Duration::from_millis(40);
/// Time in which several attempts end when no daemon listens.
const SEVERAL_ATTEMPTS: Duration = Duration::from_millis(400);
/// Longest time for the tick that attaches (`I4`).
const TICK_BUDGET: Duration = Duration::from_millis(100);
/// How long the client waits for one answer (`CLIENT_IO_TIMEOUT`).
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

const EDITS_NOT_KEPT: &str = "Changes made before the audio service connected were not kept.";

static COUNTER: AtomicU64 = AtomicU64::new(0);
/// Runtime directories whose daemon the GUI tried to start, once per try.
static STARTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Counts the try and starts nothing.
fn counting_spawner(_: &Path, runtime_dir: &Path, _: bool) -> Result<(), EngineError> {
    STARTS.lock().unwrap().push(runtime_dir.to_path_buf());
    Err(EngineError::NotRunning)
}

/// Short path so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("vx253-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dir = Self(dir);
        deck_support::save_files(&dir.config_path(), &daemon_config("Daemon Queue"));
        dir
    }

    fn config_path(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    fn write_config(&self, text: &str) {
        fs::write(self.config_path(), text).unwrap();
    }

    fn starts(&self) -> usize {
        let starts = STARTS.lock().unwrap();
        starts.iter().filter(|dir| **dir == self.0).count()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Configuration that differs from the default one shown without a daemon, also in its SE queues.
fn daemon_config(queue_name: &str) -> VoxidConfig {
    VoxidConfig {
        se_queues: vec![SeQueueConfig {
            id: "queue-1".to_string(),
            name: queue_name.to_string(),
            max_queue_len: 4,
        }],
        ..VoxidConfig::default()
    }
    .normalized()
}

/// What the fake daemon answers and what it has received.
struct Shared {
    stop: AtomicBool,
    silent: AtomicBool,
    /// Becomes silent after the answer to `CatalogList`, the last one needed to attach.
    silent_once_attached: AtomicBool,
    /// Closes the endpoint after the answer to `Hello`.
    ends_after_hello: AtomicBool,
    /// Answers `Status`, `IoDiagnostics`, and `CatalogList` with something else.
    withholds_state: AtomicBool,
    recording: AtomicBool,
    protocol_version: AtomicU32,
    /// Leaves the next `Hello` without an answer in time.
    late_hello: AtomicBool,
    config: Mutex<VoxidConfig>,
    received: Mutex<Vec<(&'static str, Instant)>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            stop: AtomicBool::default(),
            silent: AtomicBool::default(),
            silent_once_attached: AtomicBool::default(),
            ends_after_hello: AtomicBool::default(),
            withholds_state: AtomicBool::default(),
            recording: AtomicBool::default(),
            protocol_version: AtomicU32::new(IPC_PROTOCOL_VERSION),
            late_hello: AtomicBool::default(),
            config: Mutex::new(daemon_config("Daemon Queue")),
            received: Mutex::default(),
        }
    }
}

fn kind(req: &IpcRequest) -> &'static str {
    match req {
        IpcRequest::Hello { .. } => "hello",
        IpcRequest::GetConfig => "config",
        IpcRequest::Status => "status",
        IpcRequest::IoDiagnostics => "io",
        IpcRequest::CatalogList => "catalog",
        IpcRequest::SeQueueStatus { .. } => "se",
        IpcRequest::PlaybackStatus => "playback",
        IpcRequest::PollTelemetry { .. } => "telemetry",
        _ => "operation",
    }
}

impl Shared {
    fn answer(&self, req: &IpcRequest, base: &AudioEngineStatus) -> IpcResponse {
        self.received
            .lock()
            .unwrap()
            .push((kind(req), Instant::now()));
        match req {
            IpcRequest::Hello { protocol_version } => {
                if self.late_hello.swap(false, Ordering::Relaxed) {
                    // Allow for the client thread to reach its read after sending Hello.
                    sleep(ANSWER_TIMEOUT + Duration::from_secs(3));
                }
                if self.ends_after_hello.load(Ordering::Relaxed) {
                    self.stop.store(true, Ordering::Relaxed);
                }
                let own_version = self.protocol_version.load(Ordering::Relaxed);
                if own_version == IPC_PROTOCOL_VERSION {
                    negotiate_hello_response(*protocol_version, None, 0)
                } else {
                    IpcResponse::Hello {
                        protocol_version: own_version,
                        engine_version: "9.9.9".to_string(),
                        shm_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION,
                        telemetry_shm_name: None,
                        config_revision: 0,
                    }
                }
            }
            IpcRequest::GetConfig => IpcResponse::Config(self.config.lock().unwrap().clone()),
            IpcRequest::Status | IpcRequest::IoDiagnostics | IpcRequest::CatalogList
                if self.withholds_state.load(Ordering::Relaxed) =>
            {
                IpcResponse::Ok
            }
            IpcRequest::Status => IpcResponse::Status(AudioEngineStatus {
                running: true,
                recording_active: self.recording.load(Ordering::Relaxed),
                ..base.clone()
            }),
            IpcRequest::IoDiagnostics => IpcResponse::IoDiagnostics(Default::default()),
            IpcRequest::CatalogList => {
                if self.silent_once_attached.load(Ordering::Relaxed) {
                    self.silent.store(true, Ordering::Relaxed);
                }
                IpcResponse::Catalog(Default::default())
            }
            IpcRequest::SeQueueStatus { .. } => IpcResponse::SeQueueStatus(Vec::new()),
            _ => IpcResponse::Ok,
        }
    }

    fn received(&self) -> Vec<&'static str> {
        let received = self.received.lock().unwrap();
        received.iter().map(|(kind, _)| *kind).collect()
    }

    fn count(&self, kind: &str) -> usize {
        self.received().iter().filter(|got| **got == kind).count()
    }

    fn hello_times(&self) -> Vec<Instant> {
        let received = self.received.lock().unwrap();
        received
            .iter()
            .filter(|(kind, _)| *kind == "hello")
            .map(|(_, at)| *at)
            .collect()
    }
}

struct FakeDaemon {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &TempDir) -> Self {
        Self::start_with(dir, Shared::default())
    }

    fn start_with(dir: &TempDir, shared: Shared) -> Self {
        let lock = RuntimeLock::acquire(&dir.0).unwrap();
        let server = IpcServer::bind(engine_endpoint(&dir.0)).unwrap();
        let base = AudioEngineRuntime::new_in_process(
            shared.config.lock().unwrap().clone(),
            RuntimeMode::HeadlessDaemon,
        )
        .unwrap()
        .status();
        let shared = Arc::new(shared);
        let thread = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                let _lock = lock;
                while !shared.stop.load(Ordering::Relaxed) {
                    if !shared.silent.load(Ordering::Relaxed) {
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
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

#[derive(Default)]
struct FakeTray {
    actions: VecDeque<TrayAction>,
    snapshot: Option<TrayMenuSnapshot>,
}

impl TrayBackend for FakeTray {
    fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot) {
        self.snapshot = Some(snapshot.clone());
    }

    fn try_recv_action(&mut self) -> Option<TrayAction> {
        self.actions.pop_front()
    }
}

/// Opens the app, which fails to attach unless a daemon answers already.
fn open_app(cx: &mut TestAppContext, dir: &TempDir) -> Entity<VoxidApp> {
    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_and_spawner_for_test(
            cx,
            dir.config_path(),
            dir.0.clone(),
            Some(counting_spawner),
        )
    });
    app.update(cx, |app, _| {
        assert!(app.bridge_mode().is_none());
        app.bridge_link_mut_for_test()
            .set_auto_attach_interval_for_test(INTERVAL);
    });
    app
}

fn tick_until(app: &mut VoxidApp, what: &str, done: impl Fn(&VoxidApp) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(app) {
        assert!(Instant::now() < deadline, "timed out: {what}");
        let _ = app.tick_ui_outcome();
        sleep(Duration::from_millis(1));
    }
}

fn tick_until_attached(app: &mut VoxidApp) {
    tick_until(app, "attach", |app| app.bridge_mode().is_some());
    assert_eq!(app.bridge_mode(), Some(RuntimeMode::AttachedClient));
}

/// Ticks for `time` and returns whether any tick asked for a redraw of the app.
fn tick_for(app: &mut VoxidApp, time: Duration) -> bool {
    let until = Instant::now() + time;
    let mut dirty = false;
    while Instant::now() < until {
        dirty |= app.tick_ui_outcome().app_dirty;
        sleep(Duration::from_millis(1));
    }
    dirty
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        sleep(Duration::from_millis(1));
    }
}

/// Lets the thread finish an attachment that no tick receives.
fn let_attach_finish(app: &mut VoxidApp, daemon: &FakeDaemon) {
    wait_until("the last answer", || daemon.shared.count("catalog") > 0);
    sleep(Duration::from_millis(200));
    assert!(app.bridge_mode().is_none());
}

/// Fixes the clock, so that only the attachment can ask for a redraw.
fn settle_clock(app: &mut VoxidApp) {
    app.set_now_ms_override_for_test(Some(0));
    let _ = app.tick_ui_outcome();
}

fn edit(app: &mut VoxidApp) {
    let mode = app.desired_config.howling_guard.mode.next();
    assert!(app.dispatch_with_undo(StateAction::SetHowlingProtectionMode { mode }));
}

#[gpui::test]
fn adr0253_i1_i2_late_daemon_is_attached_without_an_operation(cx: &mut TestAppContext) {
    for recording in [false, true] {
        let dir = TempDir::new();
        let app = open_app(cx, &dir);
        app.update(cx, |app, _| {
            let starts = dir.starts();
            assert_eq!(starts, 1, "the startup tries to start the daemon");
            assert!(app.last_error.is_some());
            settle_clock(app);
            assert!(!tick_for(app, SEVERAL_ATTEMPTS), "nothing changes");
            assert_eq!(
                *app.bridge_link().disconnected_lifecycle(),
                DaemonLifecycleState::Disconnected
            );

            let daemon = FakeDaemon::start_with(
                &dir,
                Shared {
                    recording: AtomicBool::new(recording),
                    ..Shared::default()
                },
            );
            tick_until_attached(app);
            assert_eq!(dir.starts(), starts);
            assert_eq!(
                daemon.shared.received()[..5],
                ["hello", "config", "status", "io", "catalog"]
            );
            assert_eq!(app.last_error, None);
            assert_eq!(app.state.audio_status.recording_active, recording);
            assert!(app.state.audio_status.running);

            let _ = tick_for(app, SEVERAL_ATTEMPTS);
            assert_eq!(app.state.audio_status.recording_active, recording);
            assert_eq!(daemon.shared.count("operation"), 0);
            assert_eq!(daemon.shared.count("catalog"), 1, "attached once");
        });
    }
}

#[gpui::test]
fn adr0253_i1_i3_silent_endpoint_is_retried_one_at_a_time(cx: &mut TestAppContext) {
    // Keep the retry delay longer than the fake server’s extra Hello delay, so the
    // server’s blocking handler cannot satisfy the lower-bound assertion on its own.
    const PAUSE: Duration = Duration::from_secs(4);
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        app.bridge_link_mut_for_test()
            .set_auto_attach_interval_for_test(PAUSE);
        let daemon = FakeDaemon::start_with(
            &dir,
            Shared {
                late_hello: AtomicBool::new(true),
                ..Shared::default()
            },
        );
        tick_until_attached(app);
        // An attempt that did not wait for the end of the first one would be a third `Hello`. The
        // attached bridge makes another connection for its periodic questions.
        assert_eq!(daemon.shared.received()[..3], ["hello", "hello", "config"]);
        let hellos = daemon.shared.hello_times();
        let between = hellos[1] - hellos[0];
        let expected = ANSWER_TIMEOUT + PAUSE;
        assert!(
            between >= expected - Duration::from_millis(100),
            "{between:?}"
        );
        assert_eq!(dir.starts(), 1);
    });
}

#[gpui::test]
fn adr0253_i1_hidden_window_attaches(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let mut tray = FakeTray::default();
        let _ = app.dispatch_tray_action(TrayAction::ToggleWindowVisibility);
        assert!(!app.resident().is_visible());
        let _ = app.poll_tray_backend(&mut tray);
        let label = tray.snapshot.as_ref().unwrap().daemon_status_label.clone();
        assert_eq!(label, "Daemon: Disconnected");

        let _daemon = FakeDaemon::start(&dir);
        let deadline = Instant::now() + PATIENCE;
        while app.bridge_mode().is_none() {
            assert!(Instant::now() < deadline, "timed out: attach");
            let _ = app.poll_tray_backend(&mut tray);
            sleep(Duration::from_millis(1));
        }
        let label = tray.snapshot.as_ref().unwrap().daemon_status_label.clone();
        assert!(label.starts_with("Daemon: Running"), "{label}");
        assert!(!app.resident().is_visible());
    });
}

/// Returns the time of the tick that attaches to a daemon that no longer answers, without the
/// inspection of the driver, which runs `codesign` where the driver is installed.
fn time_of_attaching_tick(cx: &mut TestAppContext, with_diagnosis: bool) -> Duration {
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        if with_diagnosis {
            app.open_degraded_diagnosis_modal();
        }
        let _ = app.tick_ui_outcome();
        let daemon = FakeDaemon::start_with(
            &dir,
            Shared {
                silent_once_attached: AtomicBool::new(true),
                ..Shared::default()
            },
        );
        let_attach_finish(app, &daemon);

        let started = Instant::now();
        let _ = app.tick_ui_outcome();
        let time = started.elapsed();
        assert!(app.bridge_mode().is_some());
        let bridge = app.bridge_for_test().unwrap();
        let started = Instant::now();
        let _ = (bridge.driver_status(), bridge.refresh_preflight());
        let time = time.saturating_sub(started.elapsed());
        assert_eq!(
            app.desired_config,
            *daemon.shared.config.lock().unwrap(),
            "the configuration has arrived before the silence"
        );
        assert!(app.state.audio_status.running);
        assert_eq!(
            app.degraded_diagnosis_modal.feedback.is_some(),
            with_diagnosis
        );
        if let Some(feedback) = &app.degraded_diagnosis_modal.feedback {
            assert!(
                matches!(feedback, DegradedRecoveryFeedback::Succeeded { .. }),
                "{feedback:?}"
            );
        }
        time
    })
}

#[gpui::test]
fn adr0253_i4_attaching_does_not_block_the_tick(cx: &mut TestAppContext) {
    for with_diagnosis in [false, true] {
        // A tick that waits for the daemon waits every time; a busy machine delays only some.
        let mut times = Vec::new();
        while times.iter().all(|time| *time > TICK_BUDGET) {
            assert!(times.len() < 5, "diagnosis {with_diagnosis}: {times:?}");
            times.push(time_of_attaching_tick(cx, with_diagnosis));
        }
    }
}

#[gpui::test]
fn adr0253_i1_state_missing_at_first_is_read_later(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let daemon = FakeDaemon::start_with(
            &dir,
            Shared {
                withholds_state: AtomicBool::new(true),
                ..Shared::default()
            },
        );
        tick_until_attached(app);
        assert_eq!(app.desired_config, daemon_config("Daemon Queue"));
        assert!(!app.state.audio_status.running);

        daemon
            .shared
            .withholds_state
            .store(false, Ordering::Relaxed);
        tick_until(app, "the engine state", |app| {
            app.audio_status_state_label() == "ACTIVE"
        });
        assert_eq!(app.desired_config, daemon_config("Daemon Queue"));
    });
}

#[gpui::test]
fn adr0253_i5_i6_manual_reconnect_replaces_auto_attach(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let mut tray = FakeTray::default();
        let _ = app.tick_ui_outcome();
        assert!(!app.is_bridge_reinit_in_progress());
        assert!(app.tray_menu_snapshot().restart_daemon_enabled);

        // The manual reconnection fails, and the automatic one goes on.
        tray.actions.push_back(TrayAction::RestartDaemon);
        assert_eq!(
            app.poll_tray_backend(&mut tray),
            [TrayDispatchOutcome::RestartDaemonStarted]
        );
        tick_until(app, "manual failure", |app| {
            !app.is_bridge_reinit_in_progress()
        });
        assert!(app.bridge_mode().is_none());
        assert_eq!(dir.starts(), 2);
        assert!(matches!(
            app.bridge_link().disconnected_lifecycle(),
            DaemonLifecycleState::Error { .. }
        ));
        let _ = tick_for(app, SEVERAL_ATTEMPTS);
        assert_eq!(dir.starts(), 2);
        let daemon = FakeDaemon::start(&dir);
        tick_until_attached(app);
        assert_eq!(dir.starts(), 2);
        assert_eq!(app.last_error, None);
        drop(daemon);
    });

    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        // The automatic result has arrived, but the user presses `Restart Daemon` first.
        let _ = app.tick_ui_outcome();
        let daemon = FakeDaemon::start(&dir);
        let_attach_finish(app, &daemon);
        let mut newer = daemon_config("Daemon Queue");
        newer.audio.buffer_frames = 512;
        daemon.shared.config.lock().unwrap().clone_from(&newer);
        daemon.shared.silent.store(true, Ordering::Relaxed);
        sleep(Duration::from_millis(50));

        let mut tray = FakeTray::default();
        assert!(app.tray_menu_snapshot().restart_daemon_enabled);
        tray.actions.push_back(TrayAction::RestartDaemon);
        assert_eq!(
            app.poll_tray_backend(&mut tray),
            [TrayDispatchOutcome::RestartDaemonStarted]
        );
        assert!(app.is_bridge_reinit_in_progress());
        let _ = tick_for(app, SEVERAL_ATTEMPTS);
        assert!(app.bridge_mode().is_none(), "the old result is dropped");
        assert!(app.is_bridge_reinit_in_progress());

        daemon.shared.silent.store(false, Ordering::Relaxed);
        tick_until_attached(app);
        assert!(!app.is_bridge_reinit_in_progress());
        assert_eq!(app.desired_config, newer);
        assert_eq!(daemon.shared.count("config"), 2);
        assert_eq!(daemon.shared.count("catalog"), 2);
        assert_eq!(dir.starts(), 1);
    });
}

#[gpui::test]
fn adr0253_i6_exit_drops_a_finished_attach(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let _ = app.tick_ui_outcome();
        let daemon = FakeDaemon::start(&dir);
        let_attach_finish(app, &daemon);
        let resident = app.resident_mut_for_test();
        resident.begin_exit(false);
        resident.commit_quit();

        let _ = tick_for(app, SEVERAL_ATTEMPTS);
        let _ = app.poll_tray_backend(&mut FakeTray::default());
        assert!(app.bridge_mode().is_none());
        assert_eq!(daemon.shared.count("hello"), 1, "no attempt follows");
    });
}

#[gpui::test]
fn adr0253_i7_unanswered_attempts_keep_the_reason(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let daemon = FakeDaemon::start_with(
        &dir,
        Shared {
            protocol_version: AtomicU32::new(IPC_PROTOCOL_VERSION + 99),
            ..Shared::default()
        },
    );
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_clock(app);
        let shown = |app: &VoxidApp| {
            (
                app.bridge_link().disconnected_lifecycle().clone(),
                app.last_error.clone(),
            )
        };
        let mismatch = shown(app);
        assert!(matches!(mismatch.0, DaemonLifecycleState::Error { .. }));

        // The same refusal, then no daemon at all.
        assert!(!tick_for(app, SEVERAL_ATTEMPTS));
        assert!(daemon.shared.count("hello") > 2, "it is tried again");
        let hellos = daemon.shared.hello_times();
        // The first one is the startup. A busy machine can delay the reading of a request.
        for pair in hellos[1..].windows(2) {
            assert!(pair[1] - pair[0] >= INTERVAL / 2, "{hellos:?}");
        }
        assert_eq!(shown(app), mismatch);
        drop(daemon);
        assert!(!tick_for(app, SEVERAL_ATTEMPTS));
        assert_eq!(shown(app), mismatch);

        // A daemon that answers `Hello` and ends before it gives its configuration.
        let daemon = FakeDaemon::start_with(
            &dir,
            Shared {
                ends_after_hello: AtomicBool::new(true),
                ..Shared::default()
            },
        );
        wait_until("hello", || daemon.shared.count("hello") > 0);
        assert!(!tick_for(app, SEVERAL_ATTEMPTS));
        assert_eq!(shown(app), mismatch);
        assert!(app.bridge_mode().is_none());
        assert_eq!(dir.starts(), 0);
    });
}

#[gpui::test]
fn adr0253_i1_i8_refused_daemon_is_attached_after_a_fix(cx: &mut TestAppContext) {
    // A daemon of another version, first seen after the startup, is replaced.
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let daemon = FakeDaemon::start_with(
            &dir,
            Shared {
                protocol_version: AtomicU32::new(IPC_PROTOCOL_VERSION + 99),
                ..Shared::default()
            },
        );
        tick_until(app, "version mismatch", |app| {
            matches!(
                app.bridge_link().disconnected_lifecycle(),
                DaemonLifecycleState::Error { message } if app.last_error.as_ref() == Some(message)
            )
        });
        daemon
            .shared
            .protocol_version
            .store(IPC_PROTOCOL_VERSION, Ordering::Relaxed);
        tick_until_attached(app);
        assert_eq!(app.last_error, None);
        assert_eq!(app.audio_status_state_label(), "ACTIVE");
    });

    // `config.toml` is broken from the start, and fixed later.
    let dir = TempDir::new();
    let valid = fs::read_to_string(dir.config_path()).unwrap();
    dir.write_config("invalid = [toml\n");
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let failure = app.last_error.clone();
        assert!(failure.is_some());
        settle_clock(app);
        let daemon = FakeDaemon::start(&dir);
        assert!(!tick_for(app, SEVERAL_ATTEMPTS));
        assert!(daemon.shared.count("hello") > 1);
        assert_eq!(daemon.shared.count("config"), 0);
        assert_eq!(app.last_error, failure);
        assert_eq!(
            *app.bridge_link().disconnected_lifecycle(),
            DaemonLifecycleState::Disconnected
        );
        dir.write_config(&valid);
        tick_until_attached(app);
        assert_eq!(app.last_error, None);
    });

    // An error about something else is neither replaced by a refusal nor cleared.
    let dir = TempDir::new();
    let app = open_app(cx, &dir);
    app.update(cx, |app, _| {
        app.last_error = Some("could not open the file".to_string());
        let daemon = FakeDaemon::start_with(
            &dir,
            Shared {
                protocol_version: AtomicU32::new(IPC_PROTOCOL_VERSION + 99),
                ..Shared::default()
            },
        );
        tick_until(app, "version mismatch", |app| {
            matches!(
                app.bridge_link().disconnected_lifecycle(),
                DaemonLifecycleState::Error { .. }
            )
        });
        assert_eq!(app.last_error.as_deref(), Some("could not open the file"));
        daemon
            .shared
            .protocol_version
            .store(IPC_PROTOCOL_VERSION, Ordering::Relaxed);
        tick_until_attached(app);
        assert_eq!(app.last_error.as_deref(), Some("could not open the file"));
    });
}

#[gpui::test]
fn adr0253_i9_edits_before_attaching_are_reported_and_not_undone(cx: &mut TestAppContext) {
    for manual in [false, true] {
        for edits in 0..=2 {
            let dir = TempDir::new();
            let file = fs::read_to_string(dir.config_path()).unwrap();
            let app = open_app(cx, &dir);
            app.update(cx, |app, _| {
                app.open_degraded_diagnosis_modal();
                for _ in 0..edits {
                    edit(app);
                }
                if edits == 2 {
                    assert!(app.undo_config(), "leaves an entry to redo as well");
                }
                let daemon = FakeDaemon::start(&dir);
                if manual {
                    let _ = app.dispatch_tray_action(TrayAction::RestartDaemon);
                }
                tick_until_attached(app);
                assert_eq!(app.desired_config, daemon_config("Daemon Queue"));
                assert!(app.undo_stack.is_empty() && app.redo_stack.is_empty());
                assert_eq!(
                    app.last_error.as_deref(),
                    (edits > 0).then_some(EDITS_NOT_KEPT),
                    "manual {manual}, edits {edits}"
                );
                match app.degraded_diagnosis_modal.feedback.as_ref().unwrap() {
                    DegradedRecoveryFeedback::Failed { message } => assert_eq!(
                        (edits > 0, message.as_str()),
                        (
                            true,
                            format!("Audio engine reconnected with a problem: {EDITS_NOT_KEPT}")
                                .as_str()
                        )
                    ),
                    feedback => assert_eq!(edits, 0, "{feedback:?}"),
                }
                assert!(!app.undo_config() && !app.redo_config());

                let _ = tick_for(app, SEVERAL_ATTEMPTS);
                assert_eq!(app.desired_config, daemon_config("Daemon Queue"));
                assert_eq!(daemon.shared.count("operation"), 0);
                assert_eq!(fs::read_to_string(dir.config_path()).unwrap(), file);
            });
        }
    }
}
