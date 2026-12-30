//! root ADR 0263: audio files are chosen and sent to the daemon without blocking the UI thread.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::TestAppContext;
use voxid::engine::FaultedSourceKind;
use voxid_gui::app::quit_controller::finalize_app_exit;
use voxid_gui::app::{AudioFilePicker, DegradedRecoveryFeedback, VoxidApp};
use voxid_gui::bridge::{DaemonRestartController, DaemonRestartError};
use voxid_gui::degraded::DegradedAction;
use voxid_gui::quit_guard::{
    QuitConfirmationChoice, QuitRequestOutcome, QuitRequestSource, QuitTargetMode,
};

use fake_daemon::*;

/// Something the user does. Returns why it was refused.
type Operation = fn(&mut VoxidApp) -> Option<String>;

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

fn press_every_stop(app: &mut VoxidApp) {
    app.clear_se_queue("queue");
    app.toggle_foley_loop("1");
    app.bgm_stop();
    app.toggle_recording();
}

#[gpui::test]
fn adr0263_i1_a1_a2_three_decks_stay_responsive(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        let (answers, _) = install_picker(driver.app);
        driver.daemon.hold();
        let mut operations = Vec::new();
        let mut ticks = Vec::new();
        for kind in [BGM, FOLEY, SE] {
            operations.push(timed(|| {
                assert!(driver.app.trigger_degraded_action(choose(kind, "1")));
            }));
            answers.send(Some(new("1"))).unwrap();
            while driver.app.is_choosing_audio_file() {
                sleep(Duration::from_millis(1));
                ticks.push(driver.tick());
            }
            // The new file is shown at once, and its fault is not.
            assert_eq!(
                paths(&driver.app.desired_config, kind),
                [new("1"), old("2")]
            );
            let diagnosis = driver.app.current_degraded_diagnosis();
            let card = |id: &str| {
                let mut cards = diagnosis.device_cards.iter();
                cards
                    .find(|card| card.entry.source_kind == kind && card.entry.device_id == id)
                    .unwrap()
            };
            assert_eq!(card("1").friendly_explanation, "Loading...");
            assert!(card("1").actions.iter().any(|action| action.enabled));
            assert_ne!(card("2").friendly_explanation, "Loading...");
        }
        operations.push(timed(|| press_every_stop(driver.app)));
        operations.push(timed(|| driver.set_gain(-6.0)));
        assert_responsive("the operations", operations);

        // 30 s of the clock of the GUI, and longer than a question waits for its answer.
        let loading_since = driver.now_ms;
        let recorded_ms = driver.app.state.audio_status.recording_elapsed_ms;
        while driver.now_ms < loading_since + 30_000 {
            sleep(Duration::from_millis(7));
            ticks.push(driver.tick_at(driver.now_ms + 33));
            assert_eq!(driver.app.audio_status_state_label(), "DEGRADED");
        }
        assert_responsive("the ticks", ticks);
        let tracker = &driver.app.state.loading_tracker;
        let shown = tracker.visible_operations(driver.now_ms);
        assert!(shown.iter().any(|op| op.label == "Loading audio..."));
        // The recording goes on, and its time does too.
        let status = &driver.app.state.audio_status;
        assert!(status.recording_active);
        assert!(status.recording_elapsed_ms >= recorded_ms + 29_000);

        driver.daemon.release();
        let cfg = driver.settle(dir);
        for kind in [BGM, FOLEY, SE] {
            assert_eq!(paths(&cfg, kind), [new("1"), old("2")]);
        }
        assert_eq!(gain_db(&cfg), -6.0);
        assert!(!driver.app.state.audio_status.recording_active);
        let mut received = driver.daemon.shared.received().clone();
        assert_eq!(received[..2], ["commit", "stop recording"]);
        assert_eq!(received.pop().unwrap(), "commit");
        received.sort();
        assert_eq!(
            received,
            [
                "clear queue",
                "commit",
                "foley 1 false",
                "stop bgm",
                "stop recording"
            ]
        );
        assert!(
            matches!(
                driver.app.degraded_diagnosis_modal.feedback,
                Some(DegradedRecoveryFeedback::Failed { .. })
            ),
            "the second file of each deck is still missing"
        );
    });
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
        assert_eq!(gain_db(&driver.daemon.shared.config()), 0.0);
        assert_eq!(gain_db(&driver.app.desired_config), -3.0);
    });
}

