//! root ADR 0289: a recording that the loss of the audio has closed is told once, also when the audio
//! is back before the GUI asks.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui::TestAppContext;
use voxid::engine::IoState;
use voxid_gui::app::VoxidApp;

use fake_daemon::*;

const CLOSED: &str = "Recording stopped because audio stopped.";

fn has_error(app: &VoxidApp) -> bool {
    app.last_error.as_deref() == Some(CLOSED)
}

/// How often the diagnosis says it.
fn times_said(app: &VoxidApp) -> usize {
    let diagnosis = app.current_degraded_diagnosis();
    let reasons = diagnosis.reasons.iter();
    reasons
        .map(|reason| reason.explanation.matches(CLOSED).count())
        .sum()
}

/// Long enough to have asked for the diagnostics twice.
fn assert_stays_quiet(driver: &mut Driver<'_>) {
    let end = driver.now_ms + 3_000;
    while driver.now_ms < end {
        driver.tick();
        assert_eq!(driver.app.last_error, None);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn set_closed(driver: &Driver<'_>, closed: bool) {
    let shared = &driver.daemon.shared;
    shared.recording_closed.store(closed, Ordering::Relaxed);
}

#[gpui::test]
fn adr0289_i9_closed_recording_is_told_once(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        assert_stays_quiet(driver);
        // The first rebuild began at once and has succeeded.
        driver.daemon.set_io_state(IoState::Running);
        *driver.daemon.shared.recording.lock().unwrap() = None;
        set_closed(driver, true);
        driver.tick_until("the loss is told", |app, _| has_error(app));
        assert!(driver.app.state.audio_status.running);
        assert_eq!(times_said(driver.app), 1);

        driver.app.last_error = None;
        assert_stays_quiet(driver);
        assert_eq!(times_said(driver.app), 0);

        // The next recording is closed as well.
        set_closed(driver, false);
        assert_stays_quiet(driver);
        set_closed(driver, true);
        driver.tick_until("the next loss is told", |app, _| has_error(app));
    });
}

#[gpui::test]
fn adr0289_i9_closed_recording_is_told_to_a_gui_that_comes_later(cx: &mut TestAppContext) {
    let cfg = config();
    let dir = TempDir::new(&cfg);
    let daemon = FakeDaemon::start_with(&dir.0, cfg, |shared| {
        shared.recording_closed.store(true, Ordering::Relaxed);
    });
    let (app, cx) = open_app(cx, &dir);
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            now_ms: 10_000,
        };
        driver.tick_until("the loss is told", |app, _| has_error(app));
        driver.app.last_error = None;
        assert_stays_quiet(&mut driver);
    });
}
