//! root ADR 0243: the GUI keeps running while the attached daemon does not answer.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext};
use voxid::catalog::{CatalogDeviceEntry, CatalogSnapshot};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig, WindowBoundsConfig};
use voxid::engine::{
    AudioEngineRuntime, BgmPlaybackPhase, FaultReasonKind, FaultedDeviceEntry, FaultedSourceKind,
    IoDiagnosticsSnapshot, IpcRequest, IpcResponse, IpcServer, PlaybackSnapshot, RuntimeLock,
    RuntimeMode, engine_endpoint, negotiate_hello_response,
};
use voxid::ui_state::{AudioEngineStatus, ChannelId};
use voxid_gui::app::{BridgeEffect, VoxidApp};
use voxid_gui::bridge::{DaemonRestartController, DaemonRestartError};
use voxid_gui::monitor_output::{MonitorOutputLabel, monitor_output_label};
use voxid_gui::quit_guard::{
    QuitConfirmationChoice, QuitRequestOutcome, QuitRequestSource, QuitTargetMode,
};
use voxid_gui::tray::{TrayAction, TrayBackend, TrayDispatchOutcome, TrayMenuSnapshot};

type Operation = fn(&mut VoxidApp);

/// Longest wait for something that needs no time of its own; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(60);
/// Longest time for one tick (`A1`).
const TICK_BUDGET: Duration = Duration::from_millis(100);

/// The BGM deck comes first.
const MIC: ChannelId = ChannelId(1);

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new(cfg: &VoxidConfig) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vx243-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), toml::to_string(cfg).unwrap()).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(gain_db: f32) -> VoxidConfig {
    let mut cfg = VoxidConfig {
        inputs: vec![InputDevice {
            gain_db,
            ..InputDevice::new("mic", "Mic")
        }],
        ..VoxidConfig::default()
    };
    cfg.outputs.push(OutputDevice::new("out-1", "Main Out"));
    for id in ["a", "b"] {
        deck_support::add_bgm_track(&mut cfg, id, format!("Name {id}"), format!("{id}.wav"));
    }
    cfg.normalized()
}

/// What the fake daemon answers and what it has received.
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    silent: AtomicBool,
    tripped: AtomicBool,
    connections: AtomicUsize,
    recording_ms: AtomicU64,
    playing: Mutex<Option<String>>,
    received: Mutex<HashMap<&'static str, usize>>,
    /// Physical outputs of `CatalogList`, as UID and name.
    outputs: Mutex<Vec<(&'static str, &'static str)>>,
    /// Leaves `CatalogList`, and with it every later question, without an answer.
    holds_catalog: AtomicBool,
    master_fault: AtomicBool,
}

fn kind(req: &IpcRequest) -> &'static str {
    match req {
        IpcRequest::Hello { .. } => "hello",
        IpcRequest::Status => "status",
        IpcRequest::SeQueueStatus { .. } => "se",
        IpcRequest::PlaybackStatus => "playback",
        IpcRequest::IoDiagnostics => "io",
        IpcRequest::PollTelemetry { .. } => "telemetry",
        IpcRequest::GetConfig => "config",
        IpcRequest::CatalogList => "catalog",
        IpcRequest::Shutdown => "shutdown",
        IpcRequest::CommitConfig { .. } => "commit",
        _ => "operation",
    }
}

