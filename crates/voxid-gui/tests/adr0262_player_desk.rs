//! root ADR 0262: the GUI sends changes of the audio files and playback to the player without
//! blocking the UI thread, and undoes exactly what a refusal or `Cmd+Z` takes back.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::TestAppContext;
use voxid::config::{AudioTrackConfig, FoleyPlaybackMode, VoxidConfig};
use voxid::edit::TrackDeck;
use voxid::engine::FaultedSourceKind;
use voxid_gui::app::VoxidApp;

use fake_daemon::*;

const STILL_LOADING: &str = "still loading";

fn press_every_stop(app: &mut VoxidApp) {
    app.clear_se_queue("queue");
    app.toggle_foley_loop("1");
    app.bgm_stop();
    app.toggle_recording();
}

/// Commits what `change` makes of the screen, as one undo step.
fn change(driver: &mut Driver, change: impl FnOnce(&mut VoxidConfig)) {
    let before = driver.app.desired_config.clone();
    let mut next = before.clone();
    change(&mut next);
    let bridge = driver.app.bridge_mut_for_test().unwrap();
    bridge.commit(next).unwrap();
    driver.app.sync_desired_from_bridge();
    driver.app.undo_stack.push_back(before);
}

fn track(id: &str) -> AudioTrackConfig {
    AudioTrackConfig {
        id: id.to_string(),
        name: id.to_string(),
        path: new(id),
        playback_mode: FoleyPlaybackMode::default(),
    }
}

fn ids(cfg: &VoxidConfig, kind: FaultedSourceKind) -> Vec<String> {
    items(cfg, kind).into_iter().map(|(id, _)| id).collect()
}

/// `A1`: nothing waits for a player that takes 30 s to answer.
#[gpui::test]
fn adr0262_i2_a1_three_decks_stay_responsive(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.player.hold();
        let mut operations = Vec::new();
        let mut ticks = Vec::new();
        for kind in [BGM, FOLEY, SE] {
            operations.push(timed(|| driver.set_file(kind, "1", new("1"))));
            ticks.push(driver.tick());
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
            assert_ne!(card("2").friendly_explanation, "Loading...");
        }
        operations.push(timed(|| {
            change(driver, |cfg| {
                cfg.bgm_deck.tracks.push(track("3"));
                cfg.foley_loops.tracks.push(track("3"));
                let mut pad = cfg.se_buttons[0].clone();
                (pad.id, pad.asset_path) = ("3".to_string(), new("3"));
                cfg.se_buttons.push(pad);
            });
        }));
        operations.push(timed(|| press_every_stop(driver.app)));
        operations.push(timed(|| driver.set_gain(-6.0)));
        assert_responsive("the operations", operations);

        let since = driver.now_ms;
        while driver.now_ms < since + 30_000 {
            sleep(Duration::from_millis(7));
            ticks.push(driver.tick_at(driver.now_ms + 33));
        }
        assert_responsive("the ticks", ticks);
        let tracker = &driver.app.state.loading_tracker;
        let shown = tracker.visible_operations(driver.now_ms);
        assert!(shown.iter().any(|op| op.label == "Loading audio..."));
        // The daemon is not busy, so its part is done.
        assert!(!driver.app.state.audio_status.recording_active);
        assert_eq!(gain_db(&driver.daemon.shared.config()), -6.0);

        driver.player.release();
        let cfg = driver.save_and_settle(dir);
        for kind in [BGM, FOLEY, SE] {
            assert_eq!(paths(&cfg, kind), [new("1"), old("2"), new("3")]);
        }
        for stop in ["clear queue", "foley 1 false", "stop bgm"] {
            driver.player.wait_for(stop);
            let received = driver.player.shared.received();
            assert_eq!(received.iter().filter(|name| *name == stop).count(), 1);
        }
    });
}

