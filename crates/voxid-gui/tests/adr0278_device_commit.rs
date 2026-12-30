//! root ADR 0278: devices are added, removed, turned on and off without blocking the UI thread.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::TestAppContext;
use voxid::config::{
    AudioGraphConfig, CaptureBlockPolicy, GraphNodeConfig, GraphNodeKind, InputDevice,
    InputSourceKind, NodePosition, VoxidConfig,
};
use voxid::engine::FaultedDeviceDirection;
use voxid::ui_state::IoDirection;
use voxid_gui::app::quit_controller::finalize_app_exit;
use voxid_gui::app::{DegradedRecoveryFeedback, PickerKind, VoxidApp};
use voxid_gui::bridge::{DaemonRestartController, DaemonRestartError};
use voxid_gui::degraded::DegradedAction;
use voxid_gui::quit_guard::{
    QuitConfirmationChoice, QuitRequestOutcome, QuitRequestSource, QuitTargetMode,
};
use voxid_gui::state_actions::StateAction;

use fake_daemon::*;

/// Microphones in addition to those of [`config`], each with a node in the graph.
const MICS: [&str; 3] = ["mic-a", "mic-b", "mic-c"];

fn device_config() -> VoxidConfig {
    let mut cfg = config();
    let node = |id: &str| GraphNodeConfig {
        id: format!("n-{id}"),
        kind: GraphNodeKind::Input,
        label: None,
        device_id: Some(id.to_string()),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: BTreeMap::new(),
    };
    for id in MICS {
        cfg.inputs.push(InputDevice::new(id, id));
    }
    cfg.graph = Some(AudioGraphConfig {
        nodes: MICS.map(node).into(),
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn channel(app: &VoxidApp, id: &str) -> voxid::ui_state::ChannelId {
    let at = app.desired_config.inputs.iter().position(|i| i.id == id);
    voxid::ui_state::ChannelId(u32::try_from(at.unwrap()).unwrap())
}

fn turn(app: &mut VoxidApp, id: &str, enabled: bool) {
    let cid = channel(app, id);
    app.apply_channel_enabled(cid, enabled);
    assert_eq!(app.last_error, None);
}

fn mute(app: &mut VoxidApp, id: &str) {
    assert!(app.dispatch_with_undo(StateAction::SetInputMute {
        id: id.to_string(),
        muted: true,
    }));
}

fn add(app: &mut VoxidApp, uid: &str) {
    let uid = Some(uid.to_string());
    app.add_picked_input("Added", InputSourceKind::PhysicalDevice, uid, None);
    assert_eq!(app.last_error, None);
}

fn remove(app: &mut VoxidApp, id: &str) {
    let bridge = app.bridge_mut_for_test().unwrap();
    bridge.remove_device(id).unwrap();
    app.sync_desired_from_bridge();
}

fn input<'a>(cfg: &'a VoxidConfig, id: &str) -> Option<&'a InputDevice> {
    cfg.inputs.iter().find(|input| input.id == id)
}

fn has_added(cfg: &VoxidConfig) -> bool {
    let mut devices = cfg
        .inputs
        .iter()
        .map(|input| input.driver_device.as_deref());
    devices.any(|uid| uid == Some("added-uid"))
}

/// What the screen shows for the three microphones.
fn labels(app: &VoxidApp) -> [Option<&'static str>; 3] {
    MICS.map(|id| {
        let change = app.pending_device_change(IoDirection::Input, id);
        change.map(|change| change.label())
    })
}

fn progress(driver: &Driver) -> Vec<String> {
    let tracker = &driver.app.state.loading_tracker;
    let shown = tracker.visible_operations(driver.now_ms);
    shown.iter().map(|op| op.label.clone()).collect()
}

fn count(driver: &Driver, request: &str) -> usize {
    let received = driver.daemon.shared.received();
    received.iter().filter(|name| *name == request).count()
}

/// Changes the configuration in a way that needs all of it, and returns when the daemon holds it.
fn hold_a_commit(driver: &mut Driver) {
    driver.daemon.hold();
    driver.app.apply_buffer_frames(1_024);
    driver.wait_for_held_commit();
}

/// [`device_config`] with the first microphone turned off.
fn config_with_one_off() -> VoxidConfig {
    let mut cfg = device_config();
    let mics = cfg.inputs.iter_mut().filter(|input| input.id == "mic-a");
    mics.for_each(|input| input.enabled = false);
    let nodes = &mut cfg.graph.as_mut().unwrap().nodes;
    let nodes = nodes.iter_mut().filter(|node| node.id == "n-mic-a");
    nodes.for_each(|node| node.enabled = false);
    cfg
}

type Operation = fn(&mut VoxidApp);

/// Every operation and tick returns while the daemon holds its first answer.
#[gpui::test]
fn root_adr0278_i1_a1_device_changes_return_before_the_answer(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        driver.daemon.hold();
        let operations: [(&str, Operation); 9] = [
            ("add", |app| add(app, "added-uid")),
            ("turn off in the mixer", |app| turn(app, "mic-a", false)),
            ("turn on in the mixer", |app| turn(app, "mic-a", true)),
            ("turn off in the graph", |app| {
                assert!(app.set_graph_node_enabled_with_undo("n-mic-b", false));
            }),
            ("remove", |app| remove(app, "mic-c")),
            ("add an input", |app| {
                app.open_picker(PickerKind::InputSource)
            }),
            ("add an output", |app| {
                app.open_picker(PickerKind::OutputTarget)
            }),
            ("choose the monitor", |app| {
                app.open_picker(PickerKind::MonitorDevice)
            }),
            ("buffer size", |app| app.apply_buffer_frames(1_024)),
        ];
        for (name, operation) in operations {
            let took = timed(|| operation(driver.app));
            assert!(took < DELAY_LIMIT, "{name} takes {took:?}");
            let took = driver.tick();
            assert!(took < DELAY_LIMIT, "a tick after {name} takes {took:?}");
            assert_eq!(driver.app.last_error, None, "{name}");
            assert!(driver.daemon.shared.applied.lock().unwrap().is_empty());
        }
        driver.wait_for_held_commit();
        assert_eq!(driver.daemon.shared.commit_count(), 1);
        driver.tick_at(driver.now_ms + 500);
        assert_eq!(
            progress(driver),
            [
                "Removing mic-c...",
                "Applying audio device changes... Other changes take effect after this."
            ]
        );

        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(cfg.audio.buffer_frames, 1_024);
        assert!(has_added(&cfg));
        assert!(input(&cfg, "mic-a").unwrap().enabled);
        assert!(!input(&cfg, "mic-b").unwrap().enabled);
        assert!(input(&cfg, "mic-c").is_none());
        assert_eq!(driver.app.last_error, None);
    });
}