/// Daemon that reports a running engine and accepts every request.
struct FakeDaemon {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &Path, cfg: VoxidConfig) -> Self {
        Self::start_with(dir, cfg, Arc::default())
    }

    fn start_with(dir: &Path, cfg: VoxidConfig, shared: Arc<Shared>) -> Self {
        let lock = RuntimeLock::acquire(dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(dir)).unwrap();
        let base = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
            .unwrap()
            .status();
        let thread = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                let _lock = lock;
                while !shared.stop.load(Ordering::Relaxed) {
                    if !shared.silent.load(Ordering::Relaxed) {
                        let _ = server.poll(|req| shared.answer(&req, &base, &cfg));
                        shared
                            .connections
                            .store(server.active_connection_count(), Ordering::Relaxed);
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

    /// Keeps the socket open without reading, like a process stopped by `SIGSTOP`.
    fn set_silent(&self, silent: bool) {
        self.shared.silent.store(silent, Ordering::Relaxed);
        // The answers of a `poll` that already runs are written before this returns.
        sleep(Duration::from_millis(50));
    }

    fn take_received(&self) -> HashMap<&'static str, usize> {
        std::mem::take(&mut *self.shared.received.lock().unwrap())
    }

    fn received(&self, kind: &str) -> usize {
        self.shared
            .received
            .lock()
            .unwrap()
            .get(kind)
            .copied()
            .unwrap_or(0)
    }

    fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::Relaxed)
    }
}

impl Shared {
    fn answer(&self, req: &IpcRequest, base: &AudioEngineStatus, cfg: &VoxidConfig) -> IpcResponse {
        *self.received.lock().unwrap().entry(kind(req)).or_default() += 1;
        match req {
            IpcRequest::Hello { protocol_version } => {
                negotiate_hello_response(*protocol_version, None, 0)
            }
            IpcRequest::Status | IpcRequest::StartRecording { .. } => {
                let recording_ms = self.recording_ms.load(Ordering::Relaxed);
                IpcResponse::Status(AudioEngineStatus {
                    running: true,
                    howling_tripped: self.tripped.load(Ordering::Relaxed),
                    recording_active: recording_ms > 0,
                    recording_elapsed_ms: recording_ms,
                    ..base.clone()
                })
            }
            IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
            IpcRequest::CatalogList => {
                while self.holds_catalog.load(Ordering::Relaxed)
                    && !self.stop.load(Ordering::Relaxed)
                {
                    sleep(Duration::from_millis(1));
                }
                IpcResponse::Catalog(self.catalog())
            }
            IpcRequest::IoDiagnostics if self.master_fault.load(Ordering::Relaxed) => {
                IpcResponse::IoDiagnostics(IoDiagnosticsSnapshot {
                    faulted_devices: vec![FaultedDeviceEntry {
                        device_id: "master-output".to_string(),
                        display_name: "Headphones".to_string(),
                        source_kind: FaultedSourceKind::MasterOutput,
                        direction: None,
                        driver_device: None,
                        reason_kind: FaultReasonKind::DeviceNotFound,
                        raw_error: String::new(),
                    }],
                    ..IoDiagnosticsSnapshot::default()
                })
            }
            IpcRequest::IoDiagnostics => {
                IpcResponse::IoDiagnostics(IoDiagnosticsSnapshot::default())
            }
            IpcRequest::PlaybackStatus => {
                let playing = self.playing.lock().unwrap().clone();
                IpcResponse::Playback(PlaybackSnapshot {
                    settled: true,
                    bgm_phase: if playing.is_some() {
                        BgmPlaybackPhase::Playing
                    } else {
                        BgmPlaybackPhase::Stopped
                    },
                    bgm_track_id: playing,
                    foley_playing: Vec::new(),
                })
            }
            IpcRequest::BgmPlay { track_id, .. } => {
                self.playing.lock().unwrap().clone_from(track_id);
                IpcResponse::Ok
            }
            _ => IpcResponse::Ok,
        }
    }
}

impl Shared {
    fn catalog(&self) -> CatalogSnapshot {
        let outputs = self.outputs.lock().unwrap();
        CatalogSnapshot {
            physical_outputs: outputs
                .iter()
                .map(|(uid, name)| CatalogDeviceEntry {
                    uid: (*uid).to_string(),
                    name: (*name).to_string(),
                    channels: 2,
                    sample_rate_hz: 48_000,
                    is_default: false,
                })
                .collect(),
            ..CatalogSnapshot::default()
        }
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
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

fn tick_at(app: &mut VoxidApp, now_ms: u64) -> bool {
    app.set_now_ms_override_for_test(Some(now_ms));
    app.tick_ui_outcome().app_dirty
}

/// Ticks at `now_ms` until every question asked by then is answered.
fn settle_at(app: &mut VoxidApp, now_ms: u64) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        tick_at(app, now_ms);
        if !app.is_waiting_for_daemon_for_test() {
            return;
        }
        assert!(Instant::now() < deadline, "the daemon never answers");
        sleep(Duration::from_millis(1));
    }
}

