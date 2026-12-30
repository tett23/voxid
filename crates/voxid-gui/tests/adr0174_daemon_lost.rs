//! ADR 0174 section 1: the lifecycle state follows what the IPC requests of the GUI find, also
//! when the attached daemon stops or comes back without the GUI asking for it.

#![cfg(all(unix, not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext};
use voxid::config::{InputDevice, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    engine_endpoint, negotiate_hello_response,
};
use voxid::ui_state::ChannelId;
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{DaemonRestartController, DaemonRestartError, TestDaemon};
use voxid_gui::degraded::DegradedReason;
use voxid_gui::tray::{DaemonLifecycleState, TrayBackend, TrayMenuSnapshot};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short path under `/tmp` so that the socket path fits `sockaddr_un`.
struct TempDir(PathBuf);

impl TempDir {
    fn new(cfg: &VoxidConfig) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("vxlost-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), toml::to_string(cfg).unwrap()).unwrap();
        Self(dir)
    }

    fn config_path(&self) -> PathBuf {
        self.0.join("config.toml")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(gain_db: f32) -> VoxidConfig {
    VoxidConfig {
        inputs: vec![InputDevice {
            gain_db,
            ..InputDevice::new("mic", "Mic")
        }],
        ..VoxidConfig::default()
    }
    .normalized()
}

/// Daemon that reports a running engine and accepts every request.
struct FakeDaemon {
    stop: Arc<AtomicBool>,
    silent: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeDaemon {
    fn start(dir: &Path, cfg: VoxidConfig) -> Self {
        Self::start_with_latency(dir, cfg, None)
    }

    fn start_with_latency(
        dir: &Path,
        cfg: VoxidConfig,
        latency: Option<voxid::ui_state::DeviceLatencyMetrics>,
    ) -> Self {
        let lock = RuntimeLock::acquire(dir).unwrap();
        let server = IpcServer::bind(engine_endpoint(dir)).unwrap();
        let mut status =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
                .unwrap()
                .status();
        status.running = true;
        if let Some(metrics) = latency {
            status.sample_rate_hz = 48_000;
            status.block_size_frames = metrics.actual_buffer_frames;
            status.estimated_latency_ms = metrics.total_latency_ms(status.sample_rate_hz);
            status.latency_metrics = metrics;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let silent = Arc::new(AtomicBool::new(false));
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
                            IpcRequest::GetConfig => IpcResponse::Config(cfg.clone()),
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

    /// Keeps the socket open without answering, like a daemon that is busy.
    fn set_silent(&self, silent: bool) {
        self.silent.store(silent, Ordering::Relaxed);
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
    let (config_path, runtime_dir) = (dir.config_path(), dir.0.clone());
    cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, runtime_dir)
    })
}

/// Runs UI ticks until `done`, and returns whether any of them asked for a redraw.
fn tick_until(
    app: &Entity<VoxidApp>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&VoxidApp) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut dirty = false;
    loop {
        let finished = app.update(cx, |app, _| {
            dirty |= app.tick_ui_outcome().app_dirty;
            done(app)
        });
        if finished {
            return dirty;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        sleep(Duration::from_millis(20));
    }
}

fn lifecycle(app: &VoxidApp) -> DaemonLifecycleState {
    app.bridge_for_test()
        .unwrap()
        .daemon_lifecycle_state()
        .clone()
}

#[gpui::test]
fn adr0275_shared_latency_follows_daemon_disconnect_and_reconnect(cx: &mut TestAppContext) {
    use voxid::ui_state::DeviceLatencyMetrics;
    use voxid_gui::cpu_usage::format_audio_status_details;

    let cfg = config(0.0);
    let dir = TempDir::new(&cfg);
    let metrics = DeviceLatencyMetrics {
        actual_buffer_frames: 512,
        device_latency_frames: 13,
        safety_offset_frames: 13,
        graph_latency_frames: 0,
        input_device_latency_frames: 68,
        asrc_buffer_frames: 512,
    };
    let daemon = FakeDaemon::start_with_latency(&dir.0, cfg.clone(), Some(metrics));
    let (app, cx) = open_app(cx, &dir);
    let shows_latency = |app: &VoxidApp, expected: &str| {
        app.compact_audio_status().label().contains(expected)
            && app.tray_menu_snapshot().header_label.contains(expected)
    };
    let expected = "Est. latency 23.3 ms";
    tick_until(&app, cx, expected, |app| shows_latency(app, expected));
    app.update(cx, |app, _| {
        let rows = app.tray_menu_snapshot().latency_details.unwrap();
        assert_eq!(
            rows.join("\n"),
            format_audio_status_details(&app.state.audio_status)
        );
        assert_eq!(
            rows[..6],
            [
                "Output buffer: 512 frames (10.7 ms)",
                "Output device: 13 frames (0.3 ms)",
                "Safety offset: 13 frames (0.3 ms)",
                "Graph: 0 frames (0.0 ms)",
                "Input device: 68 frames (1.4 ms)",
                "ASRC buffer target: 512 frames (10.7 ms)",
            ]
        );
    });

    drop(daemon);
    tick_until(&app, cx, "disconnected", is_shown_lost);
    app.update(cx, |app, _| {
        assert!(shows_latency(app, "Est. latency —"));
        assert!(app.tray_menu_snapshot().latency_details.is_none());
    });

    let metrics = DeviceLatencyMetrics {
        asrc_buffer_frames: 0,
        ..metrics
    };
    let _daemon = FakeDaemon::start_with_latency(&dir.0, cfg, Some(metrics));
    let expected = "Est. latency 12.6 ms";
    tick_until(&app, cx, expected, |app| shows_latency(app, expected));
    app.update(cx, |app, _| {
        let rows = app.tray_menu_snapshot().latency_details.unwrap();
        assert_eq!(rows[5], "ASRC buffer target: 0 frames (0.0 ms)");
    });
}

fn has_disconnected_reason(app: &VoxidApp) -> bool {
    app.current_degraded_diagnosis()
        .reasons
        .iter()
        .any(|entry| entry.reason == DegradedReason::DaemonDisconnected)
}

fn is_shown_lost(app: &VoxidApp) -> bool {
    lifecycle(app) == DaemonLifecycleState::Disconnected
        && app.audio_status_state_label() == "STOPPED"
        && has_disconnected_reason(app)
}

#[gpui::test]
fn adr0174_stopped_daemon_is_shown_without_an_operation(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    tick_until(&app, cx, "active", |app| {
        app.audio_status_state_label() == "ACTIVE"
    });

    drop(daemon);
    let redrawn = tick_until(&app, cx, "stopped daemon is shown", is_shown_lost);
    assert!(redrawn, "the change must redraw the top bar");
    app.update(cx, |app, _| {
        let tray = app.tray_menu_snapshot();
        assert!(tray.header_label.starts_with("DISCONNECTED"), "{tray:?}");
        assert_eq!(tray.daemon_status_label, "Daemon: Disconnected");
        assert!(tray.restart_daemon_enabled);
    });
}

#[gpui::test]
fn adr0174_returned_daemon_is_attached_again(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    drop(daemon);
    tick_until(&app, cx, "lost", is_shown_lost);

    // The new daemon starts from the same revision with other contents.
    let _daemon = FakeDaemon::start(&dir.0, config(-6.0));
    let redrawn = tick_until(&app, cx, "attached again", |app| {
        app.audio_status_state_label() == "ACTIVE"
    });
    assert!(redrawn);
    app.update(cx, |app, _| {
        assert_eq!(
            lifecycle(app),
            DaemonLifecycleState::Running {
                pid: Some(std::process::id())
            }
        );
        assert!(!has_disconnected_reason(app));
        assert_eq!(app.bridge_for_test().unwrap().config(), &config(-6.0));
        assert_eq!(app.state.channel(ChannelId(0)).unwrap().gain_db, -6.0);
    });
}

#[gpui::test]
fn adr0174_returned_daemon_feeds_the_waveforms(cx: &mut TestAppContext) {
    let dir = TempDir::new(&VoxidConfig::default());
    let daemon = TestDaemon::start(&dir.config_path(), &dir.0).unwrap();
    let (app, cx) = open_app(cx, &dir);
    let epoch = |app: &VoxidApp| app.bridge_for_test().unwrap().attached_telemetry_cursor().0;
    let before = app.update(cx, |app, _| epoch(app));
    drop(daemon);
    tick_until(&app, cx, "lost", |app| {
        lifecycle(app) == DaemonLifecycleState::Disconnected
    });
    let _daemon = TestDaemon::start(&dir.config_path(), &dir.0).unwrap();
    tick_until(&app, cx, "telemetry of the new daemon", |app| {
        app.bridge_for_test().unwrap().is_connected() && epoch(app) != before
    });
}

/// A service manager may start the next daemon before the GUI asks again.
#[gpui::test]
fn adr0174_daemon_replaced_between_two_polls_is_followed(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = TestDaemon::start(&dir.config_path(), &dir.0).unwrap();
    let (app, cx) = open_app(cx, &dir);
    // Lets the config watcher report the file written above, which would undo the edit below.
    let settled = Instant::now() + Duration::from_millis(1_000);
    tick_until(&app, cx, "settled", |_| Instant::now() >= settled);
    let epoch = |app: &VoxidApp| app.bridge_for_test().unwrap().attached_telemetry_cursor().0;
    let before = app.update(cx, |app, _| {
        app.apply_channel_gain_db(ChannelId(0), -3.0);
        // No question is on its way while the daemon is replaced.
        app.tick_ui_until_answered_for_test();
        epoch(app)
    });
    drop(daemon);
    let _daemon = TestDaemon::start(&dir.config_path(), &dir.0).unwrap();
    tick_until(&app, cx, "the new daemon", |app| {
        assert!(lifecycle(app).is_connected());
        // The edit was only in the daemon that is gone and in the GUI's debounced save.
        let engine = app.bridge_for_test().unwrap().runtime_config_for_test();
        epoch(app) != before && engine.is_some_and(|cfg| cfg.inputs[0].gain_db == -3.0)
    });
    app.update(cx, |app, _| {
        assert_eq!(app.state.channel(ChannelId(0)).unwrap().gain_db, -3.0);
    });
}

#[gpui::test]
fn adr0174_edits_around_a_lost_daemon_are_not_dropped_silently(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| app.apply_channel_gain_db(ChannelId(0), -3.0));
    drop(daemon);
    tick_until(&app, cx, "lost", is_shown_lost);

    // The accepted edit is on disk before a new daemon reads it, without the 5 s debounce.
    let saved: VoxidConfig =
        toml::from_str(&fs::read_to_string(dir.config_path()).unwrap()).unwrap();
    assert_eq!(saved.inputs[0].gain_db, -3.0);

    // An edit that no daemon took is reported and leaves the shown value unchanged.
    app.update(cx, |app, _| {
        app.apply_channel_gain_db(ChannelId(0), -9.0);
        assert!(app.last_error.is_some());
        assert_eq!(app.state.channel(ChannelId(0)).unwrap().gain_db, -3.0);
    });

    // Its message does not keep the recovered engine `DEGRADED`.
    let _daemon = FakeDaemon::start(&dir.0, saved);
    tick_until(&app, cx, "active again", |app| {
        app.audio_status_state_label() == "ACTIVE"
    });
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
        Err("held".to_string().into())
    }
}

#[gpui::test]
fn adr0174_requested_restart_is_not_a_lost_daemon(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    let release = Arc::new(AtomicBool::new(false));
    app.update(cx, |app, _| {
        let bridge = app.bridge_mut_for_test().unwrap();
        bridge.set_daemon_restart_controller_for_test(HeldRestart(Arc::clone(&release)));
        assert!(bridge.begin_daemon_restart().unwrap());
    });
    drop(daemon);
    let until = Instant::now() + Duration::from_millis(700);
    tick_until(&app, cx, "restarting", |app| {
        assert_eq!(lifecycle(app), DaemonLifecycleState::Restarting);
        assert!(!has_disconnected_reason(app));
        Instant::now() >= until
    });

    // A restart that failed leaves the engine stopped, not active.
    release.store(true, Ordering::Relaxed);
    tick_until(&app, cx, "failed restart is shown", |app| {
        app.audio_status_state_label() == "STOPPED"
    });
}

#[derive(Default)]
struct RecordingTray(Vec<TrayMenuSnapshot>);

impl TrayBackend for RecordingTray {
    fn apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot) {
        self.0.push(snapshot.clone());
    }