#[gpui::test]
fn adr0262_i2_changes_during_the_wait_are_all_kept(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.player.hold();
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_change();
        driver.set_file(FOLEY, "2", new("2"));
        driver.set_file(SE, "2", new("2"));
        driver.set_file(FOLEY, "2", new("2-again"));
        for _ in 0..20 {
            driver.tick();
        }
        // Another client adds a track at the same time.
        driver
            .player
            .shared
            .change_by_another_client(|cfg| cfg.decks.bgm_deck.tracks.push(track("other")));
        driver.player.release();
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2"), new("other")]);
        assert_eq!(paths(&cfg, FOLEY), [old("1"), new("2-again")]);
        assert_eq!(paths(&cfg, SE), [old("1"), new("2")]);
        // A value that was replaced before it went out is not sent.
        assert_eq!(
            driver.player.shared.received(),
            ["update bgm 1", "update pad 2", "update foley 2"]
        );
        assert_eq!(driver.daemon.shared.commit_count(), 0);
    });
}

/// A change without an answer leaves the same items, whether the player has it or not.
#[gpui::test]
fn adr0262_i3_lost_answer_keeps_both_changes(cx: &mut TestAppContext) {
    for plan in [Commit::ApplyThenCut, Commit::CutWithoutApply] {
        for undoes_first in [false, true] {
            with_app(cx, |driver, dir| {
                driver.player.hold();
                driver.player.plan([plan]);
                driver.set_file(BGM, "1", new("1"));
                driver.wait_for_held_change();
                if undoes_first {
                    driver.undo();
                }
                driver.set_file(BGM, "2", new("2"));
                driver.set_file(FOLEY, "1", new("1"));
                driver.set_gain(-6.0);
                driver.player.release();
                let cfg = driver.save_and_settle(dir);
                let first = if undoes_first { old("1") } else { new("1") };
                assert_eq!(paths(&cfg, BGM), [first, new("2")], "{plan:?}");
                assert_eq!(paths(&cfg, FOLEY), [new("1"), old("2")]);
                assert_eq!(gain_db(&cfg), -6.0);
            });
        }
    }
}

#[gpui::test]
fn adr0262_refusal_undoes_only_what_was_sent(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.player.hold();
        driver.player.plan([Commit::Refuse]);
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_change();
        driver.set_file(BGM, "2", new("2"));
        driver.player.release();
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

/// The file of a profile is renamed first. The items follow with the next change when the player
/// refuses, however often.
#[gpui::test]
fn adr0262_refused_rename_of_a_profile_goes_on(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge
            .save_config_profile_as("live", "Live", None, false, false, false)
            .unwrap();
        driver.settle(dir);
        let decks = driver.player.shared.config().decks;
        driver.player.plan([Commit::Refuse, Commit::Refuse]);
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge.rename_config_profile("live", "show", None).unwrap();
        driver.settle(dir);
        let has = |driver: &Driver, id: &str| {
            let config = driver.player.shared.config();
            config.decks_of(Some(id)).cloned()
        };
        assert_eq!(has(driver, "live"), Some(decks.clone()));
        assert_eq!(has(driver, "show"), None);
        assert!(driver.app.last_error.is_some());
        for file in [new("1"), new("2")] {
            driver.set_file(BGM, "1", file);
            driver.settle(dir);
        }
        assert_eq!(has(driver, "show"), Some(decks));
        assert_eq!(has(driver, "live"), None);
        let cfg = driver.app.desired_config.clone();
        assert_eq!(paths(&cfg, BGM), [new("2"), old("2")]);
    });
}

/// The items of another configuration are neither shown nor changed.
#[gpui::test]
fn adr0262_player_of_another_configuration_gets_no_changes(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        let before = driver.player.shared.config();
        *driver.player.shared.config_path.lock().unwrap() = "/other/config.toml".to_string();
        driver.set_file(BGM, "1", new("1"));
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [old("1"), old("2")]);
        let error = driver.app.last_error.clone().unwrap_or_default();
        assert!(error.contains("/other/config.toml"), "{error}");
        assert_eq!(driver.player.shared.config(), before);
    });
}

/// A change that never gets an answer is given up, and the screen shows what the player has.
#[gpui::test]
fn adr0262_change_without_any_answer_is_given_up(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver
            .player
            .plan(std::iter::repeat_n(Commit::CutWithoutApply, 9));
        driver.set_file(BGM, "1", new("1"));
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [old("1"), old("2")]);
        assert!(driver.app.last_error.is_some());
    });
}