/// Lets the config watcher report the file that the test has just written, which would undo the
/// configuration taken from a daemon later.
fn settle_config_watch(app: &mut VoxidApp) {
    let until = Instant::now() + Duration::from_millis(1_000);
    while Instant::now() < until {
        settle_at(app, 5_000);
        sleep(Duration::from_millis(20));
    }
}

/// Ticks at `now_ms` until `done`.
fn tick_until(app: &mut VoxidApp, now_ms: u64, what: &str, done: impl Fn(&VoxidApp) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        tick_at(app, now_ms);
        if done(app) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        sleep(Duration::from_millis(1));
    }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        sleep(Duration::from_millis(5));
    }
}

/// Median time of `run`. A tick that waits for the daemon waits in most of the runs, and a busy
/// machine delays only a few of them.
fn median_time(mut run: impl FnMut(u64)) -> Duration {
    let mut times: Vec<Duration> = (0..21)
        .map(|n| {
            let started = Instant::now();
            run(n);
            started.elapsed()
        })
        .collect();
    times.sort_unstable();
    times[times.len() / 2]
}

/// Makes the attached daemon silent and shows it as not responding at 23,000 ms.
fn make_not_responding(app: &mut VoxidApp, daemon: &FakeDaemon) {
    settle_at(app, 10_000);
    daemon.set_silent(true);
    tick_at(app, 20_000);
    tick_at(app, 23_000);
    assert_eq!(app.audio_status_state_label(), "NOT RESPONDING");
}

fn daemon_row(app: &VoxidApp) -> String {
    app.tray_menu_snapshot().daemon_status_label
}

#[gpui::test]
fn adr0243_i1_i6_a1_silent_daemon_does_not_block_the_tick(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_at(app, 10_000);
        daemon.take_received();
        daemon.set_silent(true);
        let median = median_time(|n| {
            tick_at(app, 20_000 + n * 250);
        });
        assert!(median <= TICK_BUDGET, "a tick takes {median:?}");

        // Questions do not pile up: each of the four kinds is asked at most once until its
        // answer, and once more for `Status`, whose interval follows the real clock.
        daemon.set_silent(false);
        settle_at(app, 25_000);
        let received = daemon.take_received();
        for kind in ["status", "se", "playback", "io"] {
            assert!(
                received.get(kind).copied().unwrap_or(0) <= 2,
                "{received:?}"
            );
        }
    });
}

#[gpui::test]
fn adr0243_i2_i4_not_responding_boundary(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_at(app, 10_000);
        assert_eq!(app.audio_status_state_label(), "ACTIVE");
        let running = daemon_row(app);
        assert!(running.starts_with("Daemon: Running"), "{running}");

        daemon.set_silent(true);
        tick_at(app, 20_000);
        tick_at(app, 22_999);
        assert_eq!(app.audio_status_state_label(), "ACTIVE");
        assert_eq!(daemon_row(app), running);
        assert!(tick_at(app, 23_000), "the change is drawn");
        assert_eq!(app.audio_status_state_label(), "NOT RESPONDING");
        let tray = app.tray_menu_snapshot();
        assert_eq!(tray.daemon_status_label, "Daemon: Not responding");
        assert_eq!(
            tray.icon_state,
            voxid_gui::tray::TrayIconState::Disconnected
        );
        assert!(tray.restart_daemon_enabled && tray.quit_gui_enabled);
        assert!(app.bridge_for_test().unwrap().is_connected());
        let diagnosis = app.current_degraded_diagnosis();
        assert!(
            diagnosis
                .actions
                .iter()
                .any(|action| action.label == "Restart Daemon" && action.enabled),
            "{:?}",
            diagnosis.actions
        );

        daemon.set_silent(false);
        tick_until(app, 23_033, "running again", |app| {
            app.audio_status_state_label() == "ACTIVE"
        });
        assert_eq!(daemon_row(app), running);
    });
}