    fn try_recv_action(&mut self) -> Option<voxid_gui::tray::TrayAction> {
        None
    }
}

#[gpui::test]
fn adr0174_hidden_window_shows_and_recovers_the_lost_daemon(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    let mut tray = RecordingTray::default();
    let mut poll_at = |cx: &mut VisualTestContext, now_ms: u64| {
        app.update(cx, |app, _| {
            app.set_now_ms_override_for_test(Some(now_ms));
            app.poll_tray_backend(&mut tray);
            // The daemon answers a question on a later poll of the tray (root ADR 0243).
            while app.is_waiting_for_daemon_for_test() {
                sleep(Duration::from_millis(1));
                app.poll_tray_backend(&mut tray);
                // Takes the answers of the player also while the window is hidden.
                app.tick_ui_outcome();
            }
            (
                tray.0.last().unwrap().daemon_status_label.clone(),
                app.audio_status_state_label(),
            )
        })
    };
    app.update(cx, |app, _| {
        app.activate_tray();
        app.resident_mut_for_test().enter_tray_resident();
    });
    drop(daemon);
    assert_eq!(
        poll_at(cx, 10_000),
        ("Daemon: Disconnected".to_string(), "STOPPED")
    );
    let _daemon = FakeDaemon::start(&dir.0, config(-6.0));
    let (row, label) = poll_at(cx, 11_000);
    assert!(row.starts_with("Daemon: Running"), "{row}");
    assert_eq!(label, "ACTIVE");
    app.update(cx, |app, _| {
        assert_eq!(app.state.channel(ChannelId(0)).unwrap().gain_db, -6.0);
    });
}

/// Takes the IPC timeout (5 s) twice: for the request and for the connection made again.
#[gpui::test]
fn adr0174_busy_daemon_is_not_shown_as_lost(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config(0.0));
    let daemon = FakeDaemon::start(&dir.0, config(0.0));
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        app.set_now_ms_override_for_test(Some(10_000));
        app.tick_ui_until_answered_for_test();
        daemon.set_silent(true);
        app.set_now_ms_override_for_test(Some(20_000));
        app.tick_ui_outcome();
        app.set_now_ms_override_for_test(Some(23_000));
        // The first question fails after 10 s, and the daemon is still there (root ADR 0243).
        let failed = Instant::now() + Duration::from_secs(11);
        while Instant::now() < failed {
            app.tick_ui_outcome();
            sleep(Duration::from_millis(20));
        }
        assert!(app.bridge_for_test().unwrap().is_connected());
        assert_eq!(app.audio_status_state_label(), "NOT RESPONDING");
    });
    daemon.set_silent(false);
    tick_until(&app, cx, "answers again", |app| {
        app.audio_status_state_label() == "ACTIVE"
    });
}
