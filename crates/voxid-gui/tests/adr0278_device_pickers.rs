//! root ADR 0278: a device picker opens without waiting for the list of the daemon, and its rows
//! stay in place when the list arrives.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::{Duration, Instant};

use gpui::{Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext};
use voxid::catalog::{CatalogAppEntry, CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot};
use voxid_gui::app::{DevicePicker, PickerKind, VoxidApp};

use fake_daemon::*;

const PICKERS: [PickerKind; 3] = [
    PickerKind::InputSource,
    PickerKind::OutputTarget,
    PickerKind::MonitorDevice,
];

fn device(uid: &str) -> CatalogDeviceEntry {
    CatalogDeviceEntry {
        uid: uid.to_string(),
        name: format!("Device {uid}"),
        channels: 2,
        sample_rate_hz: 48_000,
        is_default: false,
    }
}

fn catalog(uids: &[&str], pids: &[u32]) -> CatalogSnapshot {
    CatalogSnapshot {
        capabilities: CatalogCapabilities {
            supports_physical_inputs: true,
            supports_physical_outputs: true,
            supports_application_audio: true,
            supports_system_audio: false,
        },
        physical_inputs: uids.iter().map(|uid| device(uid)).collect(),
        physical_outputs: uids.iter().map(|uid| device(uid)).collect(),
        applications: pids
            .iter()
            .map(|&pid| CatalogAppEntry {
                pid,
                name: format!("App {pid}"),
                bundle_id: Some("test.app".to_string()),
            })
            .collect(),
        system_audio_available: false,
    }
}

fn list(daemon: &FakeDaemon, listed: CatalogSnapshot) {
    *daemon.shared.catalog.lock().unwrap() = listed;
}

/// Runs `test` with a GUI that is attached to a daemon and has its list.
fn with_window(
    cx: &mut TestAppContext,
    listed: CatalogSnapshot,
    test: impl FnOnce(&Entity<VoxidApp>, &mut VisualTestContext, &FakeDaemon),
) {
    let dir = TempDir::new(&config());
    let daemon = FakeDaemon::start_with(&dir.0, config(), |shared| {
        *shared.catalog.lock().unwrap() = listed.clone();
    });
    let (app, cx) = open_app(cx, &dir);
    tick_until(&app, cx, "the GUI is attached", |app| {
        app.audio_status_state_label() == "DEGRADED"
    });
    app.read_with(cx, |app, _| assert_eq!(app.catalog_snapshot, listed));
    test(&app, cx, &daemon);
    // A failed test must not wait for a daemon that holds its answer.
    daemon
        .shared
        .holding_catalog
        .store(false, Ordering::Relaxed);
}

fn tick(app: &Entity<VoxidApp>, cx: &mut VisualTestContext) {
    app.update(cx, |app, cx| {
        app.tick_ui_outcome();
        cx.notify();
    });
    cx.run_until_parked();
}

fn tick_until(
    app: &Entity<VoxidApp>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&VoxidApp) -> bool,
) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        tick(app, cx);
        if app.read_with(cx, |app, _| done(app)) {
            return;
        }
        assert!(Instant::now() < deadline, "{what} never happens");
        sleep(Duration::from_millis(5));
    }
}

/// Ticks until the list that the daemon holds has arrived.
fn receive_list(app: &Entity<VoxidApp>, cx: &mut VisualTestContext, daemon: &FakeDaemon) {
    daemon
        .shared
        .holding_catalog
        .store(false, Ordering::Relaxed);
    let listed = daemon.shared.catalog.lock().unwrap().clone();
    tick_until(app, cx, "the list arrives", |app| {
        app.bridge_for_test().unwrap().catalog_snapshot() == Some(&listed)
    });
}

/// Opens a picker, and returns when the daemon has been asked for the list and holds it.
fn open_and_hold(
    app: &Entity<VoxidApp>,
    cx: &mut VisualTestContext,
    daemon: &FakeDaemon,
    kind: PickerKind,
) {
    let asked = daemon.shared.catalog_requests.load(Ordering::Relaxed);
    daemon.shared.holding_catalog.store(true, Ordering::Relaxed);
    app.update(cx, |app, cx| {
        app.open_picker(kind);
        cx.notify();
    });
    let shared = std::sync::Arc::clone(&daemon.shared);
    tick_until(app, cx, "the daemon is asked", move |_| {
        shared.catalog_requests.load(Ordering::Relaxed) > asked
    });
}

fn bounds(cx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(id).unwrap_or_else(|| panic!("no `{id}`"))
}