#[gpui::test]
fn adr0243_i3_operations_are_refused_while_not_responding(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        make_not_responding(app, &daemon);
        daemon.take_received();
        let before = app.bridge_for_test().unwrap().config().clone();

        let operations: [(&str, Operation); 5] = [
            ("gain", |app| app.apply_channel_gain_db(MIC, -9.0)),
            ("bypass", |app| {
                app.apply_master_bypass();
            }),
            ("bgm play", VoxidApp::bgm_play),
            ("bgm switch", |app| app.bgm_switch_track("b")),
            ("remove track", |app| {
                app.remove_bgm_track("b");
            }),
        ];
        for (name, operate) in operations {
            app.last_error = None;
            let started = Instant::now();
            operate(app);
            // Waiting for the daemon would take at least 5 s.
            assert!(started.elapsed() < Duration::from_secs(4), "{name}");
            let error = app.last_error.clone().unwrap_or_default();
            assert!(error.contains("not responding"), "{name}: {error:?}");
            let bridge = app.bridge_for_test().unwrap();
            assert_eq!(bridge.config(), &before, "{name}");
            assert_eq!(app.desired_config, before, "{name}");
        }
        assert_eq!(app.state.channel(MIC).unwrap().gain_db, 0.0);
        assert!(!app.session_audio.master_bypass);
        let on_disk: VoxidConfig =
            toml::from_str(&fs::read_to_string(dir.0.join("config.toml")).unwrap()).unwrap();
        assert_eq!(on_disk.normalized(), before);

        // The reason goes away with its cause, and the refused operations are never sent.
        daemon.set_silent(false);
        tick_until(app, 23_033, "running again", |app| {
            app.audio_status_state_label() == "ACTIVE"
        });
        assert_eq!(app.last_error, None);
        settle_at(app, 24_000);
        assert_eq!(daemon.received("operation"), 0);
        app.apply_channel_gain_db(MIC, -9.0);
        assert_eq!(app.last_error, None);
        assert_eq!(app.state.channel(MIC).unwrap().gain_db, -9.0);
    });
}

#[gpui::test]
fn adr0246_i7_a1_refused_fade_leaves_the_deck_on_the_settings(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        make_not_responding(app, &daemon);
        let before = app.desired_config.bgm_deck.clone();
        app.bgm_set_fade_seconds(before.fade_seconds + 3.0);
        let error = app.last_error.clone().unwrap_or_default();
        assert!(error.contains("not responding"), "{error:?}");
        assert_eq!(app.desired_config.bgm_deck, before);

        // The refused value does not come back with the next operation.
        daemon.set_silent(false);
        tick_until(app, 23_033, "running again", |app| {
            app.audio_status_state_label() == "ACTIVE"
        });
        app.bgm_play();
        assert_eq!(app.last_error, None);
        assert_eq!(
            app.desired_config.bgm_deck.fade_seconds,
            before.fade_seconds
        );
    });
}

#[gpui::test]
fn adr0243_i5_stale_answer_is_dropped(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_at(app, 10_000);
        daemon.take_received();
        tick_at(app, 20_000);
        // The daemon says "stopped", and the operation overtakes that answer.
        wait_until("the question arrives", || daemon.received("playback") == 1);
        sleep(Duration::from_millis(50));
        app.bgm_switch_track("a");
        app.bgm_play();
        assert_eq!(app.bgm_deck_status_label(), "PLAYING");
        *daemon.shared.playing.lock().unwrap() = Some("a".to_string());

        tick_at(app, 20_000);
        assert_eq!(app.bgm_deck_status_label(), "PLAYING");
        assert_eq!(app.last_error, None, "no failed start is reported");

        // The next answer knows the operation.
        settle_at(app, 20_250);
        assert_eq!(app.bgm_deck_status_label(), "PLAYING");
        *daemon.shared.playing.lock().unwrap() = None;
        settle_at(app, 20_500);
        assert_eq!(app.bgm_deck_status_label(), "STOPPED");
    });
}

