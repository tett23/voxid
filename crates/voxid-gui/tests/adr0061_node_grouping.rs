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
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("n-split");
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
            assert!(this.undo_stack.is_empty());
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
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("n-comp");
            this.node_editor_mut_for_test().toggle_node("n-lim");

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
            assert!(this.undo_config());
            assert_eq!(
                this.current_graph_snapshot().unwrap().node_groups[0].name,
                "Dynamics"
            );
            assert!(this.undo_config());
            assert!(!this.current_graph_snapshot().unwrap().node_groups[0].bypass);
            assert!(this.undo_config());
            assert!(this.current_graph_snapshot().unwrap().node_groups[0].enabled);
            assert!(this.undo_config());
            assert!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .is_empty()
            );

            // Redo create
            assert!(this.redo_config());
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
            assert!(this.undo_config());
            assert_eq!(this.current_graph_snapshot().unwrap().node_groups.len(), 1);
        })
        .unwrap();
}

#[gpui::test]
fn adr0155_i2_a2_node_group_toggle_dispatches_lightweight_command_without_swap(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i2-a2-grp");
    let cfg_path = dir.join("config.toml");
    let mut cfg = sample_config();
    // Mark an unrelated node (`n-lim`) as disabled & bypassed before creating/toggling the group.
    if let Some(graph) = cfg.graph.as_mut()
        && let Some(lim) = graph.nodes.iter_mut().find(|n| n.id == "n-lim")
    {
        lim.enabled = false;
        lim.bypass = true;
    }
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _cx| {
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("n-comp");
            assert!(
                this.create_node_group_from_selection(Some("Dynamics")),
                "create_node_group_from_selection failed: {:?}",
                this.last_error
            );
            let gid = this.current_graph_snapshot().unwrap().node_groups[0]
                .id
                .clone();

            let swaps_before = this
                .bridge()
                .as_ref()
                .expect("bridge")
                .structural_graph_swap_count();

            // Toggle group enabled OFF -> ON and bypass ON -> OFF without triggering SwapCompiledGraph.
            assert!(this.set_node_group_enabled_with_undo(&gid, false));
            assert!(!this.current_graph_snapshot().unwrap().node_groups[0].enabled);
            assert!(this.set_node_group_bypass_with_undo(&gid, true));
            assert!(this.current_graph_snapshot().unwrap().node_groups[0].bypass);

            let swaps_after = this
                .bridge()
                .as_ref()
                .expect("bridge")
                .structural_graph_swap_count();
            assert_eq!(
                swaps_after, swaps_before,
                "node group ON/OFF/BYP must not trigger SwapCompiledGraph (set_graph)"
            );

            // Unrelated node's disabled/bypassed state must be preserved in both GUI snapshot and engine runtime.
            let snap = this.current_graph_snapshot().unwrap();
            let lim = snap.nodes.iter().find(|n| n.id == "n-lim").unwrap();
            assert!(!lim.enabled);
            assert!(lim.bypass);
            let rt_cfg = this
                .bridge()
                .as_ref()
                .expect("bridge")
                .runtime_config_for_test()
                .expect("in-process runtime config");
            let rt_graph = rt_cfg.graph.as_ref().unwrap();
            let rt_lim = rt_graph.nodes.iter().find(|n| n.id == "n-lim").unwrap();
            assert!(!rt_lim.enabled);
            assert!(rt_lim.bypass);
            assert!(!rt_graph.node_groups[0].enabled);
            assert!(rt_graph.node_groups[0].bypass);

            // Verify actual audio processing preserves compiled_graph and reflects group enabled/bypass.
            let mut audio_cfg = rt_cfg.clone();
            if let Some(ref mut g) = audio_cfg.graph {
                if let Some(n) = g.nodes.iter_mut().find(|n| n.id == "n-lim") {
                    n.enabled = true;
                    n.bypass = true;
                }
                g.node_groups[0].enabled = true;
                g.node_groups[0].bypass = false;
            }
            let mut rt = voxid::engine::AudioEngineRuntime::new_in_process(
                audio_cfg,
                voxid::engine::RuntimeMode::AttachedClient,
            )
            .unwrap();
            let grp_idx = rt.graph_node_group_index(&gid).unwrap();
            let in_block = [[0.25_f32, 0.25_f32]; 64];
            let mut out_block = [[0.0_f32, 0.0_f32]; 64];
            let mut mon_block = [[0.0_f32, 0.0_f32]; 64];
            rt.process_block(&[&in_block], &mut [&mut out_block], &mut mon_block, 64);
            assert!(out_block.iter().any(|f| f[0].abs() > 1e-4));

            let expected_dry = 0.25_f32;
            rt.send_command(voxid::engine::EngineCommand::SetNodeGroupEnabled {
                group_index: grp_idx,
                enabled: false,
            })
            .unwrap();
            for _ in 0..16 {
                rt.process_block(&[&in_block], &mut [&mut out_block], &mut mon_block, 64);
            }
            assert!(
                out_block.iter().any(|f| (f[0] - expected_dry).abs() < 1e-4),
                "disabled node group must pass dry signal through without rebuilding compiled_graph, got {:?}",
                &out_block[..4]
            );

            rt.send_command(voxid::engine::EngineCommand::SetNodeGroupEnabled {
                group_index: grp_idx,
                enabled: true,
            })
            .unwrap();
            rt.send_command(voxid::engine::EngineCommand::SetNodeGroupBypass {
                group_index: grp_idx,
                bypass: true,
            })
            .unwrap();
            for _ in 0..16 {
                rt.process_block(&[&in_block], &mut [&mut out_block], &mut mon_block, 64);
            }
            assert!(
                out_block.iter().any(|f| (f[0] - expected_dry).abs() < 1e-4),
                "bypassed node group must pass input audio through"
            );

            // Undo/Redo restores group states.
            assert!(this.undo_config());
            assert!(!this.current_graph_snapshot().unwrap().node_groups[0].bypass);
            assert!(this.undo_config());
            assert!(this.current_graph_snapshot().unwrap().node_groups[0].enabled);
            assert!(this.redo_config());
            assert!(!this.current_graph_snapshot().unwrap().node_groups[0].enabled);
        })
        .unwrap();
}