#[gpui::test]
fn root_adr0278_i2_i5_only_the_last_value_is_sent(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        for (toggles, commits) in [(1, 1), (2, 0), (9, 1)] {
            driver.daemon.shared.received().clear();
            driver.daemon.hold();
            turn(driver.app, "mic-c", false);
            driver.wait_for_held_commit();
            for n in 0..toggles {
                turn(driver.app, "mic-a", n % 2 == 1);
                driver.tick();
            }
            assert_eq!(driver.daemon.shared.commit_count(), 1);
            driver.daemon.release();
            let cfg = driver.settle(dir);
            assert_eq!(input(&cfg, "mic-a").unwrap().enabled, toggles % 2 == 0);
            assert_eq!(
                driver.daemon.shared.commit_count(),
                1 + commits,
                "{toggles}"
            );
            turn(driver.app, "mic-a", true);
            turn(driver.app, "mic-c", true);
            driver.settle(dir);
        }
    });
}

#[gpui::test]
fn root_adr0278_i6_i9_a3_silences_go_first_and_labels_follow(cx: &mut TestAppContext) {
    const APPLYING: Option<&str> = Some("Applying...");
    const OFF: Option<&str> = Some("Turning off...");
    const MUTE: Option<&str> = Some("Mute pending");
    with_app_of(cx, &config_with_one_off(), |driver, dir| {
        let since = driver.now_ms;
        driver.daemon.hold();
        driver.app.apply_buffer_frames(1_024);
        driver.tick_at(since);
        turn(driver.app, "mic-a", true);
        turn(driver.app, "mic-b", false);
        mute(driver.app, "mic-c");
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        assert_eq!(
            bridge
                .delete_config_profile("other", false)
                .unwrap_err()
                .to_string(),
            "IPC error: Audio devices are still being changed. Try again in a moment."
        );
        driver.tick_at(since + 499);
        assert_eq!(labels(driver.app), [None; 3]);
        assert_eq!(progress(driver), [""; 0]);
        driver.tick_at(since + 500);
        assert_eq!(labels(driver.app), [APPLYING, OFF, MUTE]);

        driver.wait_for_held_commit();
        for expected in [
            [APPLYING, OFF, MUTE],
            [APPLYING, OFF, None],
            [APPLYING, None, None],
        ] {
            driver.daemon.answer_one();
            driver.wait_for_held_commit();
            assert_eq!(labels(driver.app), expected);
        }
        driver.daemon.release();
        driver.settle(dir);
        assert_eq!(labels(driver.app), [None; 3]);
        assert_eq!(progress(driver), [""; 0]);

        let states = driver.daemon.shared.applied.lock().unwrap().clone();
        let states = states.iter().map(|cfg| {
            let mic = |id| input(cfg, id).unwrap();
            (
                mic("mic-a").enabled,
                mic("mic-b").enabled,
                mic("mic-c").mute,
            )
        });
        assert_eq!(
            states.collect::<Vec<_>>(),
            [
                (false, true, false),
                (false, true, true),
                (false, false, true),
                (true, false, true)
            ]
        );
    });
}