/// Everything changed during the wait goes out in one second commit.
#[gpui::test]
fn adr0263_i2_i3_changes_during_the_wait_are_sent_together(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.set_file(FOLEY, "2", new("2"));
        driver.set_file(SE, "2", new("2"));
        driver.set_file(FOLEY, "2", new("2-again"));
        driver.set_gain(-6.0);
        for _ in 0..20 {
            driver.tick();
        }
        assert_eq!(driver.daemon.shared.commit_count(), 1);
        // Neither saved nor taken in before the daemon has it.
        assert_eq!(dir.saved(), config());

        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(driver.daemon.shared.commit_count(), 2);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
        assert_eq!(paths(&cfg, FOLEY), [old("1"), new("2-again")]);
        assert_eq!(paths(&cfg, SE), [old("1"), new("2")]);
        assert_eq!(gain_db(&cfg), -6.0);
    });
}

/// `config.toml` that another program changes during the wait is taken in after it.
#[gpui::test]
fn adr0263_i3_external_edit_during_the_wait_survives(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        let mut external = config();
        external.outputs[0].name = "Renamed".to_string();
        fs::write(
            dir.0.join("config.toml"),
            toml::to_string(&external).unwrap(),
        )
        .unwrap();
        for _ in 0..20 {
            driver.tick();
        }
        assert_eq!(driver.app.desired_config.outputs[0].name, "Main Out");
        driver.daemon.release();
        driver.tick_until("the external edit is shown", |app, _| {
            app.desired_config.outputs[0].name == "Renamed"
        });
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
        assert_eq!(cfg.outputs[0].name, "Renamed");
    });
}

/// A commit without a result leaves the same configuration, whether the daemon ran it or not.
#[gpui::test]
fn adr0263_i4_unknown_result_keeps_every_edit(cx: &mut TestAppContext) {
    for commit in [Commit::ApplyThenCut, Commit::CutWithoutApply] {
        for undoes_first in [false, true] {
            with_app(cx, |driver, dir| {
                driver.daemon.hold();
                driver.daemon.plan([commit]);
                driver.set_file(BGM, "1", new("1"));
                driver.wait_for_held_commit();
                if undoes_first {
                    driver.undo();
                }
                driver.set_file(BGM, "2", new("2"));
                driver.set_gain(-6.0);
                driver.daemon.release();
                let cfg = driver.settle(dir);
                let first = if undoes_first { old("1") } else { new("1") };
                assert_eq!(
                    paths(&cfg, BGM),
                    [first, new("2")],
                    "{commit:?}, undo {undoes_first}"
                );
                assert_eq!(gain_db(&cfg), -6.0);
                assert_eq!(driver.app.last_error, None);
            });
        }
    }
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
        driver.set_file(BGM, "1", new("1"));
        driver.set_file(BGM, "2", new("2"));
        let shown = driver.app.desired_config.clone();
        let mut times = Vec::new();
        let deadline = Instant::now() + PATIENCE;
        while driver.daemon.shared.late_configs.load(Ordering::Relaxed) > 0 {
            // It is asked for again only if the client gave up on the late answer.
            assert!(
                driver.app.is_loading_audio_files() && Instant::now() < deadline,
                "the wait ends with {} late answers left; loading {}, error {:?}, received {:?}",
                driver.daemon.shared.late_configs.load(Ordering::Relaxed),
                driver.app.is_loading_audio_files(),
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
        driver.set_file(BGM, "1", "/bad/crash.wav");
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
fn adr0263_i5_refusal_undoes_only_what_was_sent(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.daemon.plan([Commit::Refuse]);
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.set_file(BGM, "2", new("2"));
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [old("1"), new("2")]);
        assert_eq!(
            driver.app.last_error.as_deref(),
            Some("refused by the test")
        );
        // The history holds the refused file.
        assert!(!driver.app.undo_config());
        assert!(!driver.app.redo_config());
    });
}

