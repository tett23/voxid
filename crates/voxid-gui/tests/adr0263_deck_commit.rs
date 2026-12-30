//! root ADR 0263: changes that take the daemon long are sent to it without blocking the UI thread.
//! `adr0262_player_desk.rs` has the changes of the audio files, which go to the player.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::TestAppContext;
use voxid::engine::FaultedSourceKind;
use voxid_gui::app::quit_controller::finalize_app_exit;
use voxid_gui::app::{AudioFilePicker, VoxidApp};
use voxid_gui::bridge::{DaemonRestartController, DaemonRestartError};
use voxid_gui::degraded::DegradedAction;
use voxid_gui::quit_guard::{
    QuitConfirmationChoice, QuitRequestOutcome, QuitRequestSource, QuitTargetMode,
};

use fake_daemon::*;

/// Dialog that closes when the test sends a path or `None`.
struct HeldPicker {
    answers: Mutex<Receiver<Option<String>>>,
    opened: Arc<AtomicUsize>,
}

impl AudioFilePicker for HeldPicker {
    fn is_supported(&self) -> bool {
        true
    }

    fn pick_audio_file(&self, _prompt: &str) -> Option<String> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        self.answers.lock().unwrap().recv().ok().flatten()
    }
}

fn install_picker(app: &mut VoxidApp) -> (Sender<Option<String>>, Arc<AtomicUsize>) {
    let (tx, rx) = channel();
    let opened = Arc::new(AtomicUsize::new(0));
    app.set_audio_file_picker_for_test(Box::new(HeldPicker {
        answers: Mutex::new(rx),
        opened: Arc::clone(&opened),
    }));
    (tx, opened)
}

fn choose(kind: FaultedSourceKind, id: &str) -> DegradedAction {
    DegradedAction::ChooseAudioFile {
        source_id: id.to_string(),
        source_kind: kind,
    }
}

#[gpui::test]
fn adr0263_i1_a3_open_file_dialog_does_not_block(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        let (_answers, opened) = install_picker(driver.app);
        let mut times = vec![timed(|| {
            assert!(driver.app.trigger_degraded_action(choose(BGM, "1")));
        })];
        for _ in 0..40 {
            sleep(Duration::from_millis(1));
            times.push(driver.tick());
        }
        assert_responsive("the open dialog", times);
        assert!(driver.app.is_choosing_audio_file());
        assert_eq!(opened.load(Ordering::Relaxed), 1);
        // Everything else goes on.
        driver.set_gain(-3.0);
        assert_eq!(gain_db(&driver.daemon.shared.config()), -3.0);
        assert_eq!(gain_db(&driver.app.desired_config), -3.0);
    });
}

/// The configuration stays as it is until that of the daemon can be read.
#[gpui::test]
fn adr0263_i1_i4_late_configuration_is_awaited_in_the_background(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver
            .daemon
            .shared
            .late_configs
            .store(2, Ordering::Relaxed);
        driver.daemon.plan([Commit::ApplyThenCut]);
        driver.add_output("added");
        driver.add_output("second");
        let shown = driver.app.desired_config.clone();
        let mut times = Vec::new();
        let deadline = Instant::now() + PATIENCE;
        while driver.daemon.shared.late_configs.load(Ordering::Relaxed) > 0 {
            // It is asked for again only if the client gave up on the late answer.
            assert!(
                driver.app.is_applying_changes() && Instant::now() < deadline,
                "the wait ends with {} late answers left; loading {}, error {:?}, received {:?}",
                driver.daemon.shared.late_configs.load(Ordering::Relaxed),
                driver.app.is_applying_changes(),
                driver.app.last_error,
                driver.daemon.shared.received()
            );
            sleep(Duration::from_millis(10));
            times.push(driver.tick_at(driver.now_ms + 1));
            assert_eq!(driver.app.desired_config, shown);
        }
        assert_responsive("the ticks", times);
        assert_eq!(driver.settle(dir), shown.normalized());
    });
}

#[gpui::test]
fn adr0263_i4_twice_unapplied_is_refused(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver
            .daemon
            .plan([Commit::CutWithoutApply, Commit::CutWithoutApply]);
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(driver.daemon.shared.commit_count(), 2);
        assert_eq!(cfg, config());
        let error = driver.app.last_error.clone().unwrap();
        assert!(error.contains("stopped twice"), "{error}");
        assert!(!driver.app.undo_config());
    });
}