#[gpui::test]
fn root_adr0278_i3_i4_i12_lost_answers_keep_the_mute(cx: &mut TestAppContext) {
    use Commit::{Apply, ApplyThenCut, CutWithoutApply};
    // The mute goes before the second attempt.
    for (plan, commits, is_added) in [
        (vec![ApplyThenCut], 2, true),
        (vec![CutWithoutApply], 3, true),
        (vec![CutWithoutApply, Apply, CutWithoutApply], 3, false),
    ] {
        with_app_of(cx, &device_config(), |driver, dir| {
            driver.daemon.hold();
            driver.daemon.plan(plan);
            add(driver.app, "added-uid");
            driver.wait_for_held_commit();
            mute(driver.app, "mic-a");
            driver.daemon.release();
            let cfg = driver.settle(dir);
            assert!(input(&cfg, "mic-a").unwrap().mute);
            assert_eq!(has_added(&cfg), is_added);
            assert_eq!(driver.daemon.shared.commit_count(), commits);
            let error = driver.app.last_error.as_deref();
            if is_added {
                assert_eq!(error, None);
            } else {
                assert_eq!(
                    error,
                    Some(
                        "The audio service stopped twice before it applied the change, so the change was undone."
                    )
                );
                assert!(!driver.app.undo_config());
            }
        });
    }
}

#[gpui::test]
fn root_adr0278_i7_refusal_undoes_only_what_was_sent(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        driver.daemon.hold();
        driver.daemon.plan([Commit::Refuse]);
        add(driver.app, "added-uid");
        driver.wait_for_held_commit();
        turn(driver.app, "mic-b", false);
        // The new input comes before this one in the list.
        let mic = channel(driver.app, "mic");
        driver.app.apply_channel_gain_db(mic, -6.0);
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert!(!has_added(&cfg));
        assert!(!input(&cfg, "mic-b").unwrap().enabled);
        assert!((gain_db(&cfg) + 6.0).abs() < 1e-6);
        let error = driver.app.last_error.as_deref();
        assert!(error.is_some_and(|error| error.contains("refused by the test")));
    });
}

/// A device that the daemon does not turn off stays off on the screen, and is tried again.
#[gpui::test]
fn root_adr0278_i7_refused_silence_is_kept_and_sent_again(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        driver.daemon.plan([Commit::Refuse; 4]);
        turn(driver.app, "mic-b", false);
        driver.tick_until("the wait ends", |app, _| !app.is_applying_changes());
        assert_eq!(driver.daemon.shared.commit_count(), 4);
        assert_eq!(labels(driver.app), [None, Some("Not applied"), None]);
        let is_on = |cfg: &VoxidConfig| input(cfg, "mic-b").unwrap().enabled;
        assert!(!is_on(&driver.app.desired_config));
        assert!(!is_on(&dir.saved()));
        assert!(is_on(&driver.daemon.shared.config()));

        driver.set_gain(-6.0);
        let cfg = driver.settle(dir);
        assert!(!is_on(&cfg));
        assert_eq!(labels(driver.app), [None; 3]);
        // It goes before the gain.
        let applied = driver.daemon.shared.applied.lock().unwrap().clone();
        assert_eq!(applied.len(), 2);
        assert!(!is_on(&applied[0]));
        assert!(gain_db(&applied[0]).abs() < 1e-6);
    });
}

#[gpui::test]
fn root_adr0278_i8_conflicts_keep_the_changes_of_both(cx: &mut TestAppContext) {
    with_app_of(cx, &config_with_one_off(), |driver, dir| {
        for (conflicts, is_applied) in [(1, true), (3, true), (4, false)] {
            driver.daemon.shared.received().clear();
            let gain = driver.daemon.shared.config().outputs[0].gain_db;
            let edits = &driver.daemon.shared.edits_before_live;
            edits.store(conflicts, Ordering::Relaxed);
            turn(driver.app, "mic-a", true);
            let cfg = driver.settle(dir);
            assert_eq!(input(&cfg, "mic-a").unwrap().enabled, is_applied);
            let edits = u8::try_from(conflicts).unwrap();
            assert!((cfg.outputs[0].gain_db - (gain - f32::from(edits))).abs() < 1e-6);
            assert_eq!(count(driver, "conflict"), conflicts);
            assert_eq!(count(driver, "commit"), usize::from(is_applied));
            assert_eq!(driver.app.last_error.is_some(), !is_applied);
            turn(driver.app, "mic-a", false);
            driver.settle(dir);
        }
    });
}