#[gpui::test]
fn root_adr0278_i1_a1_pickers_open_before_the_answer(cx: &mut TestAppContext) {
    with_window(cx, catalog(&["a", "b"], &[1]), |app, cx, daemon| {
        // Replacing the device of a channel opens the picker of inputs too.
        for (kind, replaced) in PICKERS
            .map(|kind| (kind, None))
            .into_iter()
            .chain([(PickerKind::InputSource, Some(MIC))])
        {
            let asked = daemon.shared.catalog_requests.load(Ordering::Relaxed);
            daemon.shared.holding_catalog.store(true, Ordering::Relaxed);
            let took = app.update(cx, |app, _| {
                app.ui.close_picker();
                if replaced.is_some() {
                    // The picker keeps the channel when it opens again.
                    app.ui.open_picker(DevicePicker {
                        kind,
                        replace_channel: replaced,
                    });
                }
                timed(|| app.open_picker(kind))
            });
            assert!(took < DELAY_LIMIT, "{kind:?} opens after {took:?}");
            app.read_with(cx, |app, _| {
                assert_eq!(app.ui.picker_kind(), Some(kind));
                assert_eq!(app.ui.picker_replace_channel(), replaced);
                assert_eq!(app.catalog_snapshot, catalog(&["a", "b"], &[1]));
            });
            let shared = std::sync::Arc::clone(&daemon.shared);
            tick_until(app, cx, "the daemon is asked", move |_| {
                shared.catalog_requests.load(Ordering::Relaxed) > asked
            });
            assert!(app.read_with(cx, |app, _| {
                app.bridge_for_test().unwrap().is_waiting_for_daemon()
            }));
            daemon
                .shared
                .holding_catalog
                .store(false, Ordering::Relaxed);
            // The next list must not be taken for this one.
            tick_until(app, cx, "the list arrives", |app| {
                !app.bridge_for_test().unwrap().is_listing_devices_for_test()
            });
        }
    });
}

#[gpui::test]
fn root_adr0278_i11_rows_stay_in_place_when_the_list_arrives(cx: &mut TestAppContext) {
    with_window(cx, catalog(&["a", "b"], &[1]), |app, cx, daemon| {
        open_and_hold(app, cx, daemon, PickerKind::InputSource);
        let rows = ["pick-phys-in-a", "pick-phys-in-b", "pick-app-1-test.app"];
        let before = rows.map(|id| bounds(cx, id));
        let b = before[1].center();
        cx.simulate_mouse_down(b, MouseButton::Left, Modifiers::default());

        // `a` is gone, and the new entries come first.
        list(daemon, catalog(&["new", "b"], &[7, 1]));
        receive_list(app, cx, daemon);
        assert_eq!(rows.map(|id| bounds(cx, id)), before);
        let new_rows = ["pick-phys-in-new", "pick-app-7-test.app"].map(|id| bounds(cx, id));
        assert!(new_rows.iter().all(|row| row.top() >= before[2].bottom()));

        cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        app.read_with(cx, |app, _| {
            assert_eq!(app.last_error, None);
            let inputs = app.desired_config.inputs.iter();
            let devices = inputs.filter_map(|input| input.driver_device.as_deref());
            assert_eq!(
                devices.filter(|uid| *uid != "queue").collect::<Vec<_>>(),
                ["b"]
            );
        });

        // The next picker has the new order.
        tick(app, cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.catalog_snapshot, catalog(&["new", "b"], &[7, 1]));
        });
    });
}

#[gpui::test]
fn root_adr0278_first_list_fills_an_empty_picker(cx: &mut TestAppContext) {
    with_window(cx, CatalogSnapshot::default(), |app, cx, daemon| {
        list(daemon, catalog(&["a", "b"], &[]));
        open_and_hold(app, cx, daemon, PickerKind::MonitorDevice);
        assert!(cx.debug_bounds("pick-mon-a").is_none());
        receive_list(app, cx, daemon);
        assert!(cx.debug_bounds("pick-mon-a").is_some());
        assert!(cx.debug_bounds("pick-mon-b").is_some());
    });
}

#[gpui::test]
fn root_adr0278_devices_are_listed_after_a_pending_commit(cx: &mut TestAppContext) {
    with_window(cx, catalog(&["a", "b"], &[1]), |app, cx, daemon| {
        let asked = daemon.shared.catalog_requests.load(Ordering::Relaxed);
        daemon.hold();
        app.update(cx, |app, _| {
            assert!(app.dispatch_with_undo(
                voxid_gui::state_actions::StateAction::SetSeButtonAudioFile {
                    id: "1".to_string(),
                    path: new("1"),
                }
            ));
            app.open_picker(PickerKind::InputSource);
        });
        let shared = std::sync::Arc::clone(&daemon.shared);
        tick_until(app, cx, "the commit arrives", move |_| {
            shared.is_held.load(Ordering::Relaxed)
        });
        for _ in 0..10 {
            tick(app, cx);
        }
        assert!(app.read_with(cx, |app, _| {
            !app.bridge_for_test().unwrap().is_listing_devices_for_test()
        }));
        daemon.release();
        let shared = std::sync::Arc::clone(&daemon.shared);
        tick_until(app, cx, "the devices are listed", move |_| {
            shared.catalog_requests.load(Ordering::Relaxed) == asked + 1
        });
    });
}