#[gpui::test]
fn adr0263_i8_silence_is_shown_after_sixty_seconds(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        let sent_at = driver.now_ms;
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.tick_at(sent_at + 50_000);
        // Longer than a question waits, so that one of them runs out of time.
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(5_500) {
            driver.tick_at(sent_at + 59_999);
            assert_eq!(driver.app.audio_status_state_label(), "DEGRADED");
            sleep(Duration::from_millis(20));
        }
        driver.tick_at(sent_at + 60_000);
        assert_eq!(driver.app.audio_status_state_label(), "NOT RESPONDING");
        // A new operation is refused, and the change stays.
        driver.app.apply_channel_gain_db(MIC, -9.0);
        assert!(driver.app.last_error.is_some());
        driver.daemon.release();
        driver.tick_until("the daemon answers", |app, _| {
            app.audio_status_state_label() == "DEGRADED"
        });
        let cfg = driver.settle(dir);
        assert_eq!(outputs(&cfg), ["added", "out-1"]);

        // Without a wait, three seconds are enough again.
        driver.daemon.shared.silent.store(true, Ordering::Relaxed);
        let asked_at = driver.now_ms + 2_000;
        let deadline = Instant::now() + PATIENCE;
        // An answer from before the silence may still be on its way.
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(500)
            || !driver.app.is_waiting_for_daemon_for_test()
        {
            assert!(Instant::now() < deadline);
            driver.tick_at(asked_at);
            sleep(Duration::from_millis(10));
        }
        driver.tick_at(asked_at + 3_000);
        assert_eq!(driver.app.audio_status_state_label(), "NOT RESPONDING");
        driver.daemon.shared.silent.store(false, Ordering::Relaxed);
    });
}

#[gpui::test]
fn adr0263_i9_one_dialog_and_no_change_without_its_target(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        let (answers, opened) = install_picker(driver.app);
        assert!(driver.app.trigger_degraded_action(choose(BGM, "1")));
        assert!(!driver.app.trigger_degraded_action(choose(SE, "1")));
        driver.tick();
        // The track goes away while the dialog is open.
        let mut without = driver.app.desired_config.clone();
        without.bgm_deck.tracks.retain(|track| track.id != "1");
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge.commit(without).unwrap();
        driver.app.sync_desired_from_bridge();
        let shown = driver.settle(dir);
        assert!(driver.app.is_choosing_audio_file());
        assert_eq!(opened.load(Ordering::Relaxed), 1);

        answers.send(Some(new("1"))).unwrap();
        driver.tick_until("the dialog closes", |app, _| !app.is_choosing_audio_file());
        assert_eq!(
            driver.failure(),
            "The audio item is no longer there, so nothing was changed."
        );
        assert_eq!(driver.app.desired_config.normalized(), shown);

        // A canceled dialog changes nothing.
        driver.app.degraded_diagnosis_modal.feedback = None;
        assert!(driver.app.trigger_degraded_action(choose(BGM, "2")));
        answers.send(None).unwrap();
        driver.tick_until("the dialog closes", |app, _| !app.is_choosing_audio_file());
        assert_eq!(driver.app.degraded_diagnosis_modal.feedback, None);
        assert_eq!(driver.app.desired_config.normalized(), shown);
    });
}

/// The answer to the recording stop is lost, so the stop is sent again until the file is closed.
/// A quit waits for it.
#[gpui::test]
fn adr0263_i10_quit_waits_until_the_recording_has_stopped(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.daemon.shared.lost_stops.store(2, Ordering::Relaxed);
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        assert!(driver.app.state.audio_status.recording_active);
        assert_eq!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::Ignored
        );
        for _ in 0..10 {
            driver.tick();
            assert_eq!(driver.app.take_quit_outcome(), None);
        }
        assert!(!driver.app.is_quit_committed());
        driver.daemon.release();
        driver.tick_until("the GUI quits", |app, _| app.is_quit_committed());
        assert_eq!(*driver.daemon.shared.recording.lock().unwrap(), None);
        assert_eq!(
            driver.app.take_quit_outcome(),
            Some(QuitRequestOutcome::ProceedQuit(
                QuitTargetMode::DetachKeepDaemon
            ))
        );
        let received = driver.daemon.shared.received().clone();
        assert_eq!(
            received
                .iter()
                .filter(|name| *name == "stop recording")
                .count(),
            3,
            "{received:?}"
        );
        assert_eq!(outputs(&dir.saved()), ["added", "out-1"]);
    });
}

