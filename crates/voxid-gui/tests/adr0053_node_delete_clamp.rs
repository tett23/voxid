//! Integration tests for ADR 0053 (Intermediate Node Delete Auto-Reconnect,
//! Context Menu Clamp, and Selected Edge Floating Delete Button Removal).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Keystroke, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{
    build_graph_after_node_delete_with_reconnect, clamp_context_menu_position,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0053-{label}-{}-{n}", std::process::id()));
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

fn edge_cfg(from: &str, to: &str, enabled: bool) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled,
    }
}

fn serial_eq_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("mic", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("eq", GraphNodeKind::Equalizer, None, 220.0, 120.0),
            node_cfg("out", GraphNodeKind::Output, Some("out-1"), 400.0, 120.0),
        ],
        edges: vec![edge_cfg("mic", "eq", true), edge_cfg("eq", "out", true)],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[test]
fn adr0053_i1_delete_intermediate_node_reconnects_edges() {
    let graph = serial_eq_config().graph.unwrap();
    let next = build_graph_after_node_delete_with_reconnect(&graph, "eq").unwrap();

    assert!(next.nodes.iter().all(|n| n.id != "eq"));
    assert_eq!(next.nodes.len(), 2);
    assert_eq!(next.edges.len(), 1);
    assert_eq!(next.edges[0].from.node_id, "mic");
    assert_eq!(next.edges[0].to.node_id, "out");
    assert!(next.edges[0].enabled);
}

#[test]
fn adr0053_i1_delete_node_preserves_disabled_edge_state() {
    let mut graph = serial_eq_config().graph.unwrap();
    graph.edges[0].enabled = false;
    graph.edges[1].enabled = true;

    let next = build_graph_after_node_delete_with_reconnect(&graph, "eq").unwrap();
    assert_eq!(next.edges.len(), 1);
    assert_eq!(next.edges[0].from.node_id, "mic");
    assert_eq!(next.edges[0].to.node_id, "out");
    assert!(!next.edges[0].enabled);
}

#[test]
fn adr0053_i1_delete_node_skips_duplicate_and_self_loop_edges() {
    // 1. Existing bypass edge mic -> out must not be duplicated.
    let mut graph = serial_eq_config().graph.unwrap();
    graph.edges.push(edge_cfg("mic", "out", true));

    let next = build_graph_after_node_delete_with_reconnect(&graph, "eq").unwrap();
    assert_eq!(
        next.edges
            .iter()
            .filter(|e| e.from.node_id == "mic" && e.to.node_id == "out")
            .count(),
        1
    );

    // 2. Self-loop candidate (comp -> eq -> comp) must not create comp -> comp.
    let loop_graph = AudioGraphConfig {
        nodes: vec![
            node_cfg("mic", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("comp", GraphNodeKind::Compressor, None, 180.0, 120.0),
            node_cfg("eq", GraphNodeKind::Equalizer, None, 320.0, 120.0),
            node_cfg("out", GraphNodeKind::Output, Some("out-1"), 460.0, 120.0),
        ],
        edges: vec![
            edge_cfg("mic", "comp", true),
            edge_cfg("comp", "eq", true),
            edge_cfg("eq", "comp", true),
            edge_cfg("comp", "out", true),
        ],
        node_groups: Vec::new(),
    };
    let next_loop = build_graph_after_node_delete_with_reconnect(&loop_graph, "eq").unwrap();
    assert!(
        next_loop
            .edges
            .iter()
            .all(|e| e.from.node_id != e.to.node_id),
        "self-loop edge must not be created"
    );

    // 3. Only incoming edge (no outgoing) must not create reconnect edges.
    let dangling_graph = AudioGraphConfig {
        nodes: vec![
            node_cfg("mic", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("eq", GraphNodeKind::Equalizer, None, 220.0, 120.0),
            node_cfg("out", GraphNodeKind::Output, Some("out-1"), 400.0, 120.0),
        ],
        edges: vec![edge_cfg("mic", "eq", true)],
        node_groups: Vec::new(),
    };
    let next_dangling =
        build_graph_after_node_delete_with_reconnect(&dangling_graph, "eq").unwrap();
    assert!(next_dangling.edges.is_empty());

    // 4. Deleting Input or Output node must not reconnect incoming/outgoing edges.
    let io_graph = AudioGraphConfig {
        nodes: vec![
            node_cfg("mic", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("eq", GraphNodeKind::Equalizer, None, 220.0, 120.0),
            node_cfg("out", GraphNodeKind::Output, Some("out-1"), 400.0, 120.0),
        ],
        edges: vec![edge_cfg("mic", "eq", true), edge_cfg("eq", "out", true)],
        node_groups: Vec::new(),
    };
    let next_io = build_graph_after_node_delete_with_reconnect(&io_graph, "mic").unwrap();
    assert!(next_io.nodes.iter().all(|n| n.id != "mic"));
    assert_eq!(next_io.edges.len(), 1);
    assert_eq!(next_io.edges[0].from.node_id, "eq");
}

#[gpui::test]
fn adr0053_i1_delete_node_records_single_undo_step(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i1-undo");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &serial_eq_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.graph_selection = Some(GraphSelectionTarget::GraphNode("eq".to_string()));
            this.delete_selected_graph_target();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().unwrap();
            assert!(graph.nodes.iter().all(|n| n.id != "eq"));
            assert_eq!(graph.edges.len(), 1);
            assert_eq!(graph.edges[0].from.node_id, "mic");
            assert_eq!(graph.edges[0].to.node_id, "out");
            assert!(graph.edges[0].enabled);
            assert_eq!(this.undo_stack.len(), 1);
            assert!(this.redo_stack.is_empty());
            assert!(this.last_error.is_none());
            assert!(this.state.graph_selection.is_none());
        })
        .unwrap();

    // One undo restores eq and both original edges.
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.undo_config());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().unwrap();
            assert!(graph.nodes.iter().any(|n| n.id == "eq"));
            assert_eq!(graph.edges.len(), 2);
            assert!(this.undo_stack.is_empty());
            assert_eq!(this.redo_stack.len(), 1);
        })
        .unwrap();
}

