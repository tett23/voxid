//! Integration tests for ADR 0091 GUI empty group creation, vertical stacking,
//! group IN/OUT port wiring, and Undo/Redo
//! (docs/adr/0091-node-editor-empty-group-button.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::compute_group_bounds;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0091-{label}-{}-{n}", std::process::id()));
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
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 260.0, 320.0),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, 480.0, 320.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 700.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0091_i4_a3_add_empty_group_toolbar_and_wire_ports_with_undo(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("empty-group-wire");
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

    // Group button lives inside the + Add Node palette popover (ADR 0201).
    assert!(vcx.debug_bounds("add-empty-group").is_none());
    let trigger_pos = vcx
        .debug_bounds("add-node-palette-trigger")
        .expect("add-node-palette-trigger must be rendered")
        .center();
    vcx.simulate_click(trigger_pos, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("add-node-group").is_some());
    window
        .update(&mut vcx, |this, _, cx| {
            this.close_all_context_menus();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.node_editor_mut_for_test().clear_selection();
            assert!(this.add_empty_group());
            assert!(this.last_error.is_none());

            let snap = this.current_graph_snapshot().unwrap();
            assert_eq!(snap.node_groups.len(), 1);
            let gid = snap.node_groups[0].id.clone();
            assert!(snap.node_groups[0].node_ids.is_empty());

            // Empty group bounds must return default size (260.0 x 110.0)
            let bounds = compute_group_bounds(&snap.node_groups[0], &snap.nodes).unwrap();
            assert!((bounds.2 - 260.0).abs() < 0.01);
            assert!((bounds.3 - 110.0).abs() < 0.01);

            // Wire n-in.out -> grp.in and grp.out -> n-out.in
            this.node_editor_mut_for_test().start_wire(GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            });
            this.complete_wire_to(GraphPortRef {
                node_id: gid.clone(),
                port: "in".to_string(),
            });
            assert!(this.last_error.is_none());

            this.node_editor_mut_for_test().start_wire(GraphPortRef {
                node_id: gid.clone(),
                port: "out".to_string(),
            });
            this.complete_wire_to(GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            });
            assert!(this.last_error.is_none());

            let wired = this.current_graph_snapshot().unwrap();
            assert_eq!(wired.edges.len(), 2);

            // Undo wires + empty group creation
            assert!(this.undo_config());
            assert!(this.undo_config());
            assert!(this.undo_config());
            assert!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .is_empty()
            );

            // Redo back
            assert!(this.redo_config());
            assert_eq!(this.current_graph_snapshot().unwrap().node_groups.len(), 1);
            cx.notify();
        })
        .unwrap();

    vcx.run_until_parked();
    let gid = window
        .read_with(&vcx, |this, _| {
            this.current_graph_snapshot().unwrap().node_groups[0]
                .id
                .clone()
        })
        .unwrap();
    assert_eq!(gid, "grp-1");
    assert!(vcx.debug_bounds("node-group-frame-grp-1").is_some());
    assert!(vcx.debug_bounds("port-group-in-grp-1").is_some());
    assert!(vcx.debug_bounds("port-group-out-grp-1").is_some());
}

#[gpui::test]
fn adr0091_i4_a3_insert_nodes_into_empty_group_vertical_stack_and_undo(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("vertical-stack");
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

    window
        .update(&mut vcx, |this, _, _cx| {
            assert!(this.add_empty_group());
            let gid = this.current_graph_snapshot().unwrap().node_groups[0]
                .id
                .clone();

            // Add n-gain and n-comp into the group
            assert!(this.add_node_to_group_with_undo(&gid, "n-gain"));
            assert!(this.add_node_to_group_with_undo(&gid, "n-comp"));
            assert!(this.last_error.is_none());

            let snap = this.current_graph_snapshot().unwrap();
            let group = &snap.node_groups[0];
            assert_eq!(group.node_ids.len(), 2);

            let first_node = snap
                .nodes
                .iter()
                .find(|n| n.id == group.node_ids[0])
                .unwrap();
            let second_node = snap
                .nodes
                .iter()
                .find(|n| n.id == group.node_ids[1])
                .unwrap();
            // Vertical stack: same X, second node below first node
            assert!((first_node.position.x - second_node.position.x).abs() < 0.01);
            assert!(second_node.position.y > first_node.position.y);
            assert!((first_node.position.x - (group.position.x + 18.0)).abs() < 0.01);

            // Delete selected empty/non-empty group via delete_selected_graph_target
            this.node_editor_mut_for_test().select_group(&gid);
            this.state.graph_selection = None;
            this.delete_selected_graph_target();
            assert!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .is_empty()
            );

            // Undo delete restores group
            assert!(this.undo_config());
            assert_eq!(this.current_graph_snapshot().unwrap().node_groups.len(), 1);
        })
        .unwrap();
}

#[gpui::test]
fn adr0091_a3_rewire_rejects_multi_input_member_edges_and_sets_last_error(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("rewire-reject");
    let cfg_path = dir.join("config.toml");
    let mut cfg = base_config();
    cfg.inputs.push(InputDevice::new("in-2", "Mic 2"));
    let g = cfg.graph.as_mut().unwrap();
    g.nodes.push(node_cfg(
        "n-in-2",
        GraphNodeKind::Input,
        Some("in-2"),
        40.0,
        240.0,
    ));
    // Two separate external inputs into two different nodes selected for grouping
    g.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "n-in".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-gain".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    g.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "n-in-2".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-comp".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    vfs::save_config(&cfg_path, &cfg.normalized()).unwrap();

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

    window
        .update(&mut vcx, |this, _, _cx| {
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("n-gain");
            this.node_editor_mut_for_test().toggle_node("n-comp");
            assert!(!this.create_node_group_from_selection(Some("Invalid")));
            assert!(this.last_error.is_some());
            assert!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .is_empty()
            );
        })
        .unwrap();
}