/// While the daemon does not respond, the user chooses to quit without stopping the recording.
#[gpui::test]
fn adr0263_i10_quit_without_stopping_is_offered_when_not_responding(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        let sent_at = driver.now_ms;
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        assert_eq!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::Ignored
        );
        driver.tick_at(sent_at + 60_000);
        // The question of that tick has no answer either.
        driver.tick_at(sent_at + 64_000);
        assert_eq!(driver.app.audio_status_state_label(), "NOT RESPONDING");
        assert!(matches!(
            driver.app.take_quit_outcome(),
            Some(QuitRequestOutcome::ShowConfirmation(_))
        ));
        // It cannot be stopped now, and the stop stays held.
        assert_eq!(
            driver
                .app
                .resolve_quit_confirmation(QuitConfirmationChoice::StopActiveAndQuit),
            QuitRequestOutcome::Ignored
        );
        assert!(!driver.app.is_quit_committed());
        assert!(matches!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::ShowConfirmation(_)
        ));
        let took = timed(|| {
            assert!(matches!(
                driver
                    .app
                    .resolve_quit_confirmation(QuitConfirmationChoice::QuitKeepDaemonRunning),
                QuitRequestOutcome::ProceedQuit(_)
            ));
        });
        assert!(took < Duration::from_secs(4), "the quit takes {took:?}");
        assert_eq!(outputs(&dir.saved()), ["added", "out-1"]);
        driver.daemon.release();
    });
}

/// A daemon that ends has ended the recording too, so its stop is not sent to the next daemon.
#[gpui::test]
fn adr0263_i10_stop_is_dropped_when_the_daemon_ends(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir.0, config());
    let player = FakePlayer::start(&dir.0, player_config(&config()));
    *daemon.shared.recording.lock().unwrap() = Some(RECORDING.to_string());
    let (app, cx) = open_app(cx, &dir);
    let mut now_ms = 0;
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            player: &player,
            now_ms: 10_000,
        };
        driver.tick_until("the GUI is attached", |app, _| {
            app.state.audio_status.recording_active
        });
        daemon.hold();
        daemon.plan([Commit::CutWithoutApply]);
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        now_ms = driver.now_ms;
    });
    drop(daemon);
    app.update(cx, |app, _| {
        let deadline = Instant::now() + PATIENCE;
        while app.bridge_for_test().unwrap().is_recording_stop_held() {
            assert!(Instant::now() < deadline, "the stop stays held");
            now_ms += 20;
            app.set_now_ms_override_for_test(Some(now_ms));
            let _ = app.tick_ui_outcome();
            sleep(Duration::from_millis(5));
        }
    });
    let daemon = FakeDaemon::start(&dir.0, dir.saved());
    *daemon.shared.recording.lock().unwrap() = Some("/rec/next.wav".to_string());
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            player: &player,
            now_ms,
        };
        let cfg = driver.settle(&dir);
        assert_eq!(outputs(&cfg), ["added", "out-1"]);
        let received = daemon.shared.received().clone();
        assert!(
            !received.contains(&"stop recording".to_string()),
            "{received:?}"
        );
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
        Ok(())
    }
}

/// A restart during the wait saves the screen without asking the daemon, which has the changes
/// from the file when it is back.
#[gpui::test]
fn adr0263_i2_restart_during_the_wait_keeps_the_changes(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir.0, config());
    let player = FakePlayer::start(&dir.0, player_config(&config()));
    let (app, cx) = open_app(cx, &dir);
    let release = Arc::new(AtomicBool::new(false));
    let mut now_ms = 0;
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            player: &player,
            now_ms: 10_000,
        };
        driver.tick_until("the GUI is attached", |app, _| {
            app.audio_status_state_label() == "DEGRADED"
        });
        daemon.hold();
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.add_output("second");
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge.set_daemon_restart_controller_for_test(HeldRestart(Arc::clone(&release)));
        let took = timed(|| assert!(bridge.begin_daemon_restart().unwrap()));
        assert!(took < DELAY_LIMIT, "the restart takes {took:?}");
        assert!(!driver.app.is_applying_changes());
        now_ms = driver.now_ms;
    });
    drop(daemon);
    let daemon = FakeDaemon::start(&dir.0, dir.saved());
    release.store(true, Ordering::Relaxed);
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            player: &player,
            now_ms,
        };
        driver.tick_until("the daemon is back", |app, _| {
            app.audio_status_state_label() == "DEGRADED"
        });
        let cfg = driver.settle(&dir);
        assert_eq!(outputs(&cfg), ["added", "out-1", "second"]);
        assert_eq!(daemon.shared.commit_count(), 0);
    });
}

struct FailedRestart;

