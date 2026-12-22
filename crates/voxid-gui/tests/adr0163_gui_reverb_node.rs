//! Integration tests for ADR 0163 GUI integration (Reverb node toolbar, summary, sliders, drag undo).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext, point};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{
    INSERTABLE_EDGE_NODE_KINDS, clamp_dsp_node_param, dsp_node_param_range, dsp_node_param_summary,
    dsp_param_slider_step,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0163-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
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
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 420.0, y: 80.0 },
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
fn adr0163_a4_gui_reverb_toolbar_summary_slider_clamp_and_drag_undo(cx: &mut gpui::TestAppContext) {
    // 1. Edge-insertable list
    assert_eq!(INSERTABLE_EDGE_NODE_KINDS.len(), 11);
    assert!(INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::Reverb));

    // 2. Ranges, steps, and clamping for all 6 parameters
    let specs = [
        ("room_size", 0.0, 1.0, 0.01),
        ("damping", 0.0, 1.0, 0.01),
        ("pre_delay_ms", 0.0, 200.0, 1.0),
        ("low_cut_hz", 20.0, 500.0, 5.0),
        ("stereo_width", 0.0, 1.0, 0.01),
        ("mix_pct", 0.0, 100.0, 1.0),
    ];
    for (key, min, max, step) in specs {
        assert_eq!(dsp_node_param_range(GraphNodeKind::Reverb, key), (min, max));
        assert_eq!(dsp_param_slider_step(GraphNodeKind::Reverb, key), step);
        assert_eq!(
            clamp_dsp_node_param(GraphNodeKind::Reverb, key, min - 10.0),
            min
        );
        assert_eq!(
            clamp_dsp_node_param(GraphNodeKind::Reverb, key, max + 10.0),
            max
        );
        assert_eq!(
            clamp_dsp_node_param(GraphNodeKind::Reverb, key, f64::NAN),
            0.0_f64.clamp(min, max)
        );
    }

    // 3. GPUI VisualTestContext integration
    let dir = temp_dir("a4-reverb-ui");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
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

    // Click + Reverb button
    click_selector(&mut vcx, "add-node-palette-trigger");
    click_selector(&mut vcx, "add-node-reverb");

    let node_id = window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let rev = graph
                .nodes
                .iter()
                .find(|n| n.kind == GraphNodeKind::Reverb)
                .expect("Reverb node added");
            assert_eq!(
                app.state.graph_selection,
                Some(GraphSelectionTarget::GraphNode(rev.id.clone()))
            );
            assert_eq!(dsp_node_param_summary(rev).as_deref(), Some("R50% M25%"));
            rev.id.clone()
        })
        .unwrap();

    // Verify all 6 sliders exist in the single canonical inline inspector (ADR 0201)
    for sel in [
        "inline-dsp-room_size-slider",
        "inline-dsp-damping-slider",
        "inline-dsp-pre_delay_ms-slider",
        "inline-dsp-low_cut_hz-slider",
        "inline-dsp-stereo_width-slider",
        "inline-dsp-mix_pct-slider",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "missing inspector slider debug selector: {sel}"
        );
    }

    // Drag room_size slider via real pointer events -> single Undo entry
    let undo_before = window
        .read_with(&vcx, |app, _| app.undo_stack.len())
        .unwrap();
    let slider_bounds = vcx
        .debug_bounds("inline-dsp-room_size-slider")
        .expect("inline-dsp-room_size-slider bounds");
    let start_pt = point(
        slider_bounds.origin.x + slider_bounds.size.width * 0.50,
        slider_bounds.center().y,
    );
    let mid_pt = point(
        slider_bounds.origin.x + slider_bounds.size.width * 0.65,
        slider_bounds.center().y,
    );
    let end_pt = point(
        slider_bounds.origin.x + slider_bounds.size.width * 0.80,
        slider_bounds.center().y,
    );
    vcx.simulate_mouse_move(start_pt, None, Modifiers::default());
    vcx.simulate_mouse_down(start_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(mid_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(end_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(end_pt, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            let graph = app.current_graph_snapshot().unwrap();
            let rev = graph.nodes.iter().find(|n| n.id == node_id).unwrap();
            let dragged = rev.params["room_size"].as_float().unwrap();
            assert!(
                (dragged - 0.8).abs() <= 0.05,
                "expected dragged room_size near 0.8, got {dragged}"
            );
            let expected_badge = format!("R{:.0}% M25%", dragged * 100.0);
            assert_eq!(
                dsp_node_param_summary(rev).as_deref(),
                Some(expected_badge.as_str())
            );
            assert_eq!(
                app.undo_stack.len(),
                undo_before + 1,
                "expected single Undo entry for entire slider drag"
            );

            assert!(app.undo_config());
            let graph_after = app.current_graph_snapshot().unwrap();
            let rev_after = graph_after.nodes.iter().find(|n| n.id == node_id).unwrap();
            assert_eq!(rev_after.params["room_size"].as_float(), Some(0.5));
            cx.notify();
        })
        .unwrap();
}