/// A drag restores the configuration of its start when it is undone, so nothing changes under it.
#[gpui::test]
fn adr0262_result_waits_for_the_end_of_a_drag(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.player.hold();
        driver.player.plan([Commit::Refuse]);
        driver.set_file(BGM, "1", new("1"));
        driver.wait_for_held_change();
        driver.app.bgm_stop();
        driver.app.drag_start_config_snapshot = Some(driver.app.desired_config.clone());
        driver.player.release();
        driver.player.wait_for("stop bgm");
        for _ in 0..10 {
            driver.tick();
        }
        assert_eq!(paths(&driver.app.desired_config, BGM), [new("1"), old("2")]);
        driver.app.drag_start_config_snapshot = None;
        assert_eq!(paths(&driver.settle(dir), BGM), [old("1"), old("2")]);
    });
}

#[gpui::test]
fn adr0262_a_file_that_is_loading_is_not_played(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        // First the player lacks the files, then it reads them.
        driver.player.hold();
        for kind in [BGM, FOLEY, SE] {
            driver.set_file(kind, "2", new("2"));
        }
        let assert_refused = |driver: &mut Driver| {
            driver.app.last_error = None;
            driver.app.bgm_switch_track("2");
            let error = driver.app.last_error.take().unwrap();
            assert!(error.contains(STILL_LOADING), "{error}");
            driver.app.toggle_foley_loop("2");
            let error = driver.app.last_error.take().unwrap();
            assert!(error.contains(STILL_LOADING), "{error}");
            assert!(!driver.app.trigger_se_button("2"));
            let error = driver.app.last_error.take().unwrap();
            assert!(error.contains(STILL_LOADING), "{error}");
        };
        assert_refused(driver);
        *driver.player.shared.loading.lock().unwrap() = vec![new("2")];
        driver.player.release();
        let player = driver.player;
        driver.tick_until("the changes arrive", |app, _| {
            paths(&app.desired_config, SE)
                == paths(
                    &voxid::player::diff::with_items(
                        &VoxidConfig::default(),
                        &player.shared.config(),
                    ),
                    SE,
                )
        });
        for _ in 0..30 {
            driver.tick();
            sleep(Duration::from_millis(10));
        }
        assert_refused(driver);
        driver.player.shared.loading.lock().unwrap().clear();
        driver.settle(dir);
        driver.app.bgm_switch_track("2");
        assert_eq!(driver.app.last_error, None);
        driver.player.wait_for("switch bgm 2");
    });
}

#[gpui::test]
fn adr0262_a_refused_playback_is_shown(cx: &mut TestAppContext) {
    with_app(cx, |driver, _| {
        *driver.player.shared.playback_error.lock().unwrap() = Some("no such stream".to_string());
        assert!(driver.app.trigger_se_button("1"));
        driver.tick_until("the reason is shown", |app, _| {
            app.last_error.as_deref() == Some("no such stream")
        });
    });
}

#[gpui::test]
fn adr0262_i11_undo_takes_back_the_last_operation_of_either_file(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.set_file(BGM, "1", new("1"));
        change(driver, |cfg| cfg.outputs[0].name = "Renamed".to_string());
        change(driver, |cfg| {
            cfg.foley_loops.tracks.push(track("3"));
            cfg.outputs[0].name = "Again".to_string();
        });
        driver.save_and_settle(dir);
        // Undoing must not touch what another client does meanwhile.
        driver
            .player
            .shared
            .change_by_another_client(|cfg| cfg.decks.foley_loops.tracks.push(track("other")));
        driver.tick_until("the other track is shown", |app, _| {
            ids(&app.desired_config, FOLEY).contains(&"other".to_string())
        });

        driver.undo();
        let cfg = driver.save_and_settle(dir);
        assert_eq!(ids(&cfg, FOLEY), ["1", "2", "other"]);
        assert_eq!(cfg.outputs[0].name, "Renamed");
        driver.undo();
        let cfg = driver.save_and_settle(dir);
        assert_eq!(cfg.outputs[0].name, "Main Out");
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
        driver.undo();
        let cfg = driver.save_and_settle(dir);
        assert_eq!(paths(&cfg, BGM), [old("1"), old("2")]);
        assert_eq!(ids(&cfg, FOLEY), ["1", "2", "other"]);

        for _ in 0..3 {
            assert!(driver.app.redo_config(), "{:?}", driver.app.last_error);
        }
        let cfg = driver.save_and_settle(dir);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
        assert_eq!(cfg.outputs[0].name, "Again");
        assert!(ids(&cfg, FOLEY).contains(&"3".to_string()));
        assert!(ids(&cfg, FOLEY).contains(&"other".to_string()));
    });
}

