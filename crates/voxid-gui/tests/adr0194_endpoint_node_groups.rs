//! Integration tests for root ADR 0194 GUI unidirectional endpoint group ports,
//! empty-group specialization, incompatible drop rollback, and Auto Align columns.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::apply_auto_align_layout;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0194-{label}-{}-{n}", std::process::id()));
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

fn edge_cfg(from_id: &str, from_port: &str, to_id: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_id.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_id.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("in-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.outputs.push(OutputDevice::new("out-2", "Monitor"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("in-1", GraphNodeKind::Input, Some("in-1"), 40.0, 100.0),
            node_cfg("in-2", GraphNodeKind::Input, Some("in-2"), 40.0, 220.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 320.0, 120.0),
            node_cfg("out-1", GraphNodeKind::Output, Some("out-1"), 620.0, 100.0),
            node_cfg("out-2", GraphNodeKind::Output, Some("out-2"), 620.0, 220.0),
        ],
        edges: vec![
            edge_cfg("in-1", "out", "n-gain", "in"),
            edge_cfg("in-2", "out", "n-gain", "in"),
            edge_cfg("n-gain", "out", "out-1", "in"),
            edge_cfg("n-gain", "out", "out-2", "in"),
        ],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0194_i6_a3_renders_unidirectional_group_ports_and_rejects_incompatible_drop(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("endpoint-ports");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;

            // Create InputEndpoint group from selection (in-1, in-2)
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("in-1");
            this.node_editor_mut_for_test().toggle_node("in-2");
            assert!(this.create_node_group_from_selection(Some("Inputs")));
            assert!(this.last_error.is_none());

            // Create OutputEndpoint group from selection (out-1, out-2)
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("out-1");
            this.node_editor_mut_for_test().toggle_node("out-2");
            assert!(this.create_node_group_from_selection(Some("Outputs")));
            assert!(this.last_error.is_none());

            // Reject mixing GainPan into InputEndpoint group
            assert!(!this.add_node_to_group_with_undo("grp-1", "n-gain"));
            assert!(this.last_error.is_some());
            this.last_error = None;

            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // InputEndpoint renders only out port
    assert!(vcx.debug_bounds("port-group-in-grp-1").is_none());
    assert!(vcx.debug_bounds("port-group-out-grp-1").is_some());
    // OutputEndpoint renders only in port
    assert!(vcx.debug_bounds("port-group-in-out-grp-1").is_some());
    assert!(vcx.debug_bounds("port-group-out-out-grp-1").is_none());

    // Empty group specializes into InputEndpoint when an Input is added
    let dir2 = temp_dir("specialize-empty");
    let cfg_path2 = dir2.join("config.toml");
    let mut cfg2 = base_config();
    cfg2.graph.as_mut().unwrap().edges.clear();
    cfg2.graph
        .as_mut()
        .unwrap()
        .node_groups
        .push(NodeGroupConfig {
            id: "grp-empty".to_string(),
            name: "Empty".to_string(),
            node_ids: Vec::new(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 200.0, y: 200.0 },
        });
    vfs::save_config(&cfg_path2, &cfg2).unwrap();

    let window2 = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path2, dir2)
    });
    let mut vcx2 = VisualTestContext::from_window(window2.into(), cx);
    window2
        .update(&mut vcx2, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx2.run_until_parked();
    assert!(vcx2.debug_bounds("port-group-in-grp-empty").is_some());
    assert!(vcx2.debug_bounds("port-group-out-grp-empty").is_some());

    window2
        .update(&mut vcx2, |this, _, cx| {
            assert!(this.add_node_to_group_with_undo("grp-empty", "in-1"));
            assert!(this.last_error.is_none());
            cx.notify();
        })
        .unwrap();
    vcx2.run_until_parked();
    assert!(vcx2.debug_bounds("port-group-in-grp-empty").is_none());
    assert!(vcx2.debug_bounds("port-group-out-grp-empty").is_some());
}

#[test]
fn adr0194_i6_a3_auto_align_places_endpoint_groups_in_outer_columns() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            node_cfg("in-1", GraphNodeKind::Input, Some("in-1"), 400.0, 300.0),
            node_cfg("in-2", GraphNodeKind::Input, Some("in-2"), 420.0, 360.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 100.0, 100.0),
            node_cfg("out-1", GraphNodeKind::Output, Some("out-1"), 50.0, 200.0),
            node_cfg("out-2", GraphNodeKind::Output, Some("out-2"), 50.0, 260.0),
        ],
        edges: vec![
            edge_cfg("g-in", "out", "g-mid", "in"),
            edge_cfg("g-mid", "out", "g-out", "in"),
        ],
        node_groups: vec![
            NodeGroupConfig {
                id: "g-in".to_string(),
                name: "Inputs".to_string(),
                node_ids: vec!["in-1".to_string(), "in-2".to_string()],
                enabled: true,
                bypass: false,
                position: NodePosition { x: 400.0, y: 200.0 },
            },
            NodeGroupConfig {
                id: "g-mid".to_string(),
                name: "FX".to_string(),
                node_ids: vec!["n-gain".to_string()],
                enabled: true,
                bypass: false,
                position: NodePosition { x: 100.0, y: 100.0 },
            },
            NodeGroupConfig {
                id: "g-out".to_string(),
                name: "Outputs".to_string(),
                node_ids: vec!["out-1".to_string(), "out-2".to_string()],
                enabled: true,
                bypass: false,
                position: NodePosition { x: 20.0, y: 100.0 },
            },
        ],
    };

    assert!(apply_auto_align_layout(&mut graph));

    let g_in = graph.node_groups.iter().find(|g| g.id == "g-in").unwrap();
    let g_mid = graph.node_groups.iter().find(|g| g.id == "g-mid").unwrap();
    let g_out = graph.node_groups.iter().find(|g| g.id == "g-out").unwrap();

    assert!(
        g_in.position.x < g_mid.position.x,
        "InputEndpoint ({}) must be left of Series ({})",
        g_in.position.x,
        g_mid.position.x
    );
    assert!(
        g_mid.position.x < g_out.position.x,
        "Series ({}) must be left of OutputEndpoint ({})",
        g_mid.position.x,
        g_out.position.x
    );
}
