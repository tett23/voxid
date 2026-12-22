//! Integration tests for ADR 0092 hiding stacked member node IN/OUT ports
//! inside groups while keeping group frame IN/OUT ports and restoring member
//! ports on ungroup (docs/adr/0092-hide-stacked-node-ports-in-group.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{
    is_node_in_any_group, node_card_height, node_card_height_for_group_state,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0092-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 260.0, 120.0),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, 260.0, 260.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 520.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0092_i1_i2_i3_group_hides_member_ports_and_restores_on_remove_and_ungroup(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("ports-hide-restore");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Before grouping: all nodes render their own IN/OUT ports.
    assert!(vcx.debug_bounds("port-out-n-in-out").is_some());
    assert!(vcx.debug_bounds("port-in-n-gain-in").is_some());
    assert!(vcx.debug_bounds("port-out-n-gain-out").is_some());
    assert!(vcx.debug_bounds("port-in-n-comp-in").is_some());
    assert!(vcx.debug_bounds("port-out-n-comp-out").is_some());
    assert!(vcx.debug_bounds("port-in-n-out-in").is_some());

    // Start pending wire from n-gain.out, then add n-gain and n-comp to a group:
    // pending_wire_from must be cleared when n-gain enters a group.
    window
        .update(&mut vcx, |this, _, cx| {
            this.node_editor_mut_for_test().start_wire(GraphPortRef {
                node_id: "n-gain".to_string(),
                port: "out".to_string(),
            });
            assert!(this.add_empty_group());
            let gid = this.current_graph_snapshot().unwrap().node_groups[0]
                .id
                .clone();
            assert!(this.add_node_to_group_with_undo(&gid, "n-gain"));
            assert!(this.node_editor().pending_wire().is_none());
            assert!(this.add_node_to_group_with_undo(&gid, "n-comp"));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Inside group: member ports are hidden, group frame ports and ungrouped ports remain visible.
    assert!(vcx.debug_bounds("port-in-n-gain-in").is_none());
    assert!(vcx.debug_bounds("port-out-n-gain-out").is_none());
    assert!(vcx.debug_bounds("port-in-n-comp-in").is_none());
    assert!(vcx.debug_bounds("port-out-n-comp-out").is_none());
    assert!(vcx.debug_bounds("port-group-in-grp-1").is_some());
    assert!(vcx.debug_bounds("port-group-out-grp-1").is_some());
    assert!(vcx.debug_bounds("port-out-n-in-out").is_some());
    assert!(vcx.debug_bounds("port-in-n-out-in").is_some());

    // Remove n-gain from group: n-gain ports reappear, n-comp ports stay hidden, group ports stay visible.
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.remove_node_from_group_with_undo("grp-1", "n-gain"));
            let snap = this.current_graph_snapshot().unwrap();
            assert!(!is_node_in_any_group("n-gain", &snap.node_groups));
            assert!(is_node_in_any_group("n-comp", &snap.node_groups));
            let gain = snap.nodes.iter().find(|n| n.id == "n-gain").unwrap();
            let comp = snap.nodes.iter().find(|n| n.id == "n-comp").unwrap();
            assert_eq!(
                node_card_height_for_group_state(gain, false),
                node_card_height(gain)
            );
            assert!(node_card_height_for_group_state(comp, true) < node_card_height(comp));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("port-in-n-gain-in").is_some());
    assert!(vcx.debug_bounds("port-out-n-gain-out").is_some());
    assert!(vcx.debug_bounds("port-in-n-comp-in").is_none());
    assert!(vcx.debug_bounds("port-out-n-comp-out").is_none());
    assert!(vcx.debug_bounds("port-group-in-grp-1").is_some());
    assert!(vcx.debug_bounds("port-group-out-grp-1").is_some());

    // Ungroup: n-comp ports also reappear.
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.ungroup_node_group_with_undo("grp-1"));
            let snap = this.current_graph_snapshot().unwrap();
            assert!(!is_node_in_any_group("n-comp", &snap.node_groups));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("port-in-n-comp-in").is_some());
    assert!(vcx.debug_bounds("port-out-n-comp-out").is_some());
}
