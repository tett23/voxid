//! Integration tests for ADR 0061 GUI node grouping, arity error notification,
//! and Undo/Redo (docs/adr/0061-node-editor-node-grouping-and-arity.md).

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
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::compute_group_bounds;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0061-{label}-{}-{n}", std::process::id()));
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

fn edge_cfg(from: &str, to: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 100.0),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, 260.0, 100.0),
            node_cfg("n-lim", GraphNodeKind::Limiter, None, 480.0, 100.0),
            node_cfg("n-split", GraphNodeKind::Splitter, None, 260.0, 260.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 700.0, 100.0),
        ],
        edges: vec![
            edge_cfg("n-in", "n-comp"),
            edge_cfg("n-comp", "n-lim"),
            edge_cfg("n-lim", "n-out"),
        ],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0061_i3_create_group_arity_error_sets_last_error_without_modifying_graph(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i3-arity-err");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _cx| {
            this.selected_graph_nodes.clear();
            this.selected_graph_nodes.insert("n-split".to_string());
            let ok = this.create_node_group_from_selection(Some("Bad Group"));
            assert!(!ok, "grouping Splitter must fail validation");
            assert!(
                this.last_error.is_some(),
                "last_error must be populated on arity violation"
            );
            let snap = this.current_graph_snapshot().unwrap();
            assert!(
                snap.node_groups.is_empty(),
                "failed group creation must leave graph unchanged"
            );
            assert!(this.graph_undo_stack.is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn adr0061_i3_a3_group_lifecycle_toggle_and_undo_redo(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i3-a3-lifecycle");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _cx| {
            this.selected_graph_nodes.clear();
            this.selected_graph_nodes.insert("n-comp".to_string());
            this.selected_graph_nodes.insert("n-lim".to_string());

            assert!(this.create_node_group_from_selection(Some("Dynamics")));
            assert!(this.last_error.is_none());

            let snap = this.current_graph_snapshot().unwrap();
            assert_eq!(snap.node_groups.len(), 1);
            let gid = snap.node_groups[0].id.clone();
            assert_eq!(snap.node_groups[0].name, "Dynamics");
            assert!(snap.node_groups[0].enabled);
            assert!(!snap.node_groups[0].bypass);

            // Bounds check (vertical stack width = NODE_WIDTH + 36.0 = 212.0)
            let bounds = compute_group_bounds(&snap.node_groups[0], &snap.nodes).unwrap();
            assert!(bounds.0 < 260.0 && bounds.1 < 100.0);
            assert!(bounds.2 >= 211.0 && bounds.3 > 120.0);

            // Toggle ON/OFF and BYP, then rename
            assert!(this.set_node_group_enabled_with_undo(&gid, false));
            assert!(!this.current_graph_snapshot().unwrap().node_groups[0].enabled);

            assert!(this.set_node_group_bypass_with_undo(&gid, true));
            assert!(this.current_graph_snapshot().unwrap().node_groups[0].bypass);

            assert!(this.rename_node_group_with_undo(&gid, "Mic Dynamics"));
            assert_eq!(
                this.current_graph_snapshot().unwrap().node_groups[0].name,
                "Mic Dynamics"
            );

            // Undo rename -> bypass -> enabled -> create
            assert!(this.undo_graph());
            assert_eq!(
                this.current_graph_snapshot().unwrap().node_groups[0].name,
                "Dynamics"
            );
            assert!(this.undo_graph());
            assert!(!this.current_graph_snapshot().unwrap().node_groups[0].bypass);
            assert!(this.undo_graph());
            assert!(this.current_graph_snapshot().unwrap().node_groups[0].enabled);
            assert!(this.undo_graph());
            assert!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .is_empty()
            );

            // Redo create
            assert!(this.redo_graph());
            assert_eq!(this.current_graph_snapshot().unwrap().node_groups.len(), 1);

            // Remove members one by one; removing last member retains empty group under ADR 0091
            assert!(this.remove_node_from_group_with_undo(&gid, "n-comp"));
            assert_eq!(
                this.current_graph_snapshot().unwrap().node_groups[0].node_ids,
                vec!["n-lim"]
            );
            assert!(this.remove_node_from_group_with_undo(&gid, "n-lim"));
            let after_last = this.current_graph_snapshot().unwrap();
            assert_eq!(after_last.node_groups.len(), 1);
            assert!(after_last.node_groups[0].node_ids.is_empty());

            // Explicit ungroup deletes the empty group, and undo restores it
            assert!(this.ungroup_node_group_with_undo(&gid));
            assert!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .is_empty()
            );

            // Undo ungroup restores empty group
            assert!(this.undo_graph());
            assert_eq!(this.current_graph_snapshot().unwrap().node_groups.len(), 1);
        })
        .unwrap();
}