#[gpui::test]
fn adr0243_i7_quit_keeps_a_silent_daemon(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        make_not_responding(app, &daemon);
        daemon.take_received();
        let started = Instant::now();
        assert_eq!(
            app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
        );
        assert!(started.elapsed() < Duration::from_secs(4));
    });
    daemon.set_silent(false);
    // The thread and its connection end; the other one is not used again before the process exits.
    wait_until("the thread has ended", || daemon.connections() == 1);
    assert_eq!(daemon.received("shutdown"), 0);
    assert_eq!(daemon.received("operation"), 0);
}

#[gpui::test]
fn adr0243_quit_asks_about_the_recording_seen_last(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        daemon.shared.recording_ms.store(4_000, Ordering::Relaxed);
        tick_until(app, 10_000, "recording", |app| {
            app.state.audio_status.recording_active
        });
        make_not_responding(app, &daemon);
        assert_eq!(
            app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
        );
    });
    daemon.set_silent(false);
}

struct HeldRestart(Arc<AtomicBool>);

impl DaemonRestartController for HeldRestart {
    fn restart_and_wait(
        &self,
        _: &Path,
        _: &Path,
        _: Option<voxid::daemon::ExpectedDaemon>,
    ) -> Result<(), DaemonRestartError> {
        while !self.0.load(Ordering::Relaxed) {
            sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}

#[gpui::test]
fn adr0243_restart_works_while_not_responding(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    let release = Arc::new(AtomicBool::new(false));
    app.update(cx, |app, _| {
        settle_config_watch(app);
        make_not_responding(app, &daemon);
        app.apply_channel_gain_db(MIC, -9.0);
        assert!(app.last_error.is_some());
        app.bridge_mut_for_test()
            .unwrap()
            .set_daemon_restart_controller_for_test(HeldRestart(Arc::clone(&release)));
        let started = Instant::now();
        assert_eq!(
            app.dispatch_tray_action(TrayAction::RestartDaemon),
            TrayDispatchOutcome::RestartDaemonStarted
        );
        assert!(started.elapsed() < Duration::from_secs(4));
        tick_at(app, 30_000);
        assert_eq!(daemon_row(app), "Daemon: Restarting...");
    });
    drop(daemon);
    let daemon = FakeDaemon::start(&dir.0, config(-6.0));
    release.store(true, Ordering::Relaxed);
    app.update(cx, |app, _| {
        tick_until(app, 30_000, "restarted", |app| {
            daemon_row(app).starts_with("Daemon: Running")
        });
        settle_at(app, 31_000);
        assert_eq!(app.last_error, None, "the reason goes away with its cause");
        assert_eq!(app.audio_status_state_label(), "ACTIVE");
        assert_eq!(app.state.channel(MIC).unwrap().gain_db, -6.0);
    });
    // One connection for the operations and one for the questions.
    wait_until("no connection is left behind", || daemon.connections() == 2);
}

/// Taking over the configuration of a returned daemon must not wait for it either.
#[gpui::test]
fn adr0243_daemon_that_returns_silent_does_not_block(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_config_watch(app);
        settle_at(app, 10_000);
    });
    drop(daemon);
    app.update(cx, |app, _| {
        let deadline = Instant::now() + PATIENCE;
        while app.audio_status_state_label() != "STOPPED" {
            assert!(Instant::now() < deadline);
            settle_at(app, 10_000);
            sleep(Duration::from_millis(5));
        }
    });
    let shared = Arc::<Shared>::default();
    shared.silent.store(true, Ordering::Relaxed);
    let daemon = FakeDaemon::start_with(&dir.0, config(-6.0), shared);
    app.update(cx, |app, _| {
        let median = median_time(|n| {
            tick_at(app, 20_000 + n * 100);
        });
        assert!(median <= TICK_BUDGET, "a tick takes {median:?}");
        tick_at(app, 23_000);
        assert_eq!(app.audio_status_state_label(), "NOT RESPONDING");
        daemon.set_silent(false);
        tick_until(app, 23_250, "attached again", |app| {
            app.audio_status_state_label() == "ACTIVE"
        });
        assert_eq!(app.state.channel(MIC).unwrap().gain_db, -6.0);
    });
}