#[gpui::test]
fn root_adr0278_i8_another_daemon_gets_every_unsaved_change(cx: &mut TestAppContext) {
    with_app_of(cx, &config_with_one_off(), |driver, dir| {
        driver.daemon.hold();
        add(driver.app, "added-uid");
        driver.wait_for_held_commit();
        turn(driver.app, "mic-a", true);
        driver.daemon.answer_one();
        // It has read the file and has the same revision, which tells nothing then.
        *driver.daemon.shared.config.lock().unwrap() = dir.saved();
        fs::write(voxid::engine::lock_file_path(&dir.0), "1").unwrap();
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert!(has_added(&cfg));
        assert!(input(&cfg, "mic-a").unwrap().enabled);
        assert_eq!(driver.app.last_error, None);
    });
}

#[gpui::test]
fn root_adr0278_i8_a_configuration_that_changes_while_it_is_read_is_not_used(
    cx: &mut TestAppContext,
) {
    with_app_of(cx, &config_with_one_off(), |driver, dir| {
        let gain = driver.daemon.shared.config().outputs[0].gain_db;
        driver.daemon.plan([Commit::CutWithoutApply]);
        let edits = &driver.daemon.shared.edits_after_reads;
        edits.store(1, Ordering::Relaxed);
        turn(driver.app, "mic-a", true);
        let cfg = driver.settle(dir);
        assert!(input(&cfg, "mic-a").unwrap().enabled);
        assert!((cfg.outputs[0].gain_db - (gain - 1.0)).abs() < 1e-6);
        assert_eq!(count(driver, "conflict"), 0);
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

/// The old daemon goes on after a restart that failed, so it still has to turn the device off.
#[gpui::test]
fn root_adr0278_i7_changes_during_a_failed_restart_are_sent(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        bridge.set_daemon_restart_controller_for_test(FailedRestart);
        assert!(bridge.begin_daemon_restart().unwrap());
        turn(driver.app, "mic-b", false);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !driver.app.poll_daemon_restart() {
            assert!(Instant::now() < deadline, "the restart never ends");
            sleep(Duration::from_millis(5));
        }
        let cfg = driver.settle(dir);
        assert!(!input(&cfg, "mic-b").unwrap().enabled);
    });
}

/// Turns the first microphone on, and off again before the daemon has answered.
fn turn_on_and_off(driver: &mut Driver) {
    driver.daemon.hold();
    turn(driver.app, "mic-a", true);
    driver.wait_for_held_commit();
    turn(driver.app, "mic-a", false);
}

/// Waits for the small request that silences the first microphone.
fn wait_until_silenced(driver: &Driver) {
    let inputs = config_with_one_off().normalized().inputs;
    let at = inputs.iter().position(|input| input.id == "mic-a").unwrap();
    let request = format!("SetInputEnabled {{ id: InputId({at}), enabled: false }}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while count(driver, &request) == 0 {
        assert!(
            Instant::now() < deadline,
            "no `{request}` in {:?}",
            driver.daemon.shared.received()
        );
        sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn root_adr0278_i10_quit_waits_until_the_input_is_off(cx: &mut TestAppContext) {
    const SHOWN: QuitRequestOutcome =
        QuitRequestOutcome::ShowConfirmation(QuitTargetMode::DetachKeepDaemon);
    with_app_of(cx, &config_with_one_off(), |driver, dir| {
        *driver.daemon.shared.recording.lock().unwrap() = None;
        driver.tick_until("the recording has ended", |app, _| {
            !app.state.audio_status.recording_active
        });
        turn_on_and_off(driver);
        assert_eq!(driver.app.request_quit(QuitRequestSource::CmdQ), SHOWN);
        let plan = driver.app.ui.quit_confirmation().unwrap().plan.clone();
        assert_eq!(
            plan.message,
            "Turning off inputs and outputs before quitting..."
        );
        assert_eq!(
            (plan.cancel_label, plan.stop_and_quit_label),
            ("Cancel", "Quit Anyway")
        );
        let cancel = QuitConfirmationChoice::Cancel;
        let _ = driver.app.resolve_quit_confirmation(cancel);
        for _ in 0..5 {
            driver.tick();
        }
        assert!(driver.app.ui.quit_confirmation().is_none());

        assert_eq!(driver.app.request_quit(QuitRequestSource::CmdQ), SHOWN);
        driver.tick();
        assert!(!driver.app.is_quit_committed());
        assert_eq!(driver.app.take_quit_outcome(), None);
        driver.daemon.release();
        driver.tick_until("the GUI quits", |app, _| app.is_quit_committed());
        assert_eq!(
            driver.app.take_quit_outcome(),
            Some(QuitRequestOutcome::ProceedQuit(
                QuitTargetMode::DetachKeepDaemon
            ))
        );
        for cfg in [driver.daemon.shared.config(), dir.saved()] {
            assert!(!input(&cfg, "mic-a").unwrap().enabled);
        }
    });
}

#[gpui::test]
fn root_adr0278_i10_quit_anyway_silences_the_input(cx: &mut TestAppContext) {
    with_app_of(cx, &config_with_one_off(), |driver, dir| {
        *driver.daemon.shared.recording.lock().unwrap() = None;
        driver.tick_until("the recording has ended", |app, _| {
            !app.state.audio_status.recording_active
        });
        turn_on_and_off(driver);
        let _ = driver.app.request_quit(QuitRequestSource::CmdQ);
        let took = timed(|| {
            assert!(matches!(
                driver
                    .app
                    .resolve_quit_confirmation(QuitConfirmationChoice::StopActiveAndQuit),
                QuitRequestOutcome::ProceedQuit(_)
            ));
        });
        assert!(took < Duration::from_secs(4), "the quit takes {took:?}");
        assert!(!input(&dir.saved(), "mic-a").unwrap().enabled);
        driver.daemon.release();
        wait_until_silenced(driver);
    });
}

#[gpui::test]
fn root_adr0278_i10_exit_without_a_request_silences_the_input(cx: &mut TestAppContext) {
    with_app_of(cx, &config_with_one_off(), |driver, dir| {
        turn_on_and_off(driver);
        let took = timed(|| finalize_app_exit(driver.app));
        assert!(took < Duration::from_secs(4), "the exit takes {took:?}");
        assert!(!input(&dir.saved(), "mic-a").unwrap().enabled);
        driver.daemon.release();
        wait_until_silenced(driver);
    });
}

#[gpui::test]
fn root_adr0278_diagnosis_shows_the_result_after_the_answer(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        hold_a_commit(driver);
        let action = DegradedAction::TurnOffChannel {
            device_id: "mic-a".to_string(),
            direction: FaultedDeviceDirection::Input,
            display_name: "Mic A".to_string(),
        };
        assert!(driver.app.trigger_degraded_action(action));
        driver.tick();
        assert_eq!(
            driver.app.degraded_diagnosis_modal.feedback,
            Some(DegradedRecoveryFeedback::InProgress {
                message: "Turning off \"Mic A\"...".to_string()
            })
        );
        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert!(!input(&cfg, "mic-a").unwrap().enabled);
        // The files of the decks are still missing.
        assert!(
            driver
                .failure()
                .starts_with("Turned off \"Mic A\", but another issue remains")
        );
    });
}

/// A setting that reopens the audio devices can take longer than other requests may, and shows no
/// timeout.
#[gpui::test]
fn root_adr0278_late_device_settings_are_kept_without_a_timeout(cx: &mut TestAppContext) {
    /// Longer than another request waits for its answer, including the second attempt.
    const LONGER_THAN_A_REQUEST: Duration = Duration::from_millis(11_000);
    let changes: [Operation; 2] = [
        |app| {
            assert!(app.dispatch_action(StateAction::SetCaptureBlockPolicy {
                policy: CaptureBlockPolicy::Decoupled128,
            }));
        },
        |app| app.apply_buffer_frames(1_024),
    ];
    with_app(cx, |driver, dir| {
        for change in changes {
            *driver.daemon.shared.answer_after.lock().unwrap() = Some(LONGER_THAN_A_REQUEST);
            let started = Instant::now();
            change(driver.app);
            driver.tick_until("the late answer arrives", |app, _| {
                assert_eq!(app.last_error, None);
                !app.is_applying_changes()
            });
            assert!(started.elapsed() >= LONGER_THAN_A_REQUEST);
        }
        // The same in the GUI, the daemon and the file.
        let audio = driver.settle(dir).audio;
        assert_eq!(audio.capture_block_policy, CaptureBlockPolicy::Decoupled128);
        assert_eq!(audio.buffer_frames, 1_024);
    });
}
