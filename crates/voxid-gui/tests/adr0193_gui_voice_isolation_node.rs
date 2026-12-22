//! Integration tests for root ADR 0193 GUI integration (`VoiceIsolation` node editor & inspector).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoiceIsolationPreset, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{
    INSERTABLE_EDGE_NODE_KINDS, build_graph_after_node_delete_with_reconnect, clamp_dsp_node_param,
    dsp_node_param_range, dsp_node_param_summary, dsp_node_param_summary_for_graph,
    dsp_param_slider_step,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0193-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("sys-1", "System Audio"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-sys".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("sys-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 200.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 460.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        node_groups: Vec::new(),
        edges: vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }],
    });
    cfg.normalized()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug selector: {selector}"));
    vcx.simulate_mouse_move(bounds.center(), None, Modifiers::default());
    vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0193_a6_gui_voice_isolation_node_and_presets(cx: &mut gpui::TestAppContext) {
    // 1. Edge-insertable list contains VoiceIsolation (length 11).
    assert_eq!(INSERTABLE_EDGE_NODE_KINDS.len(), 11);
    assert!(INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::VoiceIsolation));

    // 2. Ranges, steps, and clamping for all 5 continuous parameters.
    let specs = [
        ("ns_strength", 0.0, 1.0, 0.01),
        ("aec_strength", 0.0, 1.0, 0.01),
        ("aec_delay_ms", 0.0, 200.0, 1.0),
        ("residual_echo_suppression", 0.0, 1.0, 0.01),
        ("voice_gate_threshold_db", -90.0, -20.0, 1.0),
    ];
    for (key, min, max, step) in specs {
        assert_eq!(
            dsp_node_param_range(GraphNodeKind::VoiceIsolation, key),
            (min, max)
        );
        assert_eq!(
            dsp_param_slider_step(GraphNodeKind::VoiceIsolation, key),
            step
        );
        assert_eq!(
            clamp_dsp_node_param(GraphNodeKind::VoiceIsolation, key, min - 50.0),
            min
        );
        assert_eq!(
            clamp_dsp_node_param(GraphNodeKind::VoiceIsolation, key, max + 50.0),
            max
        );
        assert_eq!(
            clamp_dsp_node_param(GraphNodeKind::VoiceIsolation, key, f64::NAN),
            0.0_f64.clamp(min, max)
        );
    }

    // 3. Delete reconnect must reconnect ONLY `in`, never `ref_in`.
    let mut graph_with_vi = base_config().graph.unwrap();
    let vi_node = GraphNodeConfig {
        id: "n-vi".to_string(),
        kind: GraphNodeKind::VoiceIsolation,
        label: Some("Voice Isolation 1".to_string()),
        device_id: None,
        enabled: true,
        bypass: false,
        position: NodePosition { x: 240.0, y: 120.0 },
        params: VoiceIsolationPreset::Standard.to_params_map(0.0),
    };
    graph_with_vi.nodes.push(vi_node.clone());
    graph_with_vi.edges = vec![
        GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-vi".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        },
        GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-sys".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-vi".to_string(),
                port: "ref_in".to_string(),
            },
            enabled: true,
        },
        GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-vi".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        },
    ];
    assert_eq!(
        dsp_node_param_summary(&vi_node).as_deref(),
        Some("Std NS85% 10ms")
    );
    assert_eq!(
        dsp_node_param_summary_for_graph(&vi_node, &graph_with_vi).as_deref(),
        Some("Std NS85% AEC85% 10ms")
    );

    let reconnected = build_graph_after_node_delete_with_reconnect(&graph_with_vi, "n-vi").unwrap();
    assert!(
        reconnected
            .edges
            .iter()
            .any(|e| e.from.node_id == "n-in" && e.to.node_id == "n-out"),
        "expected main mic `in` edge to reconnect"
    );
    assert!(
        !reconnected
            .edges
            .iter()
            .any(|e| e.from.node_id == "n-sys" && e.to.node_id == "n-out"),
        "ref_in edge must NOT reconnect on VoiceIsolation delete"
    );

    // 4. GPUI VisualTestContext: add node via toolbar, inspect controls, ref_in chip, presets & undo.
    let dir = temp_dir("a6-vi-ui");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.state.right_pane_collapsed = false;
            app.layout_mut_for_test()
                .edit_for_test(|c| c.show_eq_panel = false);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "add-node-palette-trigger");
    click_selector(&mut vcx, "add-node-voice-isolation");

    let vi_id = window
        .read_with(&vcx, |app, _| {
            let g = app.current_graph_snapshot().unwrap();
            let node = g
                .nodes
                .iter()
                .find(|n| n.kind == GraphNodeKind::VoiceIsolation)
                .expect("VoiceIsolation node should be added");
            assert_eq!(
                node.params.get("preset").and_then(toml::Value::as_str),
                Some("standard")
            );
            assert_eq!(
                app.state.graph_selection,
                Some(GraphSelectionTarget::GraphNode(node.id.clone()))
            );
            node.id.clone()
        })
        .unwrap();

    // Verify `ref_in` port chip renders on canvas.
    let ref_port_selector: &'static str =
        Box::leak(format!("port-in-{vi_id}-ref_in").into_boxed_str());
    assert!(
        vcx.debug_bounds(ref_port_selector).is_some(),
        "missing ref_in port chip selector {ref_port_selector}"
    );

    // Check inspector selectors (prefixed by `insp-` or empty `""` for inline inspector).
    let probe_inline: &'static str =
        Box::leak(format!("inline-vi-preset-{vi_id}-aggressive").into_boxed_str());
    let (prefix, preset_aggr_sel): (&'static str, &'static str) =
        if vcx.debug_bounds(probe_inline).is_some() {
            ("inline-", probe_inline)
        } else {
            let probe_insp: &'static str =
                Box::leak(format!("insp-vi-preset-{vi_id}-aggressive").into_boxed_str());
            ("insp-", probe_insp)
        };
    let ns_sel: &'static str = Box::leak(format!("{prefix}vi-ns-enabled-{vi_id}").into_boxed_str());
    let aec_sel: &'static str =
        Box::leak(format!("{prefix}vi-aec-enabled-{vi_id}").into_boxed_str());
    let hint_sel: &'static str = Box::leak(format!("{prefix}vi-ref-hint-{vi_id}").into_boxed_str());
    let lat_sel: &'static str = Box::leak(format!("{prefix}vi-latency-{vi_id}").into_boxed_str());
    assert!(vcx.debug_bounds(ns_sel).is_some(), "missing {ns_sel}");
    assert!(vcx.debug_bounds(aec_sel).is_some(), "missing {aec_sel}");
    assert!(vcx.debug_bounds(hint_sel).is_some(), "missing {hint_sel}");
    assert!(vcx.debug_bounds(lat_sel).is_some(), "missing {lat_sel}");

    // Click Aggressive preset -> updates all params atomically as ONE Undo step.
    click_selector(&mut vcx, preset_aggr_sel);
    window
        .read_with(&vcx, |app, _| {
            let g = app.current_graph_snapshot().unwrap();
            let node = g.nodes.iter().find(|n| n.id == vi_id).unwrap();
            assert_eq!(
                node.params.get("preset").and_then(toml::Value::as_str),
                Some("aggressive")
            );
            assert_eq!(
                node.params
                    .get("ns_strength")
                    .and_then(toml::Value::as_float),
                Some(1.0)
            );
            assert_eq!(
                node.params
                    .get("residual_echo_suppression")
                    .and_then(toml::Value::as_float),
                Some(0.95)
            );
        })
        .unwrap();

    // Single undo restores Standard preset atomically.
    window
        .update(&mut vcx, |app, _window, cx| {
            assert!(app.undo_config());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    window
        .read_with(&vcx, |app, _| {
            let g = app.current_graph_snapshot().unwrap();
            let node = g.nodes.iter().find(|n| n.id == vi_id).unwrap();
            assert_eq!(
                node.params.get("preset").and_then(toml::Value::as_str),
                Some("standard")
            );
            assert_eq!(
                node.params
                    .get("ns_strength")
                    .and_then(toml::Value::as_float),
                Some(0.85)
            );
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