/// Edits made while the GUI takes over a returned daemon stay on top of what that daemon answers,
/// also when the debounced save has already written them (root ADR 0241).
#[gpui::test]
fn adr0243_edit_during_reattach_survives(cx: &mut TestAppContext) {
    for saved_before_answer in [false, true] {
        let dir = TempDir::new(&config(0.0));
        let config_path = dir.0.join("config.toml");
        let daemon = FakeDaemon::start(&dir.0, config(0.0));
        let (app, cx) = open_app(cx, &dir);
        app.update(cx, |app, _| {
            settle_config_watch(app);
            assert!(app.layout().show_bottom_deck());
        });
        drop(daemon);
        app.update(cx, |app, _| {
            tick_until(app, 10_000, "daemon lost", |app| {
                app.audio_status_state_label() == "STOPPED"
            });
        });
        let daemon = FakeDaemon::start(&dir.0, config(-6.0));
        app.update(cx, |app, _| {
            // Only a tick takes the answers, so this stops between the question and its answer.
            let deadline = Instant::now() + PATIENCE;
            let mut now_ms = 20_000;
            while daemon.received("config") == 0 {
                assert!(Instant::now() < deadline, "the configuration is never read");
                tick_at(app, now_ms);
                now_ms += 250;
                sleep(Duration::from_millis(20));
            }
            assert_eq!(app.audio_status_state_label(), "STOPPED");

            let bridge = app.bridge_mut_for_test().unwrap();
            let mut layout = bridge.config().ui_layout.clone();
            layout.show_bottom_deck = false;
            bridge.set_ui_layout(layout);
            if saved_before_answer {
                bridge.flush_pending_save().unwrap();
            }
            app.layout_mut_for_test().set_bottom_deck_visible(false);
            app.sync_desired_from_bridge();

            tick_until(app, now_ms, "attached again", |app| {
                app.audio_status_state_label() == "ACTIVE"
            });
            let shown = app.bridge_for_test().unwrap().config().ui_layout.clone();
            assert!(!shown.show_bottom_deck, "saved: {saved_before_answer}");
            assert!(
                !app.layout().show_bottom_deck(),
                "saved: {saved_before_answer}"
            );
            assert_eq!(app.state.channel(MIC).unwrap().gain_db, -6.0);

            let bridge = app.bridge_mut_for_test().unwrap();
            bridge.flush_pending_save().unwrap();
            assert!(!bridge.pending_save());
            assert_eq!(
                daemon.received("commit"),
                1,
                "the daemon learns of the edit once"
            );
            let file = voxid::fs::load_config(&config_path).unwrap().unwrap();
            assert!(!file.ui_layout.show_bottom_deck);
            let mic = file.inputs.iter().find(|input| input.id == "mic").unwrap();
            assert_eq!(mic.gain_db, -6.0);
        });
    }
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
fn adr0243_hidden_window_shows_a_silent_daemon(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_at(app, 10_000);
        app.activate_tray();
        app.resident_mut_for_test().enter_tray_resident();
        daemon.set_silent(true);
        let mut tray = RecordingTray::default();
        let mut poll_at = |app: &mut VoxidApp, now_ms: u64| {
            app.set_now_ms_override_for_test(Some(now_ms));
            app.poll_tray_backend(&mut tray);
            tray.0.last().unwrap().daemon_status_label.clone()
        };
        let median = median_time(|n| {
            poll_at(app, 20_000 + n * 100);
        });
        assert!(median <= TICK_BUDGET, "a poll takes {median:?}");
        assert!(poll_at(app, 22_999).starts_with("Daemon: Running"));
        assert_eq!(poll_at(app, 23_000), "Daemon: Not responding");
        daemon.set_silent(false);
        let deadline = Instant::now() + PATIENCE;
        while !poll_at(app, 23_100).starts_with("Daemon: Running") {
            assert!(Instant::now() < deadline);
            sleep(Duration::from_millis(1));
        }
    });
}

