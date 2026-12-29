//! Integration tests for ADR 0099 (shared sidebar Input/Output reorder, output-top-drop-zone,
//! Output row Before/After drops, group membership, `BusId` invariance, and persistence).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use voxid::config::{ChannelGroup, GroupKind, InputDevice, OutputDevice, VoxidConfig};
use voxid::fs as vfs;
use voxid::ui_state::{
    AudioEngineStatus, ChannelId, GroupId, IoDirection, ReorderPlacement, SelectionTarget,
    SnapshotId, VoxidShellState,
};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{GuiEngineBridge, OUTPUT_CHANNEL_ID_OFFSET};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0099-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));

    let mut bus1 = OutputDevice::new("bus-1", "Bus 1");
    bus1.gain_db = -6.0;
    bus1.monitor = false;
    let mut bus2 = OutputDevice::new("bus-2", "Bus 2");
    bus2.gain_db = 3.0;
    bus2.monitor = true;
    let bus3 = OutputDevice::new("bus-3", "Bus 3");
    cfg.outputs.push(bus1);
    cfg.outputs.push(bus2);
    cfg.outputs.push(bus3);

    cfg.groups.push(ChannelGroup {
        id: "in-grp".to_string(),
        name: "In Group".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic-1".to_string()],
        gain_db: 0.0,
        mute: false,
        enabled: true,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.groups.push(ChannelGroup {
        id: "out-grp".to_string(),
        name: "Out Group".to_string(),
        kind: GroupKind::Output,
        member_ids: vec!["bus-1".to_string(), "bus-2".to_string()],
        gain_db: 0.0,
        mute: false,
        enabled: true,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.normalized()
}

fn new_shell_state() -> VoxidShellState {
    VoxidShellState::new(
        SnapshotId("default".to_string()),
        vec![SnapshotId("default".to_string())],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 256,
            estimated_latency_ms: 5.33,
            latency_metrics: Default::default(),
            clock_mode: Default::default(),
            howling_mode: Default::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        },
    )
}

#[gpui::test]
fn adr0099_i1_i2_i3_a1_a2_a3_gui_output_reorder_to_top_group_drop_and_restart(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("out");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run1");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let (window, app) = {
        let win = cx.add_window(|_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir)
        });
        let entity = win.root(cx).unwrap();
        (win, entity)
    };

    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let bus1_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);
    let bus2_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET + 1);
    let bus3_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET + 2);
    let mic1_cid = ChannelId(0);

    let (in_gid, out_gid) = app.read_with(&vcx, |this, _| {
        assert_eq!(this.last_error, None, "startup error");
        let in_g = this
            .state
            .groups
            .iter()
            .find(|g| g.direction == IoDirection::Input)
            .unwrap()
            .id;
        let out_g = this
            .state
            .groups
            .iter()
            .find(|g| g.direction == IoDirection::Output)
            .unwrap()
            .id;
        (in_g, out_g)
    });

    // Verify top drop zones and output rows are rendered and bounds are recorded for both Input and Output.
    assert!(vcx.debug_bounds("input-top-drop-zone").is_some());
    assert!(vcx.debug_bounds("output-top-drop-zone").is_some());
    assert!(vcx.debug_bounds("output-unassigned-drop-zone").is_some());
    assert!(vcx.debug_bounds("ch-row-10000").is_some());
    assert!(vcx.debug_bounds("ch-row-10001").is_some());
    assert!(vcx.debug_bounds("ch-row-10002").is_some());
    app.read_with(&vcx, |this, _| {
        let bounds = this.channel_row_bounds.borrow();
        assert!(bounds.contains_key(&mic1_cid));
        assert!(bounds.contains_key(&bus1_cid));
        assert!(bounds.contains_key(&bus2_cid));
        assert!(bounds.contains_key(&bus3_cid));
    });

    // 1. Drop grouped bus-2 onto output-top-drop-zone (Top, Some(None)):
    //    bus-2 becomes output_order[0], unassigned, and renders above out-grp box.
    app.update(&mut vcx, |this, cx| {
        this.state.selected_target = Some(SelectionTarget::Channel(bus2_cid));
        this.reorder_channel(bus2_cid, ReorderPlacement::Top, Some(None));
        assert!(this.last_error.is_none());
        cx.notify();
    });
    vcx.run_until_parked();

    app.read_with(&vcx, |this, _| {
        let out_ids: Vec<ChannelId> = this
            .state
            .channels
            .iter()
            .filter(|c| c.direction == IoDirection::Output)
            .map(|c| c.id)
            .collect();
        assert_eq!(out_ids, vec![bus2_cid, bus1_cid, bus3_cid]);
        assert_eq!(this.state.channel(bus2_cid).unwrap().group_id, None);
        assert_eq!(
            this.state.selected_target,
            Some(SelectionTarget::Channel(bus2_cid))
        );
    });
    assert_eq!(out_gid, GroupId(1));
    let top_bus2_bounds = vcx.debug_bounds("ch-row-10001").unwrap();
    let out_grp_bounds = vcx.debug_bounds("group-drop-1").unwrap();
    assert!(
        top_bus2_bounds.origin.y < out_grp_bounds.origin.y,
        "top ungrouped bus-2 ({:?}) should render above out-grp ({:?})",
        top_bus2_bounds.origin.y,
        out_grp_bounds.origin.y
    );

    // 2. Drop ungrouped bus-3 After bus-1 inside out-grp (group membership + position).
    app.update(&mut vcx, |this, cx| {
        this.reorder_channel(
            bus3_cid,
            ReorderPlacement::After(bus1_cid),
            Some(Some(out_gid)),
        );
        assert!(this.last_error.is_none());
        cx.notify();
    });
    vcx.run_until_parked();

    app.read_with(&vcx, |this, _| {
        let out_ids: Vec<ChannelId> = this
            .state
            .channels
            .iter()
            .filter(|c| c.direction == IoDirection::Output)
            .map(|c| c.id)
            .collect();
        assert_eq!(out_ids, vec![bus2_cid, bus1_cid, bus3_cid]);
        assert_eq!(
            this.state.channel(bus3_cid).unwrap().group_id,
            Some(out_gid)
        );
    });

    // 3. Drop bus-3 Before bus-2 (ungrouped) -> bus-3 moves to index 0 and becomes ungrouped.
    app.update(&mut vcx, |this, cx| {
        this.reorder_channel(bus3_cid, ReorderPlacement::Before(bus2_cid), Some(None));
        assert!(this.last_error.is_none());
        cx.notify();
    });
    vcx.run_until_parked();

    // 4. Drop bus-3 onto output-unassigned-drop-zone (Bottom, Some(None)).
    app.update(&mut vcx, |this, cx| {
        this.reorder_channel(bus3_cid, ReorderPlacement::Bottom, Some(None));
        assert!(this.last_error.is_none());
        cx.notify();
    });
    vcx.run_until_parked();

    // Now output order is [bus-2, bus-1, bus-3] with bus-1 in out-grp, bus-2 & bus-3 ungrouped.
    // 5. Pure reorder without group change: move bus-3 Before bus-2 (both ungrouped).
    //    Verify pending_save() == true and no immediate config save count bump.
    let saves_before = app.read_with(&vcx, |this, _| this.config_save_count());
    app.update(&mut vcx, |this, cx| {
        this.reorder_channel(bus3_cid, ReorderPlacement::Before(bus2_cid), Some(None));
        assert!(this.last_error.is_none());
        assert!(this.bridge_mut().unwrap().pending_save());
        assert_eq!(this.config_save_count(), saves_before);
        cx.notify();
    });
    vcx.run_until_parked();

    // 6. Self-drop is a no-op and does not trigger extra saves.
    app.update(&mut vcx, |this, _| {
        this.reorder_channel(bus2_cid, ReorderPlacement::Before(bus2_cid), Some(None));
        assert_eq!(this.config_save_count(), saves_before);
    });

    // 7. Cross-direction reorder (Output anchored on Input or assigned to Input group) is rejected with last_error.
    app.update(&mut vcx, |this, _| {
        this.reorder_channel(bus2_cid, ReorderPlacement::Before(mic1_cid), None);
        assert!(this.last_error.is_some());
        this.last_error = None;
        this.reorder_channel(bus2_cid, ReorderPlacement::Top, Some(Some(in_gid)));
        assert!(this.last_error.is_some());
        this.last_error = None;
        this.reorder_channel(mic1_cid, ReorderPlacement::Top, Some(Some(out_gid)));
        assert!(this.last_error.is_some());
        this.last_error = None;
    });

    // 8. Verify BusId / gain / monitor correspondence stays intact after reordering bus-2 before bus-1 (I1).
    app.update(&mut vcx, |this, _| {
        // bus-2 has canonical BusId(1); changing bus-2 gain must not affect bus-1 (BusId(0)).
        this.bridge_mut()
            .unwrap()
            .set_bus_gain_db(bus2_cid, 5.0)
            .unwrap();
        let cfg = this.bridge_mut().unwrap().config();
        assert_eq!(cfg.outputs[0].id, "bus-1");
        assert!((cfg.outputs[0].gain_db - (-6.0)).abs() < 1e-4);
        assert!(!cfg.outputs[0].monitor);
        assert_eq!(cfg.outputs[1].id, "bus-2");
        assert!((cfg.outputs[1].gain_db - 5.0).abs() < 1e-4);
        assert!(cfg.outputs[1].monitor);
    });

    // 9. Debounce expiration flushes `output_order` to config.toml.
    app.update(&mut vcx, |this, _| {
        this.backdate_dirty_for_test(Duration::from_secs(6));
        this.pump_engine_io();
        assert!(!this.bridge_mut().unwrap().pending_save());
        assert_eq!(this.config_save_count(), saves_before + 1);
    });

    // 10. Restart fresh VoxidApp and verify [bus-3, bus-2, bus-1] order and group membership restore.
    let (_win2, app2) = {
        let win = cx.add_window(|_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(
                cx,
                cfg_path.clone(),
                dir.join("run2"),
            )
        });
        let entity = win.root(cx).unwrap();
        (win, entity)
    };
    app2.read_with(&vcx, |this, _| {
        let out_ids: Vec<ChannelId> = this
            .state
            .channels
            .iter()
            .filter(|c| c.direction == IoDirection::Output)
            .map(|c| c.id)
            .collect();
        assert_eq!(out_ids, vec![bus3_cid, bus2_cid, bus1_cid]);
        assert_eq!(this.state.channel(bus3_cid).unwrap().group_id, None);
        assert_eq!(this.state.channel(bus2_cid).unwrap().group_id, None);
        assert_eq!(
            this.state.channel(bus1_cid).unwrap().group_id,
            Some(GroupId(1))
        );
    });

    // 11. Verify GuiEngineBridge::startup + sync_into_shell_state directly restores order without altering BusId.
    let bridge2 = GuiEngineBridge::startup_for_test(cfg_path, dir.join("run3")).unwrap();
    let mut shell = new_shell_state();
    let mut mon = HashMap::new();
    bridge2.sync_into_shell_state(&mut shell, &mut mon);
    let out_ids: Vec<ChannelId> = shell
        .channels
        .iter()
        .filter(|c| c.direction == IoDirection::Output)
        .map(|c| c.id)
        .collect();
    assert_eq!(out_ids, vec![bus3_cid, bus2_cid, bus1_cid]);
    assert_eq!(mon.get(&bus1_cid), Some(&false));
    assert_eq!(mon.get(&bus2_cid), Some(&true));
}
