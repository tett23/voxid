//! Integration and unit tests for ADR 0101: shared node, group, and edge logic
//! (docs/adr/0101-node-editor-share-node-group-edge-code.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{
    compute_insert_node_on_edge, edge_bezier_geometry_with_width, endpoint_bounds_world,
    hit_test_edge_with_widths, snap_endpoint_position,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0101-{label}-{}-{n}", std::process::id()));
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

fn setup_app(
    cx: &mut gpui::TestAppContext,
    label: &str,
    cfg: VoxidConfig,
) -> (
    gpui::WindowHandle<VoxidApp>,
    VisualTestContext,
    PathBuf,
    PathBuf,
) {
    let dir = temp_dir(label);
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &cfg).unwrap();
    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    (window, vcx, cfg_path, dir)
}

#[test]
fn adr0101_i1_a1_endpoint_bounds_and_insert_on_group_edge() {
    let empty = AudioGraphConfig::default();
    assert!(endpoint_bounds_world(&empty, "missing").is_none());

    let graph = AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 220.0, 186.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 700.0, 120.0),
        ],
        edges: vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "grp-1".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-gain".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 204.0, y: 120.0 },
        }],
    };

    let (nx, ny, nw, nh) = endpoint_bounds_world(&graph, "n-in").expect("node bounds");
    assert_eq!((nx, ny), (40.0, 120.0));
    assert!(nw > 0.0 && nh > 0.0);

    let (gx, gy, gw, gh) = endpoint_bounds_world(&graph, "grp-1").expect("group bounds");
    assert!(gw >= 260.0);
    assert!(gh > 0.0);
    assert!(gx < 220.0 && gy < 186.0);

    let from = GraphPortRef {
        node_id: "grp-1".to_string(),
        port: "out".to_string(),
    };
    let to = GraphPortRef {
        node_id: "n-out".to_string(),
        port: "in".to_string(),
    };
    let plan = compute_insert_node_on_edge(&graph, &from, &to, GraphNodeKind::Equalizer, 1)
        .expect("insert node on group edge should succeed");

    let inserted = plan
        .next_graph
        .nodes
        .iter()
        .find(|n| n.id == plan.new_node_id)
        .expect("inserted node should exist");
    assert!(inserted.position.x > gx && inserted.position.x < 700.0);

    let new_in = GraphPortRef {
        node_id: plan.new_node_id.clone(),
        port: "in".to_string(),
    };
    let new_out = GraphPortRef {
        node_id: plan.new_node_id.clone(),
        port: "out".to_string(),
    };
    assert!(
        plan.next_graph
            .edges
            .iter()
            .any(|e| e.from == from && e.to == new_in)
    );
    assert!(
        plan.next_graph
            .edges
            .iter()
            .any(|e| e.from == new_out && e.to == to)
    );
    assert!(
        !plan
            .next_graph
            .edges
            .iter()
            .any(|e| e.from == from && e.to == to)
    );
}

#[test]
fn adr0101_i2_a2_edge_geometry_shared_between_draw_and_hit_test() {
    let from = (100.0, 80.0);
    let from_width_screen = 260.0;
    let to = (500.0, 140.0);
    let zoom = 1.0;

    let (p0, p1, p2, p3) =
        edge_bezier_geometry_with_width(from, from_width_screen, to, (42.0, 42.0), zoom);
    let mid = (
        0.125 * p0.0 + 0.375 * p1.0 + 0.375 * p2.0 + 0.125 * p3.0,
        0.125 * p0.1 + 0.375 * p1.1 + 0.375 * p2.1 + 0.125 * p3.1,
    );

    let mut rects = BTreeMap::new();
    rects.insert("grp-1".to_string(), (from.0, from.1, from_width_screen));
    rects.insert("n-out".to_string(), (to.0, to.1, 176.0));
    let edge = GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "grp-1".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "n-out".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    };

    let (hit_edge, hit_mid) =
        hit_test_edge_with_widths(mid, std::slice::from_ref(&edge), &rects, zoom)
            .expect("hit test at curve midpoint should match");
    assert_eq!(hit_edge, edge);
    assert!((hit_mid.0 - mid.0).abs() < 1e-4);
    assert!((hit_mid.1 - mid.1).abs() < 1e-4);
}