/// A drag restores the configuration of its start when it is undone, so nothing changes under it.
#[gpui::test]
fn adr0263_i5_result_waits_for_the_end_of_a_drag(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.daemon.plan([Commit::Refuse]);
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.app.bgm_stop();
        driver.app.drag_start_config_snapshot = Some(driver.app.desired_config.clone());
        driver.daemon.release();
        // The held stop does not wait for the drag.
        driver.tick_until("the stop arrives", |_, daemon| {
            daemon.shared.received().contains(&"stop bgm".to_string())
        });
        for _ in 0..10 {
            driver.tick();
        }
        assert_eq!(paths(&driver.app.desired_config, BGM), [new("1"), old("2")]);
        driver.app.drag_start_config_snapshot = None;
        assert_eq!(paths(&driver.settle(dir), BGM), [old("1"), old("2")]);
    });
}

#[gpui::test]
fn adr0263_i6_other_requests_are_refused_during_the_wait(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        let operations: [(&str, Operation); 5] = [
            ("play BGM", |app| {
                app.bgm_play();
                app.last_error.take()
            }),
            ("play a loop", |app| {
                app.toggle_foley_loop("2");
                app.last_error.take()
            }),
            ("play an SE", |app| {
                app.trigger_se_button("1");
                app.last_error.take()
            }),
            ("record", |app| {
                let result = app.bridge_mut_for_test().unwrap().start_recording();
                result.err().map(|err| err.to_string())
            }),
            ("switch the profile", |app| {
                let bridge = app.bridge_mut_for_test().unwrap();
                let saved = bridge.save_config_profile_as("p", "P", None, false, true, false);
                saved.err().map(|err| err.to_string())
            }),
        ];
        for (name, operation) in operations {
            let before = driver.app.desired_config.clone();
            let mut reason = None;
            let took = timed(|| reason = operation(driver.app));
            assert!(took < DELAY_LIMIT, "{name} takes {took:?}");
            assert!(reason.unwrap().contains(LOADING), "{name}");
            assert_eq!(driver.app.bridge_for_test().unwrap().config(), &before);
        }
        driver.daemon.release();
        driver.settle(dir);
        for _ in 0..20 {
            driver.tick();
            sleep(Duration::from_millis(2));
        }
        assert_eq!(*driver.daemon.shared.received(), ["commit"]);
    });
}

#[gpui::test]
fn adr0263_i6_stops_arrive_once_and_before_the_next_commit(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        press_every_stop(driver.app);
        driver.set_file(SE, "1", new("1"));
        press_every_stop(driver.app);
        // Nothing has stopped yet.
        assert!(driver.app.deck_playback().is_bgm_playing());
        assert!(driver.app.deck_playback().is_foley_playing("1"));
        assert!(driver.app.state.audio_status.recording_active);
        assert_eq!(driver.app.last_error, None);
        driver.daemon.release();
        driver.settle(dir);
        assert_eq!(
            *driver.daemon.shared.received(),
            [
                "commit",
                "stop recording",
                "clear queue",
                "foley 1 false",
                "stop bgm",
                "commit"
            ]
        );
    });
}

#[gpui::test]
fn adr0263_i7_undo_during_the_wait_reverts_one_file(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        let (answers, _) = install_picker(driver.app);
        let undo_steps = driver.app.undo_stack.len();
        driver.daemon.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        assert!(driver.app.trigger_degraded_action(choose(FOLEY, "1")));
        answers.send(Some(new("1"))).unwrap();
        driver.tick_until("the file is taken", |app, _| !app.is_choosing_audio_file());
        assert_eq!(driver.app.undo_stack.len(), undo_steps + 2);
        driver.undo();
        assert_eq!(
            paths(&driver.app.desired_config, FOLEY),
            [old("1"), old("2")]
        );
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, FOLEY), [old("1"), old("2")]);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
    });
}

