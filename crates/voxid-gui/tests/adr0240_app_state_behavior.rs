//! root ADR 0240: moving `VoxidApp` state into responsibility types keeps the tick outcome (I5)
//! and the exit order (I6).

#![cfg(not(target_family = "wasm"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{AppContext, Entity, TestAppContext};
use voxid::config::{InputDevice, VoxidConfig, WindowBoundsConfig};
use voxid::engine::is_runtime_lock_held;
use voxid::fs::save_config;
use voxid::io::OsOutputMuteBackend;
use voxid_gui::app::quit_controller::finalize_app_exit;
use voxid_gui::app::{QuitRequestSource, QuitTargetMode, UiTickOutcome, VoxidApp};
use voxid_gui::tray::TrayAction;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx240-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn new_app(cx: &mut TestAppContext, dir: &Path) -> Entity<VoxidApp> {
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    save_config(&cfg_path, &cfg).unwrap();
    let runtime_dir = dir.join("rt");
    cx.new(|cx| {
        let app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, runtime_dir);
        assert!(app.bridge().is_some(), "attached: {:?}", app.last_error);
        app
    })
}

/// State of the bridge at the moment the OS mute is restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RestoreEvent {
    daemon_running: bool,
    pending_config_saved: bool,
}

fn observe(dir: &Path) -> RestoreEvent {
    RestoreEvent {
        daemon_running: is_runtime_lock_held(&dir.join("rt")),
        pending_config_saved: fs::read_to_string(dir.join("config.toml"))
            .unwrap()
            .contains("window_bounds"),
    }
}

/// Mute backend that records the bridge state on every unmute.
struct RecordingMuteBackend {
    dir: PathBuf,
    muted: Arc<Mutex<bool>>,
    restores: Arc<Mutex<Vec<RestoreEvent>>>,
}

impl OsOutputMuteBackend for RecordingMuteBackend {
    fn default_output_uid(&self) -> Option<String> {
        Some("speaker".to_string())
    }

    fn is_mute_settable(&self, _uid: &str) -> bool {
        true
    }

    fn get_mute(&self, _uid: &str) -> Result<bool, String> {
        Ok(*self.muted.lock().unwrap())
    }

    fn set_mute(&self, _uid: &str, muted: bool) -> Result<(), String> {
        *self.muted.lock().unwrap() = muted;
        if !muted {
            self.restores.lock().unwrap().push(observe(&self.dir));
        }
        Ok(())
    }
}

/// Mutes the OS output through a recording backend and returns its restore log.
fn mute_with_recorder(app: &mut VoxidApp, dir: &Path) -> Arc<Mutex<Vec<RestoreEvent>>> {
    let restores = Arc::new(Mutex::new(Vec::new()));
    let muted = Arc::new(Mutex::new(false));
    app.set_os_output_mute_backend_for_test(Box::new(RecordingMuteBackend {
        dir: dir.to_path_buf(),
        muted: Arc::clone(&muted),
        restores: Arc::clone(&restores),
    }));
    app.toggle_os_output_mute();
    assert!(*muted.lock().unwrap(), "the OS output must be muted");
    restores
}

/// Leaves a save that only `bridge.shutdown()` writes to `config.toml`.
fn leave_pending_save(app: &mut VoxidApp) {
    app.bridge_mut_for_test()
        .unwrap()
        .set_window_bounds(WindowBoundsConfig {
            x: 10.0,
            y: 20.0,
            width: 1000.0,
            height: 700.0,
            display_uuid: None,
        })
        .unwrap();
}

const IDLE: UiTickOutcome = UiTickOutcome {
    app_dirty: false,
    waveform_dirty: false,
};

#[gpui::test]
fn adr0240_i5_idle_tick_is_not_dirty(cx: &mut TestAppContext) {
    let dir = temp_dir("idle");
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        app.detach_bridge_for_test();
        app.set_now_ms_override_for_test(Some(0));
        let _ = app.tick_ui_outcome();
        for _ in 0..3 {
            assert_eq!(app.tick_ui_outcome(), IDLE);
        }
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_i5_tick_outcome_follows_visibility(cx: &mut TestAppContext) {
    let dir = temp_dir("visibility");
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        app.detach_bridge_for_test();
        app.set_now_ms_override_for_test(Some(0));
        let _ = app.tick_ui_outcome();
        // A visible spinner redraws the root on every tick.
        let op_id = app.state.loading_tracker.start("Working", 0, false);
        app.set_now_ms_override_for_test(Some(10_000));
        let _ = app.tick_ui_outcome();
        let spinning = UiTickOutcome {
            app_dirty: true,
            waveform_dirty: false,
        };
        assert_eq!(app.tick_ui_outcome(), spinning);

        let _ = app.dispatch_tray_action(TrayAction::ToggleWindowVisibility);
        assert_eq!(app.tick_ui_outcome(), IDLE, "hidden window");
        let _ = app.dispatch_tray_action(TrayAction::ToggleWindowVisibility);
        assert_eq!(app.tick_ui_outcome(), spinning, "shown again");

        app.state.loading_tracker.finish(op_id);
        assert_eq!(app.tick_ui_outcome(), IDLE);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_i6_exit_restores_mute_before_bridge_shutdown(cx: &mut TestAppContext) {
    let dir = temp_dir("finalize");
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let restores = mute_with_recorder(app, &dir);
        leave_pending_save(app);
        app.resident_mut_for_test().begin_exit(true);

        finalize_app_exit(app);

        assert_eq!(
            *restores.lock().unwrap(),
            [RestoreEvent {
                daemon_running: true,
                pending_config_saved: false,
            }],
            "the mute is restored once, before bridge.shutdown()"
        );
        assert_eq!(
            observe(&dir),
            RestoreEvent {
                daemon_running: false,
                pending_config_saved: true,
            },
            "bridge.shutdown() has run"
        );
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_i6_stop_engine_restores_mute_before_daemon_stops(cx: &mut TestAppContext) {
    let dir = temp_dir("stop");
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let restores = mute_with_recorder(app, &dir);

        app.execute_quit(
            QuitRequestSource::TrayStopEngineAndQuit,
            QuitTargetMode::StopEngine,
            false,
        )
        .unwrap();
        finalize_app_exit(app);

        let restores = restores.lock().unwrap();
        assert_eq!(restores.len(), 1, "the mute is restored once");
        assert!(restores[0].daemon_running, "before the daemon stops");
        assert!(!observe(&dir).daemon_running, "the daemon has stopped");
        assert!(app.is_quit_committed());
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_i6_exit_without_bridge_only_restores_mute(cx: &mut TestAppContext) {
    let dir = temp_dir("no-bridge");
    let app = new_app(cx, &dir);
    app.update(cx, |app, _| {
        let restores = mute_with_recorder(app, &dir);
        app.detach_bridge_for_test();
        app.resident_mut_for_test().begin_exit(true);

        finalize_app_exit(app);

        assert_eq!(restores.lock().unwrap().len(), 1);
        assert_eq!(app.last_error, None);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}