fn add_queue(driver: &mut Driver) -> String {
    let bridge = driver.app.bridge_mut_for_test().unwrap();
    let id = bridge.add_se_queue_input(None, Some("Second")).unwrap();
    driver.app.sync_desired_from_bridge();
    id
}

/// Takes out the queue `id` with its input and pads, as undoing its addition does.
fn remove_queue(driver: &mut Driver, id: &str) {
    change(driver, |cfg| {
        cfg.inputs.retain(|input| input.id != id);
        cfg.input_order.retain(|other| other != id);
        cfg.sends.retain(|send| send.input_id != id);
        cfg.se_queues.retain(|queue| queue.id != id);
        cfg.se_buttons.retain(|pad| pad.queue_id != id);
    });
}

fn has_input(cfg: &VoxidConfig, id: &str) -> bool {
    cfg.inputs.iter().any(|input| input.id == id)
}

fn has_queue(cfg: &VoxidConfig, id: &str) -> bool {
    cfg.se_queues.iter().any(|queue| queue.id == id)
}

/// The player has a new queue before the daemon has its input.
#[gpui::test]
fn adr0262_a_queue_comes_before_its_input_and_goes_after_it(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.player.hold();
        let id = add_queue(driver);
        driver.wait_for_held_change();
        for _ in 0..20 {
            driver.tick();
            sleep(Duration::from_millis(2));
        }
        assert_eq!(driver.daemon.shared.commit_count(), 0);
        driver.player.release();
        let cfg = driver.settle(dir);
        assert!(has_queue(&cfg, &id) && has_input(&cfg, &id));

        driver.daemon.hold();
        remove_queue(driver, &id);
        driver.wait_for_held_commit();
        for _ in 0..20 {
            driver.tick();
            sleep(Duration::from_millis(2));
        }
        let removal = format!("remove queue {id}");
        assert!(!driver.player.shared.received().contains(&removal));
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert!(!has_queue(&cfg, &id) && !has_input(&cfg, &id));
        assert!(driver.player.shared.received().contains(&removal));
    });
}

/// Neither a queue without its input nor an input without its queue is left.
#[gpui::test]
fn adr0262_a_refused_half_of_a_queue_takes_the_other_back(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.daemon.plan([Commit::Refuse]);
        let id = add_queue(driver);
        let cfg = driver.settle(dir);
        assert!(!has_queue(&cfg, &id) && !has_input(&cfg, &id));
        assert!(driver.app.last_error.is_some());

        driver.player.plan([Commit::Refuse]);
        let id = add_queue(driver);
        let cfg = driver.settle(dir);
        assert!(!has_queue(&cfg, &id) && !has_input(&cfg, &id));

        driver.daemon.hold();
        driver.daemon.plan([Commit::Refuse]);
        remove_queue(driver, "queue");
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert!(has_queue(&cfg, "queue") && has_input(&cfg, "queue"));
        assert_eq!(ids(&cfg, SE), ["1", "2"], "the pads are back too");
    });
}