#[gpui::test]
fn adr0263_i8_silence_is_shown_after_sixty_seconds(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        let sent_at = driver.now_ms;
        driver.set_file(BGM, "1", new("1"));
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
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);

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
        driver.set_file(BGM, "1", new("1"));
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
        assert_eq!(paths(&dir.saved(), BGM), [new("1"), old("2")]);
    });
}

/// While the daemon does not respond, the user chooses to quit without stopping the recording.
#[gpui::test]
fn adr0263_i10_quit_without_stopping_is_offered_when_not_responding(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        let sent_at = driver.now_ms;
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        assert_eq!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::Ignored
        );
        driver.tick_at(sent_at + 60_000);
        driver.tick();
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
        assert_eq!(paths(&dir.saved(), BGM), [new("1"), old("2")]);
        driver.daemon.release();
    });
}

/// A daemon that ends has ended the recording too, so its stop is not sent to the next daemon.
#[gpui::test]
fn adr0263_i10_stop_is_dropped_when_the_daemon_ends(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir.0, config());
    *daemon.shared.recording.lock().unwrap() = Some(RECORDING.to_string());
    let (app, cx) = open_app(cx, &dir);
    let mut now_ms = 0;
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            now_ms: 10_000,
        };
        driver.tick_until("the GUI is attached", |app, _| {
            app.state.audio_status.recording_active
        });
        daemon.hold();
        daemon.plan([Commit::CutWithoutApply]);
        driver.set_file(BGM, "1", new("1"));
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
            now_ms,
        };
        let cfg = driver.settle(&dir);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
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
    let (app, cx) = open_app(cx, &dir);
    let release = Arc::new(AtomicBool::new(false));
    let mut now_ms = 0;
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            now_ms: 10_000,
        };
        driver.tick_until("the GUI is attached", |app, _| {
            app.audio_status_state_label() == "DEGRADED"
        });
        daemon.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.set_file(FOLEY, "1", new("1"));
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge.set_daemon_restart_controller_for_test(HeldRestart(Arc::clone(&release)));
        let took = timed(|| assert!(bridge.begin_daemon_restart().unwrap()));
        assert!(took < DELAY_LIMIT, "the restart takes {took:?}");
        assert!(!driver.app.is_loading_audio_files());
        now_ms = driver.now_ms;
    });
    drop(daemon);
    let daemon = FakeDaemon::start(&dir.0, dir.saved());
    release.store(true, Ordering::Relaxed);
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            now_ms,
        };
        driver.tick_until("the daemon is back", |app, _| {
            app.audio_status_state_label() == "DEGRADED"
        });
        let cfg = driver.settle(&dir);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
        assert_eq!(paths(&cfg, FOLEY), [new("1"), old("2")]);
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
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.set_file(FOLEY, "1", new("1"));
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
        assert!(driver.app.is_loading_audio_files());

        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
        assert_eq!(paths(&cfg, FOLEY), [new("1"), old("2")]);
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
        driver.set_file(BGM, "1", new("1"));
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
        assert_eq!(paths(&dir.saved(), BGM), [new("1"), old("2")]);
        unreachable.store(false, Ordering::Relaxed);
    });
}

/// macOS ends the GUI from the Dock and at a logout without asking it. The daemon gets the stop
/// before the GUI is gone, and carries it out after the files.
#[gpui::test]
fn adr0263_i10_exit_without_a_request_sends_the_held_stop(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        let took = timed(|| finalize_app_exit(driver.app));
        assert!(took < Duration::from_secs(4), "the exit takes {took:?}");
        assert_eq!(paths(&dir.saved(), BGM), [new("1"), old("2")]);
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
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_commit();
        driver.app.toggle_recording();
        driver.tick_at(sent_at + 60_000);
        driver.tick();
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
    driver.set_file(BGM, "1", new("1"));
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
        driver.set_file(BGM, "1", new("1"));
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