/// Requests in 10 s of ticks every 33 ms. The numbers are those of the version that asked on the
/// UI thread (`A2`). `Status` follows the real clock, so it has its own limit.
#[gpui::test]
fn adr0243_a2_poll_count_is_unchanged(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_at(app, 10_000);
        // Telemetry over IPC is only for a daemon without shared memory.
        daemon.take_received();
        let started = Instant::now();
        for now_ms in (20_000..30_000).step_by(33) {
            settle_at(app, now_ms);
        }
        let received = daemon.take_received();
        let count = |kind: &str| received.get(kind).copied().unwrap_or(0);
        println!("requests in 10 s: {received:?}");
        assert_eq!((count("se"), count("playback"), count("io")), (38, 38, 10));
        let most = started.elapsed().as_millis() / 250 + 1;
        assert!(count("status") as u128 <= most, "{received:?}");
    });
}

fn monitor_label(app: &VoxidApp) -> MonitorOutputLabel {
    monitor_output_label(&app.desired_config, &app.catalog_snapshot)
}

/// Lets the window lose the focus and get it back.
fn refocus(cx: &mut VisualTestContext) {
    cx.deactivate_window();
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
}

fn config_with_monitor(uid: &str) -> VoxidConfig {
    VoxidConfig {
        monitor_device: Some(uid.to_string()),
        ..config(0.0)
    }
}

#[gpui::test]
fn adr0254_i5_refresh_does_not_block_the_tick(cx: &mut TestAppContext) {
    let cfg = config_with_monitor("dac");
    let dir = TempDir::new(&cfg);
    let daemon = FakeDaemon::start(&dir.0, cfg);
    *daemon.shared.outputs.lock().unwrap() = vec![("spk", "Speakers")];
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_config_watch(app);
        settle_at(app, 10_000);
        assert!(monitor_label(app).not_connected);
    });

    daemon.take_received();
    *daemon.shared.outputs.lock().unwrap() = vec![("spk", "Speakers"), ("dac", "FOSTEX HP-A4")];
    daemon.shared.holds_catalog.store(true, Ordering::Relaxed);
    refocus(cx);
    app.update(cx, |app, _| {
        let started = Instant::now();
        tick_at(app, 10_000);
        let first = started.elapsed();
        // A wait for the answer would end only with the transport timeout of 10 s.
        assert!(
            first < Duration::from_secs(5),
            "the first tick takes {first:?}"
        );
        let median = median_time(|n| {
            tick_at(app, 10_001 + n);
        });
        assert!(median <= TICK_BUDGET, "a tick takes {median:?}");
        assert!(monitor_label(app).not_connected);
    });
    let deadline = Instant::now() + PATIENCE;
    while daemon.received("catalog") == 0 {
        assert!(Instant::now() < deadline, "the catalog is never asked for");
        sleep(Duration::from_millis(1));
    }

    daemon.shared.holds_catalog.store(false, Ordering::Relaxed);
    app.update(cx, |app, _| {
        tick_until(app, 10_100, "the device is found", |app| {
            !monitor_label(app).not_connected
        });
        assert_eq!(monitor_label(app).text, "FOSTEX HP-A4");
    });
}