impl DaemonRestartController for FailedRestart {
    fn restart_and_wait(
        &self,
        _: &Path,
        _: &Path,
        _: Option<voxid::daemon::ExpectedDaemon>,
    ) -> Result<(), DaemonRestartError> {
        Err("refused by the test".to_string().into())
    }
}

/// The daemon goes on after a restart that failed, so it still has to get the stop and the
/// changes.
#[gpui::test]
fn adr0263_i3_i10_failed_restart_keeps_the_stop_and_the_changes(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.add_output("second");
        driver.app.toggle_recording();
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge.set_daemon_restart_controller_for_test(FailedRestart);
        assert!(bridge.begin_daemon_restart().unwrap());
        let deadline = Instant::now() + PATIENCE;
        while !driver.app.poll_daemon_restart() {
            assert!(Instant::now() < deadline, "the restart never ends");
            sleep(Duration::from_millis(5));
        }
        assert_eq!(
            driver.app.last_error.as_deref(),
            Some("refused by the test")
        );
        assert!(
            driver
                .app
                .bridge_for_test()
                .unwrap()
                .is_recording_stop_held()
        );
        assert!(driver.app.is_applying_changes());

        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(outputs(&cfg), ["added", "out-1", "second"]);
        assert_eq!(*driver.daemon.shared.recording.lock().unwrap(), None);
        let received = driver.daemon.shared.received().clone();
        let stops = received.iter().filter(|name| *name == "stop recording");
        assert_eq!(stops.count(), 1, "{received:?}");
    });
}

/// A daemon that runs but cannot be reached does not hold the quit for ever.
#[gpui::test]
fn adr0263_i10_quit_without_stopping_is_offered_when_unreachable(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        assert_eq!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::Ignored
        );
        driver.daemon.plan([Commit::ApplyThenCut]);
        let unreachable = &driver.daemon.shared.unreachable;
        unreachable.store(true, Ordering::Relaxed);
        driver.daemon.release();
        driver.tick_until("the connection is lost", |app, _| {
            app.audio_status_state_label() == "STOPPED"
        });
        let lost_at = driver.now_ms;
        let outcome = loop {
            driver.tick();
            if let Some(outcome) = driver.app.take_quit_outcome() {
                break outcome;
            }
            assert!(driver.now_ms < lost_at + 10_000, "the quit waits for ever");
            sleep(Duration::from_millis(5));
        };
        assert!(driver.now_ms >= lost_at + 2_900, "too early");
        assert_eq!(
            outcome,
            QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon)
        );
        assert!(
            driver
                .app
                .bridge_for_test()
                .unwrap()
                .is_recording_stop_held()
        );
        assert_eq!(
            driver
                .app
                .resolve_quit_confirmation(QuitConfirmationChoice::QuitKeepDaemonRunning),
            QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
        );
        assert_eq!(outputs(&dir.saved()), ["added", "out-1"]);
        unreachable.store(false, Ordering::Relaxed);
    });
}

/// macOS ends the GUI from the Dock and at a logout without asking it. The daemon gets the stop
/// before the GUI is gone, and carries it out after the files.
#[gpui::test]
fn adr0263_i10_exit_without_a_request_sends_the_held_stop(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        let took = timed(|| finalize_app_exit(driver.app));
        assert!(took < Duration::from_secs(4), "the exit takes {took:?}");
        assert_eq!(outputs(&dir.saved()), ["added", "out-1"]);
        driver.daemon.release();
        let deadline = Instant::now() + Duration::from_secs(10);
        while driver.daemon.shared.recording.lock().unwrap().is_some() {
            assert!(Instant::now() < deadline, "the recording never stops");
            sleep(Duration::from_millis(5));
        }
    });
}

/// The user has chosen to keep the recording, so nothing stops it at the exit.
#[gpui::test]
fn adr0263_i10_quit_that_keeps_the_recording_sends_no_stop(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        driver.daemon.hold();
        let sent_at = driver.now_ms;
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        driver.tick_at(sent_at + 60_000);
        // The question of that tick has no answer either.
        driver.tick_at(sent_at + 64_000);
        assert!(matches!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::ShowConfirmation(_)
        ));
        let _ = driver
            .app
            .resolve_quit_confirmation(QuitConfirmationChoice::QuitKeepDaemonRunning);
        finalize_app_exit(driver.app);
        driver.daemon.release();
        sleep(Duration::from_millis(500));
        assert!(driver.daemon.shared.recording.lock().unwrap().is_some());
    });
}

