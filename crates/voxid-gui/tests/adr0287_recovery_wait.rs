//! root ADR 0287: edits that the daemon refuses while its audio devices recover stay on the screen
//! and are sent again once.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::sync::atomic::Ordering;

use gpui::TestAppContext;
use voxid::config::{InputDevice, InputSourceKind, VoxidConfig};
use voxid::engine::IoState;
use voxid::ui_state::ChannelId;
use voxid_gui::app::VoxidApp;
use voxid_gui::quit_guard::{QuitRequestOutcome, QuitRequestSource, QuitTargetMode};
use voxid_gui::state_actions::StateAction;

use fake_daemon::*;

const RECOVERING: &str = "io_recovering";
const RECOVERING_LABEL: &str = "Audio devices are recovering. Your changes take effect after this.";
const STALLED_LABEL: &str =
    "Audio devices are not responding. If audio does not come back, press Restart Daemon.";

fn device_config() -> VoxidConfig {
    let mut cfg = config();
    for id in ["mic-a", "mic-b", "mic-c"] {
        cfg.inputs.push(InputDevice::new(id, id));
    }
    cfg.normalized()
}

fn input<'a>(cfg: &'a VoxidConfig, id: &str) -> Option<&'a InputDevice> {
    cfg.inputs.iter().find(|input| input.id == id)
}

fn is_on(cfg: &VoxidConfig, id: &str) -> bool {
    input(cfg, id).unwrap().enabled
}

fn has_added(cfg: &VoxidConfig) -> bool {
    let mut inputs = cfg.inputs.iter();
    inputs.any(|input| input.driver_device.as_deref() == Some("added-uid"))
}

fn channel(app: &VoxidApp, id: &str) -> ChannelId {
    let at = app.desired_config.inputs.iter().position(|i| i.id == id);
    ChannelId(u32::try_from(at.unwrap()).unwrap())
}

fn add(app: &mut VoxidApp) {
    let uid = Some("added-uid".to_string());
    app.add_picked_input("Added", InputSourceKind::PhysicalDevice, uid, None);
    assert_eq!(app.last_error, None);
}

fn remove(app: &mut VoxidApp, id: &str) {
    app.bridge_mut_for_test()
        .unwrap()
        .remove_device(id)
        .unwrap();
    app.sync_desired_from_bridge();
}

fn mute(app: &mut VoxidApp, id: &str) {
    assert!(app.dispatch_with_undo(StateAction::SetInputMute {
        id: id.to_string(),
        muted: true,
    }));
}

fn labels(driver: &Driver) -> Vec<String> {
    let tracker = &driver.app.state.loading_tracker;
    let shown = tracker.visible_operations(driver.now_ms);
    shown.iter().map(|op| op.label.clone()).collect()
}

fn shows(app: &VoxidApp, now_ms: u64, label: &str) -> bool {
    let shown = app.state.loading_tracker.visible_operations(now_ms);
    shown.iter().any(|op| op.label == label)
}