#[test]
fn adr0053_i2_clamp_context_menu_keeps_menu_inside_canvas() {
    // Bottom-right overflow flips to the left/above the pointer while staying inside [4, max].
    let (x1, y1) = clamp_context_menu_position(780.0, 580.0, 800.0, 600.0, 196.0, 140.0);
    assert_eq!((x1, y1), (584.0, 440.0));

    // Negative coordinates
    let (x2, y2) = clamp_context_menu_position(-10.0, -5.0, 800.0, 600.0, 196.0, 140.0);
    assert_eq!((x2, y2), (4.0, 4.0));

    // Tiny canvas smaller than menu
    let (x3, y3) = clamp_context_menu_position(50.0, 50.0, 150.0, 100.0, 196.0, 140.0);
    assert_eq!((x3, y3), (4.0, 4.0));

    // Property check across boundary inputs
    let cases: [(f32, f32, f32, f32, f32, f32); 4] = [
        (0.0, 0.0, 800.0, 600.0, 150.0, 144.0),
        (900.0, 700.0, 800.0, 600.0, 140.0, 44.0),
        (100.0, 100.0, 0.0, 0.0, 150.0, 144.0),
        (120.0, 200.0, 500.0, 400.0, 196.0, 140.0),
    ];
    for &(rx, ry, cw, ch, mw, mh) in &cases {
        let (x, y) = clamp_context_menu_position(rx, ry, cw, ch, mw, mh);
        let max_x = (cw - mw - 4.0).max(4.0);
        let max_y = (ch - mh - 4.0).max(4.0);
        assert!((4.0..=max_x).contains(&x), "x={x} out of [4.0, {max_x}]");
        assert!((4.0..=max_y).contains(&y), "y={y} out of [4.0, {max_y}]");
    }
}

#[gpui::test]
fn adr0053_i3_selected_edge_hides_floating_delete_button(cx: &mut gpui::TestAppContext) {
    // Code inspection: selected-edge-delete-btn must not exist in node_editor.rs.
    let node_editor_src = include_str!("../src/app/views/node_editor/render.rs");
    assert!(
        !node_editor_src.contains("selected-edge-delete-btn"),
        "selected-edge-delete-btn must be removed from node_editor.rs"
    );

    let dir = temp_dir("i3-edge-delete");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &serial_eq_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Select an edge and delete via Delete key.
    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.root_focus.focus(window, cx);
            this.state.graph_selection = Some(GraphSelectionTarget::GraphEdge {
                from: GraphPortRef {
                    node_id: "mic".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "eq".to_string(),
                    port: "in".to_string(),
                },
            });
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let del_key = Keystroke::parse("delete").unwrap();
    vcx.dispatch_keystroke(window.into(), del_key);
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().unwrap();
            assert_eq!(graph.edges.len(), 1);
            assert_eq!(graph.edges[0].from.node_id, "eq");
            assert!(this.state.graph_selection.is_none());
        })
        .unwrap();

    // Select remaining edge and delete via Backspace key.
    window
        .update(&mut vcx, |this, window, cx| {
            this.root_focus.focus(window, cx);
            this.state.graph_selection = Some(GraphSelectionTarget::GraphEdge {
                from: GraphPortRef {
                    node_id: "eq".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out".to_string(),
                    port: "in".to_string(),
                },
            });
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let key = Keystroke::parse("backspace").unwrap();
    vcx.dispatch_keystroke(window.into(), key);
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().unwrap();
            assert!(graph.edges.is_empty());
            assert!(this.state.graph_selection.is_none());
        })
        .unwrap();
}