/// Fails once it is released.
struct HeldFailure(Arc<AtomicBool>);

impl DaemonRestartController for HeldFailure {
    fn restart_and_wait(
        &self,
        config_path: &Path,
        runtime_dir: &Path,
        force: Option<voxid::daemon::ExpectedDaemon>,
    ) -> Result<(), DaemonRestartError> {
        HeldRestart(Arc::clone(&self.0)).restart_and_wait(config_path, runtime_dir, force)?;
        Err("refused by the test".to_string().into())
    }
}

/// Holds the stop of the recording, and begins a restart that fails when the result is set.
fn restart_with_held_stop(driver: &mut Driver) -> Arc<AtomicBool> {
    driver.daemon.hold();
    driver.add_output("added");
    driver.wait_for_held_commit();
    driver.app.toggle_recording();
    let release = Arc::new(AtomicBool::new(false));
    let bridge = driver.app.bridge_mut_for_test().unwrap();
    bridge.set_daemon_restart_controller_for_test(HeldFailure(Arc::clone(&release)));
    assert!(bridge.begin_daemon_restart().unwrap());
    release
}

/// The restart may fail and leave the recording daemon, so a quit waits for its result, but the
/// user can choose when it takes long.
#[gpui::test]
fn adr0263_i10_quit_during_a_long_restart_is_offered(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        let release = restart_with_held_stop(driver);
        driver.tick();
        let began_at = driver.now_ms;
        assert_eq!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::Ignored
        );
        driver.tick_at(began_at + 2_900);
        assert_eq!(driver.app.take_quit_outcome(), None);
        driver.tick_at(began_at + 3_100);
        assert_eq!(
            driver.app.take_quit_outcome(),
            Some(QuitRequestOutcome::ShowConfirmation(
                QuitTargetMode::DetachKeepDaemon
            ))
        );
        assert_eq!(
            driver
                .app
                .resolve_quit_confirmation(QuitConfirmationChoice::QuitKeepDaemonRunning),
            QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
        );
        release.store(true, Ordering::Relaxed);
        driver.daemon.release();
    });
}

/// The restart fails, and the daemon that goes on still gets the stop before the quit.
#[gpui::test]
fn adr0263_i10_quit_waits_for_the_stop_after_a_failed_restart(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        let release = restart_with_held_stop(driver);
        assert_eq!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::Ignored
        );
        driver.daemon.release();
        release.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + PATIENCE;
        let outcome = loop {
            // The clock of the GUI stands still, so nothing takes too long.
            driver.tick_at(driver.now_ms);
            let _ = driver.app.poll_daemon_restart();
            if let Some(outcome) = driver.app.take_quit_outcome() {
                break outcome;
            }
            assert!(Instant::now() < deadline, "the quit never ends");
            sleep(Duration::from_millis(5));
        };
        assert_eq!(
            outcome,
            QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
        );
        assert_eq!(*driver.daemon.shared.recording.lock().unwrap(), None);
    });
}

#[gpui::test]
fn adr0263_i10_exit_during_a_restart_sends_the_held_stop(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        let release = restart_with_held_stop(driver);
        let took = timed(|| finalize_app_exit(driver.app));
        assert!(took < Duration::from_secs(4), "the exit takes {took:?}");
        driver.daemon.release();
        let deadline = Instant::now() + Duration::from_secs(10);
        while driver.daemon.shared.recording.lock().unwrap().is_some() {
            assert!(Instant::now() < deadline, "the recording never stops");
            sleep(Duration::from_millis(5));
        }
        release.store(true, Ordering::Relaxed);
    });
}

#[gpui::test]
fn root_adr0270_i4_unconfirmed_stop_is_resent_after_rollover(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        driver.daemon.hold();
        driver.daemon.shared.lost_stops.store(1, Ordering::Relaxed);
        driver.add_output("added");
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        assert!(
            driver
                .app
                .bridge_for_test()
                .unwrap()
                .is_recording_stop_held()
        );

        *driver.daemon.shared.recording_start_path.lock().unwrap() = Some(RECORDING.to_string());
        *driver.daemon.shared.recording.lock().unwrap() =
            Some("/rec/take-part-0002.wav".to_string());

        driver.daemon.release();
        driver.tick_until("the rolled-over recording stops", |_, daemon| {
            daemon.shared.recording.lock().unwrap().is_none()
        });
        assert_eq!(
            driver
                .daemon
                .shared
                .received()
                .iter()
                .filter(|name| *name == "stop recording")
                .count(),
            2,
        );
    });
}