/// Long enough to have asked for the diagnostics twice.
fn tick_for(driver: &mut Driver, ms: u64) {
    let end = driver.now_ms + ms;
    while driver.now_ms < end {
        driver.tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Adds an input that the daemon refuses with `code`, and returns when the GUI waits.
fn refuse_an_addition(driver: &mut Driver, code: &'static str) {
    driver.daemon.set_io_state(IoState::Recovering);
    driver.daemon.plan([Commit::OnlyStops(code)]);
    add(driver.app);
    wait_for_label(driver, RECOVERING_LABEL);
    assert_eq!(driver.daemon.shared.commit_count(), 1);
}

fn wait_for_label(driver: &mut Driver, label: &str) {
    let deadline = std::time::Instant::now() + PATIENCE;
    while !shows(driver.app, driver.now_ms, label) {
        driver.tick();
        assert!(
            std::time::Instant::now() < deadline,
            "no `{label}` in {:?}, error {:?}",
            labels(driver),
            driver.app.last_error
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[gpui::test]
fn adr0287_i11_refused_edits_wait_and_are_sent_once(cx: &mut TestAppContext) {
    for code in [RECOVERING, "io_recovery_stalled", "only_stops_applied"] {
        with_app_of(cx, &device_config(), |driver, dir| {
            refuse_an_addition(driver, code);
            tick_for(driver, 3_000);
            assert_eq!(driver.daemon.shared.commit_count(), 1);
            assert!(has_added(&driver.app.desired_config));
            assert_eq!(driver.app.last_error, None);

            // Another edit goes with it, but a mute does not wait.
            let mic = channel(driver.app, "mic");
            driver.app.apply_channel_gain_db(mic, -6.0);
            mute(driver.app, "mic-a");
            driver.tick_until("the mute arrives", |_, daemon| {
                input(&daemon.shared.config(), "mic-a").unwrap().mute
            });
            tick_for(driver, 1_000);
            assert_eq!(driver.daemon.shared.commit_count(), 2);
            assert!(gain_db(&driver.daemon.shared.config()).abs() < 1e-6);

            // Longer than any commit may take.
            driver.daemon.set_io_state(IoState::Stalled);
            wait_for_label(driver, STALLED_LABEL);
            driver.tick_at(driver.now_ms + 61_000);
            tick_for(driver, 1_000);
            assert!(has_added(&driver.app.desired_config));
            assert_eq!(driver.daemon.shared.commit_count(), 2);

            driver.daemon.set_io_state(IoState::Running);
            let cfg = driver.settle(dir);
            assert!(has_added(&cfg));
            assert!((gain_db(&cfg) + 6.0).abs() < 1e-6);
            assert_eq!(driver.daemon.shared.commit_count(), 3);
            assert_eq!(driver.app.last_error, None);
        });
    }
}

#[gpui::test]
fn adr0287_i11_second_refusal_undoes_the_edits(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        driver.daemon.set_io_state(IoState::Recovering);
        driver
            .daemon
            .plan([Commit::OnlyStops(RECOVERING), Commit::OnlyStops(RECOVERING)]);
        remove(driver.app, "mic-b");
        wait_for_label(driver, RECOVERING_LABEL);
        assert!(labels(driver).contains(&"Removing mic-b...".to_string()));
        assert!(input(&driver.app.desired_config, "mic-b").is_none());
        driver.daemon.set_io_state(IoState::Running);
        let cfg = driver.settle(dir);
        // What came back stays off.
        assert!(!is_on(&cfg, "mic-b"));
        assert_eq!(driver.daemon.shared.commit_count(), 2);
        let error = driver.app.last_error.as_deref();
        assert!(error.is_some_and(|error| error.contains("io_recovering by the test")));
    });
}

#[gpui::test]
fn adr0287_i11_edits_undone_by_hand_end_the_wait(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        refuse_an_addition(driver, RECOVERING);
        let cfg = &driver.app.desired_config;
        let is_added = |input: &&InputDevice| input.driver_device.as_deref() == Some("added-uid");
        let id = cfg.inputs.iter().find(is_added).unwrap().id.clone();
        remove(driver.app, &id);
        let cfg = driver.settle(dir);
        assert!(!has_added(&cfg));
        assert_eq!(driver.daemon.shared.commit_count(), 1);
        assert_eq!(driver.app.last_error, None);
    });
}

#[gpui::test]
fn adr0287_i11_another_reason_is_undone_at_once(cx: &mut TestAppContext) {
    for code in ["engine_error", "command_queue_full"] {
        with_app_of(cx, &device_config(), |driver, dir| {
            driver.daemon.set_io_state(IoState::Recovering);
            driver.daemon.plan([Commit::OnlyStops(code)]);
            add(driver.app);
            let cfg = driver.settle(dir);
            assert!(!has_added(&cfg));
            assert_eq!(driver.daemon.shared.commit_count(), 1);
            assert!(driver.app.last_error.is_some());
        });
    }
}

#[gpui::test]
fn adr0287_i11_stops_and_another_client_do_not_wait(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        refuse_an_addition(driver, RECOVERING);
        let bridge = driver.app.bridge_mut_for_test().unwrap();
        let _ = bridge.stop_recording();
        let shared = &driver.daemon.shared;
        driver.tick_until("the recording stops", |_, daemon| {
            daemon.shared.recording.lock().unwrap().is_none()
        });
        assert_eq!(shared.commit_count(), 1);

        // The configuration of the daemon is another one when the devices are back.
        shared.edits_before_live.store(0, Ordering::Relaxed);
        shared.edit_by_another_client();
        let gain = shared.config().outputs[0].gain_db;
        driver.daemon.set_io_state(IoState::Running);
        let cfg = driver.settle(dir);
        assert!(has_added(&cfg));
        assert!((cfg.outputs[0].gain_db - gain).abs() < 1e-6);
        assert_eq!(driver.app.last_error, None);
    });
}

