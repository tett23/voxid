//! root ADR 0242 I5: `Stop Engine & Quit` stops the OS service of the daemon it is attached to,
//! and nothing else does.

#![cfg(not(target_family = "wasm"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{AppContext, Entity, TestAppContext};
use voxid::config::VoxidConfig;
use voxid::engine::is_runtime_lock_held;
use voxid_gui::app::{QuitRequestSource, VoxidApp};
use voxid_gui::bridge::ServiceStopper;
use voxid_gui::tray::{TrayAction, TrayDispatchOutcome};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx242-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

type Calls = Arc<Mutex<Vec<(PathBuf, PathBuf)>>>;

/// Records the calls instead of running `voxid daemon stop`.
struct RecordingStopper {
    owns: bool,
    result: Result<(), String>,
    calls: Calls,
}

impl ServiceStopper for RecordingStopper {
    fn owns(&self, _runtime_dir: &Path) -> bool {
        self.owns
    }

    fn stop(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push((config_path.to_path_buf(), runtime_dir.to_path_buf()));
        self.result.clone()
    }
}

/// An app attached to an in-process daemon, with a recording stopper.
fn new_app(
    cx: &mut TestAppContext,
    dir: &Path,
    owns: bool,
    result: Result<(), String>,
) -> (Entity<VoxidApp>, Calls) {
    let config_path = dir.join("config.toml");
    voxid::fs::save_config(&config_path, &VoxidConfig::default()).unwrap();
    let calls = Calls::default();
    let stopper = RecordingStopper {
        owns,
        result,
        calls: Arc::clone(&calls),
    };
    let app = cx.new(|cx| {
        let mut app =
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, dir.join("rt"));
        assert!(app.bridge().is_some(), "attached: {:?}", app.last_error);
        app.bridge_link_mut_for_test()
            .set_service_stopper_for_test(Box::new(stopper));
        app
    });
    (app, calls)
}

#[test]
fn adr0242_i4_gui_autostart_does_not_wait_for_the_lock() {
    for config_exists in [true, false] {
        let args = voxid_gui::bridge::daemon_autostart_args(Path::new("c.toml"), config_exists);
        assert!(args.iter().all(|arg| arg != "--wait-for-lock"), "{args:?}");
    }
}

fn stop_engine_and_quit(app: &mut VoxidApp) {
    assert_eq!(
        app.dispatch_tray_action(TrayAction::StopEngineAndQuit),
        TrayDispatchOutcome::StopEngineAndQuit
    );
    assert!(app.is_quit_committed());
}

#[gpui::test]
fn adr0242_i5_stop_engine_and_quit_stops_the_service(cx: &mut TestAppContext) {
    let dir = temp_dir("owned");
    let (app, calls) = new_app(cx, &dir, true, Ok(()));
    app.update(cx, |app, _| {
        stop_engine_and_quit(app);
        assert_eq!(
            *calls.lock().unwrap(),
            [(dir.join("config.toml"), dir.join("rt"))]
        );
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0242_i5_stop_engine_and_quit_stops_the_service_without_a_bridge(cx: &mut TestAppContext) {
    let dir = temp_dir("no-bridge");
    let (app, calls) = new_app(cx, &dir, true, Ok(()));
    app.update(cx, |app, _| {
        app.detach_bridge_for_test();
        stop_engine_and_quit(app);
        assert_eq!(calls.lock().unwrap().len(), 1);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0242_i5_other_runtime_dirs_only_shut_their_daemon_down(cx: &mut TestAppContext) {
    let dir = temp_dir("foreign");
    let (app, calls) = new_app(cx, &dir, false, Ok(()));
    app.update(cx, |app, _| {
        stop_engine_and_quit(app);
        assert!(calls.lock().unwrap().is_empty());
        assert!(!is_runtime_lock_held(&dir.join("rt")));
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0242_i5_quitting_without_a_connected_daemon_keeps_the_service(cx: &mut TestAppContext) {
    let dir = temp_dir("cmd-q");
    let (app, calls) = new_app(cx, &dir, true, Ok(()));
    app.update(cx, |app, _| {
        app.detach_bridge_for_test();
        let _ = app.request_quit(QuitRequestSource::CmdQ);
        assert!(app.is_quit_committed());
        assert!(calls.lock().unwrap().is_empty());
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}