#[gpui::test]
fn adr0101_i3_a3_shared_port_chip_highlight_and_stop_propagation(cx: &mut gpui::TestAppContext) {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 260.0, 260.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 700.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: Vec::new(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 260.0, y: 100.0 },
        }],
    });
    let cfg = cfg.normalized();

    let (window, mut vcx, _cfg_path, dir) = setup_app(cx, "port-chip", cfg);

    // Click output port of n-in to enter pending wiring mode.
    let out_port_center = vcx
        .debug_bounds("port-out-n-in-out")
        .expect("n-in output port bounds")
        .center();
    vcx.simulate_mouse_down(out_port_center, MouseButton::Left, Modifiers::none());
    window
        .update(&mut vcx, |this, _, _| {
            assert!(
                !this.is_dragging_endpoint(),
                "left mouse down on node output port must stop propagation and not start drag"
            );
        })
        .unwrap();
    vcx.simulate_mouse_up(out_port_center, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            assert_eq!(
                this.node_editor().pending_wire(),
                Some(&GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                })
            );
        })
        .unwrap();

    // Both plain node input port and group input port must be rendered and stop drag propagation.
    let node_in_center = vcx
        .debug_bounds("port-in-n-gain-in")
        .expect("n-gain input port bounds")
        .center();
    let group_in_center = vcx
        .debug_bounds("port-group-in-grp-1")
        .expect("grp-1 input port bounds")
        .center();

    vcx.simulate_mouse_down(group_in_center, MouseButton::Left, Modifiers::none());
    window
        .update(&mut vcx, |this, _, _| {
            assert!(
                !this.is_dragging_endpoint(),
                "left mouse down on group input port must stop propagation and not start drag"
            );
        })
        .unwrap();
    vcx.simulate_mouse_up(group_in_center, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();

    // Wiring to group input port should complete the connection.
    window
        .update(&mut vcx, |this, _, _| {
            let graph = this.current_graph_snapshot().expect("graph");
            assert!(graph.edges.iter().any(|e| {
                e.from.node_id == "n-in" && e.to.node_id == "grp-1" && e.to.port == "in"
            }));
            assert!(this.node_editor().pending_wire().is_none());
        })
        .unwrap();

    // Pressing mouse down on plain node input port also must not start node drag.
    vcx.simulate_mouse_down(node_in_center, MouseButton::Left, Modifiers::none());
    window
        .update(&mut vcx, |this, _, _| {
            assert!(
                !this.is_dragging_endpoint(),
                "left mouse down on node input port must stop propagation and not start drag"
            );
        })
        .unwrap();
    vcx.simulate_mouse_up(node_in_center, MouseButton::Left, Modifiers::none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0101_i4_a4_snap_endpoint_position_clamps_and_aligns_nodes_and_groups() {
    let graph = AudioGraphConfig {
        nodes: vec![
            node_cfg("n-a", GraphNodeKind::GainPan, None, 320.0, 240.0),
            node_cfg("n-b", GraphNodeKind::Equalizer, None, 500.0, 500.0),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: Vec::new(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 120.0, y: 120.0 },
        }],
    };

    // Negative x clamps to 0.0; y=123.0 aligns to grp-1's y=120.0.
    let (snapped, gx, gy) =
        snap_endpoint_position(NodePosition { x: -24.0, y: 123.0 }, Some("n-b"), &graph);
    assert_eq!(snapped, NodePosition { x: 0.0, y: 120.0 });
    assert_eq!(gx, None);
    assert_eq!(gy, Some(120.0));

    // Moving a group aligns to an existing node (320, 240).
    let (grp_snapped, ggx, ggy) =
        snap_endpoint_position(NodePosition { x: 325.0, y: 236.0 }, Some("grp-1"), &graph);
    assert_eq!(grp_snapped, NodePosition { x: 320.0, y: 240.0 });
    assert_eq!(ggx, Some(320.0));
    assert_eq!(ggy, Some(240.0));

    // Far from any node or group -> snaps to 16px grid.
    let (grid_snapped, gx2, gy2) =
        snap_endpoint_position(NodePosition { x: 405.0, y: 411.0 }, Some("n-b"), &graph);
    assert_eq!(grid_snapped, NodePosition { x: 400.0, y: 416.0 });
    assert_eq!(gx2, None);
    assert_eq!(gy2, None);
}