/// The input is off although it could not be removed, so nothing has to be waited for.
#[gpui::test]
fn adr0287_i8_quit_does_not_wait_for_a_removal(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        *driver.daemon.shared.recording.lock().unwrap() = None;
        driver.tick_until("the recording has ended", |app, _| {
            !app.state.audio_status.recording_active
        });
        driver.daemon.set_io_state(IoState::Recovering);
        driver.daemon.plan([Commit::OnlyStops(RECOVERING)]);
        remove(driver.app, "mic-b");
        wait_for_label(driver, RECOVERING_LABEL);
        assert_eq!(
            driver.app.request_quit(QuitRequestSource::CmdQ),
            QuitRequestOutcome::ProceedQuit(QuitTargetMode::DetachKeepDaemon)
        );
        voxid_gui::app::quit_controller::finalize_app_exit(driver.app);
        assert!(input(&dir.saved(), "mic-b").is_none());
        assert!(!is_on(&driver.daemon.shared.config(), "mic-b"));
    });
}

const NOT_RECOVERED: &str =
    "Audio devices have not recovered for over two minutes, so the change was undone.";

/// The daemon may go on saying `Recovering`, although it calls a long one a standstill.
#[gpui::test]
fn adr0287_i11_wait_for_an_endless_recovery_ends(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        refuse_an_addition(driver, RECOVERING);
        let mic = channel(driver.app, "mic");
        driver.app.apply_channel_gain_db(mic, -6.0);
        mute(driver.app, "mic-a");
        driver.tick_until("the mute arrives", |_, daemon| {
            input(&daemon.shared.config(), "mic-a").unwrap().mute
        });
        // As long as a daemon may take to call it a standstill, when it makes the audio anew.
        driver.tick_at(driver.now_ms + 124_000);
        tick_for(driver, 1_000);
        assert!(has_added(&driver.app.desired_config));
        assert_eq!(driver.app.last_error, None);

        driver.tick_at(driver.now_ms + 6_000);
        let cfg = driver.settle(dir);
        assert!(!has_added(&cfg) && !has_added(&driver.app.desired_config));
        assert!(gain_db(&cfg).abs() < 1e-6);
        assert!(input(&cfg, "mic-a").unwrap().mute, "what is silent stays");
        assert_eq!(driver.app.last_error.as_deref(), Some(NOT_RECOVERED));
        assert_eq!(driver.daemon.shared.commit_count(), 2);

        // It still goes on, so the next refusal is undone as soon as that is known.
        driver.app.last_error = None;
        driver.daemon.plan([Commit::OnlyStops(RECOVERING)]);
        add(driver.app);
        let before = driver.now_ms;
        let cfg = driver.settle(dir);
        assert!(!has_added(&cfg));
        assert!(driver.now_ms - before < 10_000);
        assert_eq!(driver.app.last_error.as_deref(), Some(NOT_RECOVERED));

        // Another recovery has its own time.
        driver.app.last_error = None;
        driver.daemon.set_io_state(IoState::Running);
        tick_for(driver, 3_000);
        driver.daemon.set_io_state(IoState::Recovering);
        driver.daemon.plan([Commit::OnlyStops(RECOVERING)]);
        add(driver.app);
        wait_for_label(driver, RECOVERING_LABEL);
        tick_for(driver, 3_000);
        assert!(has_added(&driver.app.desired_config));
        driver.daemon.set_io_state(IoState::Running);
        assert!(has_added(&driver.settle(dir)));
        assert_eq!(driver.app.last_error, None);
    });
}
