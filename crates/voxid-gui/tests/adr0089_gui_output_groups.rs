//! Integration tests for ADR 0089 (GUI sidebar Virtual Outputs channel groups, drag/drop, persistence, and restart).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use voxid::config::{ChannelGroup, GroupKind, InputDevice, OutputDevice, VoxidConfig};
use voxid::fs as vfs;
use voxid::ui_state::{ChannelId, GroupId, IoDirection, SelectionTarget};
use voxid_gui::app::{InlineRenameState, VoxidApp};
use voxid_gui::bridge::OUTPUT_CHANNEL_ID_OFFSET;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0089-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    cfg.outputs.push(OutputDevice::new("bus-2", "Bus 2"));
    cfg.groups.push(ChannelGroup {
        id: "in-grp-1".to_string(),
        name: "In Group 1".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic-1".to_string()],
        gain_db: 0.0,
        mute: false,
        enabled: true,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0089_i1_i2_a1_a2_a3_gui_sidebar_output_groups_drag_persist_and_restart(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("gui-out-groups");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run1");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let (_win, app) = {
        let win = cx.add_window(|_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir)
        });
        let entity = win.root(cx).unwrap();
        (win, entity)
    };
    let mut vcx = gpui::VisualTestContext::from_window(_win.into(), cx);
    vcx.run_until_parked();

    let bus1_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET);
    let bus2_cid = ChannelId(OUTPUT_CHANNEL_ID_OFFSET + 1);
    let mic1_cid = ChannelId(0);
    let in_gid = GroupId(0);

    // 1. Add two Out groups via add_new_output_group.
    app.update(&mut vcx, |this, cx| {
        this.add_new_output_group();
        assert!(this.last_error.is_none());
        this.add_new_output_group();
        assert!(this.last_error.is_none());
        cx.notify();
    });
    vcx.run_until_parked();

    let (out_gid_a, out_gid_b) = app.read_with(&vcx, |this, _| {
        let out_groups: Vec<_> = this
            .state
            .groups
            .iter()
            .filter(|g| g.direction == IoDirection::Output)
            .collect();
        assert_eq!(out_groups.len(), 2);
        (out_groups[0].id, out_groups[1].id)
    });

    // Verify Virtual Outputs header and out groups render below Monitor Out / Input groups,
    // and out groups are not rendered in the Input region.
    assert_eq!(in_gid, GroupId(0));
    assert_eq!(out_gid_a, GroupId(1));
    let in_grp_bounds = vcx.debug_bounds("group-drop-0").unwrap();
    let vo_header_bounds = vcx.debug_bounds("virtual-outputs-header").unwrap();
    let out_grp_a_bounds = vcx.debug_bounds("group-drop-1").unwrap();
    let out_unassigned_bounds = vcx.debug_bounds("output-unassigned-drop-zone").unwrap();
    assert!(
        in_grp_bounds.origin.y < vo_header_bounds.origin.y,
        "input group should be above Virtual Outputs header"
    );
    assert!(
        vo_header_bounds.origin.y < out_grp_a_bounds.origin.y,
        "Virtual Outputs header should be above Out group"
    );
    assert!(
        out_grp_a_bounds.origin.y < out_unassigned_bounds.origin.y,
        "Out group should be above output-unassigned-drop-zone"
    );

    // 2. Inline rename Out group A (reject empty, accept trimmed).
    app.update(&mut vcx, |this, cx| {
        let focus_handle = cx.focus_handle();
        this.inline_rename = Some(InlineRenameState {
            target: SelectionTarget::Group(out_gid_a),
            buffer: "   ".to_string(),
            focus_handle: focus_handle.clone(),
        });
        this.commit_inline_rename();
        assert!(this.last_error.is_some());

        this.inline_rename = Some(InlineRenameState {
            target: SelectionTarget::Group(out_gid_a),
            buffer: "  Stream Mix  ".to_string(),
            focus_handle,
        });
        this.commit_inline_rename();
        assert!(this.last_error.is_none());
        assert_eq!(this.state.group(out_gid_a).unwrap().name, "Stream Mix");
        cx.notify();
    });
    vcx.run_until_parked();

    // 3. Toggle collapse on Out group A and assign bus-1 into collapsed Out group A,
    //    then move bus-1 to Out group B, then unassign back to None.
    app.update(&mut vcx, |this, cx| {
        this.state.toggle_group_collapsed(out_gid_a);
        assert!(this.state.group(out_gid_a).unwrap().collapsed);

        this.assign_channel_group(bus1_cid, Some(out_gid_a));
        assert!(this.last_error.is_none());
        assert_eq!(
            this.state.channel(bus1_cid).unwrap().group_id,
            Some(out_gid_a)
        );
        assert_eq!(
            this.state.group(out_gid_a).unwrap().member_ids,
            vec![bus1_cid]
        );

        // Move to Out group B
        this.assign_channel_group(bus1_cid, Some(out_gid_b));
        assert!(this.last_error.is_none());
        assert!(this.state.group(out_gid_a).unwrap().member_ids.is_empty());
        assert_eq!(
            this.state.group(out_gid_b).unwrap().member_ids,
            vec![bus1_cid]
        );

        // Unassign back to output-unassigned-drop-zone
        this.assign_channel_group(bus1_cid, None);
        assert!(this.last_error.is_none());
        assert_eq!(this.state.channel(bus1_cid).unwrap().group_id, None);
        assert!(this.state.group(out_gid_b).unwrap().member_ids.is_empty());

        // Re-assign bus-1 and bus-2 to Out group A for persistence test
        this.assign_channel_group(bus1_cid, Some(out_gid_a));
        this.assign_channel_group(bus2_cid, Some(out_gid_b));
        cx.notify();
    });
    vcx.run_until_parked();

    // 4. Reject cross-direction assignments (Input -> Out group, Output -> Input group) without altering config.toml.
    let disk_before = fs::read_to_string(&cfg_path).unwrap();
    app.update(&mut vcx, |this, cx| {
        this.assign_channel_group(mic1_cid, Some(out_gid_a));
        assert!(this.last_error.is_some());
        assert_eq!(this.state.channel(mic1_cid).unwrap().group_id, Some(in_gid));

        this.assign_channel_group(bus1_cid, Some(in_gid));
        assert!(this.last_error.is_some());
        assert_eq!(
            this.state.channel(bus1_cid).unwrap().group_id,
            Some(out_gid_a)
        );
        cx.notify();
    });
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), disk_before);

    // 5. Non-structural edits (enabled, gain_db, monitor) use mark_dirty() 5s debounce and flush.
    let saves_before = app.read_with(&vcx, |this, _| this.config_save_count());
    app.update(&mut vcx, |this, cx| {
        this.apply_group_enabled(out_gid_a, false);
        this.apply_group_gain_db(out_gid_a, -6.0);
        this.apply_group_monitor(out_gid_a, true);
        assert!(this.bridge_mut().unwrap().pending_save());
        assert_eq!(this.config_save_count(), saves_before);

        this.backdate_dirty_for_test(Duration::from_secs(6));
        let _ = this.tick_waveform();
        assert!(!this.bridge_mut().unwrap().pending_save());
        assert_eq!(this.config_save_count(), saves_before + 1);
        cx.notify();
    });

    // 6. Restart a fresh VoxidApp and verify Out groups, membership, enabled, gain_db, monitor are restored.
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
        let grp_a = this
            .state
            .groups
            .iter()
            .find(|g| g.name == "Stream Mix")
            .expect("Stream Mix restored");
        assert_eq!(grp_a.direction, IoDirection::Output);
        assert!(!grp_a.enabled);
        assert!((grp_a.gain_db - (-6.0)).abs() < 1e-4);
        assert!(grp_a.monitor);
        assert_eq!(
            this.state.channel(bus1_cid).unwrap().group_id,
            Some(grp_a.id)
        );
    });
}