/// Profiles change in `config-profiles/` and in `player.toml`.
#[gpui::test]
fn adr0262_profiles_change_in_both_files(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge
            .save_config_profile_as("live", "Live", None, false, true, false)
            .unwrap();
        bridge
            .duplicate_config_profile("live", "copy", None, false)
            .unwrap();
        bridge
            .rename_config_profile("copy", "renamed", None)
            .unwrap();
        driver.app.sync_desired_from_bridge();
        driver.set_file(BGM, "1", new("1"));
        // The daemon reads the new `config.toml` by itself, which the fake one does not.
        driver.tick_until("the wait ends", |app, _| !app.is_applying_changes());
        let player = driver.player.shared.config();
        let bgm = |id: Option<&str>| {
            player
                .decks_of(id)
                .map(|decks| decks.bgm_deck.tracks[0].path.clone())
        };
        assert_eq!(bgm(Some("live")), Some(new("1")));
        assert_eq!(bgm(Some("renamed")), Some(old("1")));
        assert_eq!(bgm(Some("copy")), None);
        assert_eq!(bgm(None), Some(old("1")));

        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge.delete_config_profile("live", true).unwrap();
        driver.app.sync_desired_from_bridge();
        assert_eq!(paths(&driver.app.desired_config, BGM), [new("1"), old("2")]);
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [new("1"), old("2")]);
        assert!(
            driver
                .player
                .shared
                .config()
                .decks_of(Some("live"))
                .is_none()
        );
    });
}

/// A player that ends is shown, and nothing blocks. The one that comes back is taken in.
#[gpui::test]
fn adr0262_an_ended_player_is_shown(cx: &mut TestAppContext) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start(&dir.0, config());
    let player = FakePlayer::start(&dir.0, player_config(&config()));
    let (app, cx) = open_app(cx, &dir);
    let mut now_ms = 10_000;
    app.update(cx, |app, _| {
        let mut driver = Driver {
            app,
            daemon: &daemon,
            player: &player,
            now_ms,
        };
        driver.tick_until("the GUI is attached", |app, _| {
            app.bgm_deck_status_label() == "PLAYING"
        });
        // The status of the player tells that it runs.
        driver.app.finish_loading_audio_for_test();
        now_ms = driver.now_ms;
    });
    drop(player);
    let mut tick_until = |app: &mut VoxidApp, label: &str| {
        let deadline = Instant::now() + PATIENCE;
        while app.bgm_deck_status_label() != label {
            assert!(
                Instant::now() < deadline,
                "{label} is never shown, but {}",
                app.bgm_deck_status_label()
            );
            now_ms += 50;
            app.set_now_ms_override_for_test(Some(now_ms));
            app.tick_ui_outcome();
            sleep(Duration::from_millis(10));
        }
    };
    app.update(cx, |app, _| {
        tick_until(app, "PLAYER STOPPED");
        assert!(app.can_start_player());
    });
    let player = FakePlayer::start(&dir.0, player_config(&config()));
    app.update(cx, |app, _| {
        tick_until(app, "PLAYING");
        assert!(!app.can_start_player());
        player.shared.silent.store(true, Ordering::Relaxed);
        tick_until(app, "NOT RESPONDING");
        player.shared.silent.store(false, Ordering::Relaxed);
        tick_until(app, "PLAYING");
        player.shared.is_refused.store(true, Ordering::Relaxed);
        tick_until(app, "DAEMON OUTDATED");
        player.shared.is_refused.store(false, Ordering::Relaxed);
        tick_until(app, "PLAYING");
    });
}

/// A track that moves to the other deck is never in none.
#[gpui::test]
fn adr0262_moving_a_track_to_the_other_deck_keeps_it(cx: &mut TestAppContext) {
    with_app(cx, |driver, dir| {
        driver.player.hold();
        assert!(driver.app.move_deck_track(TrackDeck::Bgm, "2"));
        driver.wait_for_held_change();
        driver.player.release();
        let cfg = driver.settle(dir);
        assert_eq!(paths(&cfg, BGM), [old("1")]);
        assert_eq!(cfg.foley_loops.tracks.len(), 3);
        let received = driver.player.shared.received();
        assert!(received[0].starts_with("add foley"), "{received:?}");
        assert_eq!(received.last().unwrap(), "remove bgm 2");
    });
}
