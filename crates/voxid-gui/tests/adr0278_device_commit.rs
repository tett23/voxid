//! root ADR 0278: devices are added, removed, turned on and off without blocking the UI thread.

#![cfg(all(unix, not(target_arch = "wasm32")))]

mod deck_support;
mod fake_daemon;

use std::collections::BTreeMap;

use gpui::TestAppContext;
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, InputDevice, InputSourceKind, NodePosition,
    VoxidConfig,
};
use voxid_gui::app::{PickerKind, VoxidApp};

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

/// Every operation and tick returns while the daemon holds its first answer.
#[gpui::test]
fn root_adr0278_i1_a1_device_changes_return_before_the_answer(cx: &mut TestAppContext) {
    with_app_of(cx, &device_config(), |driver, dir| {
        driver.daemon.hold();
        let operations: [(&str, fn(&mut VoxidApp)); 9] = [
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

        driver.daemon.release();
        let cfg = driver.settle(dir);
        assert_eq!(cfg.audio.buffer_frames, 1_024);
        assert!(
            cfg.inputs
                .iter()
                .any(|i| i.driver_device.as_deref() == Some("added-uid"))
        );
        assert!(input(&cfg, "mic-a").unwrap().enabled);
        assert!(!input(&cfg, "mic-b").unwrap().enabled);
        assert!(input(&cfg, "mic-c").is_none());
        assert_eq!(driver.app.last_error, None);
    });
}