#[gpui::test]
fn adr0254_catalog_is_asked_again_when_the_master_output_fails_and_recovers(
    cx: &mut TestAppContext,
) {
    let cfg = config_with_monitor("dac");
    let dir = TempDir::new(&cfg);
    let daemon = FakeDaemon::start(&dir.0, cfg);
    let both = vec![("spk", "Speakers"), ("dac", "FOSTEX HP-A4")];
    daemon.shared.outputs.lock().unwrap().clone_from(&both);
    let (app, cx) = open_app(cx, &dir);
    // The first frame may ask because the window is active.
    app.update(cx, |app, _| settle_at(app, 10_000));

    app.update(cx, |app, _| {
        *daemon.shared.outputs.lock().unwrap() = vec![("spk", "Speakers")];
        daemon.shared.master_fault.store(true, Ordering::Relaxed);
        tick_until(app, 20_000, "the fault is noticed", |app| {
            monitor_label(app).not_connected
        });
        settle_at(app, 20_000);

        daemon.take_received();
        settle_at(app, 30_000);
        assert_eq!(daemon.received("catalog"), 0, "the fault did not change");

        *daemon.shared.outputs.lock().unwrap() = both;
        daemon.shared.master_fault.store(false, Ordering::Relaxed);
        tick_until(app, 40_000, "the recovery is noticed", |app| {
            !monitor_label(app).not_connected
        });
    });
}

#[gpui::test]
fn adr0254_catalog_is_not_asked_again_without_a_monitor_uid(cx: &mut TestAppContext) {
    let cfg = config_with_monitor("System Default");
    let dir = TempDir::new(&cfg);
    let daemon = FakeDaemon::start(&dir.0, cfg);
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| settle_at(app, 10_000));

    daemon.take_received();
    refocus(cx);
    daemon.shared.master_fault.store(true, Ordering::Relaxed);
    app.update(cx, |app, _| {
        settle_at(app, 20_000);
        settle_at(app, 30_000);
    });
    assert!(daemon.received("io") > 0);
    assert_eq!(daemon.received("catalog"), 0);
}

/// A window reports its bounds whenever it moves or becomes active, also before the silence of the
/// daemon counts as not responding.
#[gpui::test]
fn adr0243_window_bounds_do_not_wait_for_a_silent_daemon(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_at(app, 10_000);
        daemon.set_silent(true);
        let started = Instant::now();
        assert!(
            app.dispatch_effect(BridgeEffect::SetWindowBounds(WindowBoundsConfig {
                x: 12.0,
                y: 8.0,
                width: 1280.0,
                height: 760.0,
                display_uuid: None,
            }))
        );
        app.sync_desired_from_bridge();
        assert!(
            started.elapsed() <= Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(app.last_error, None);
        assert_eq!(app.audio_status_state_label(), "ACTIVE");
        daemon.set_silent(false);
    });
}

/// The visible window shows the state that the periodic question brings, without an operation.
/// The answer to an operation counts as the last known state.
#[gpui::test]
fn adr0243_shown_state_follows_the_last_answer(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        settle_at(app, 10_000);
        assert!(!app.state.audio_status.howling_tripped);
        daemon.shared.tripped.store(true, Ordering::Relaxed);
        tick_until(app, 11_000, "the tripped guard", |app| {
            app.state.audio_status.howling_tripped
        });

        daemon.shared.recording_ms.store(4_000, Ordering::Relaxed);
        app.bridge_mut_for_test()
            .unwrap()
            .start_recording()
            .unwrap();
        app.sync_desired_from_bridge();
        assert!(app.state.audio_status.recording_active);
    });
}

/// The recording ended with the daemon, so nothing is left to stop before the quit.
#[gpui::test]
fn adr0243_quit_works_after_the_recording_daemon_has_ended(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        daemon.shared.recording_ms.store(4_000, Ordering::Relaxed);
        tick_until(app, 10_000, "recording", |app| {
            app.state.audio_status.recording_active
        });
        assert_eq!(
            app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
        );
        drop(daemon);
        tick_until(app, 11_000, "the end of the daemon", |app| {
            app.audio_status_state_label() == "STOPPED"
        });
        let _ = app.resolve_quit_confirmation(QuitConfirmationChoice::StopActiveAndQuit);
        // Many operations show the state of the bridge again when they end.
        app.sync_desired_from_bridge();
        assert!(!app.state.audio_status.recording_active);
        assert_eq!(app.audio_status_state_label(), "STOPPED");
        assert_eq!(
            app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::ProceedQuit(QuitTargetMode::StopEngine)
        );
    });
}
