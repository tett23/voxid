//! Integration tests for ADR 0064 (Binaural Panner 2D spatial pad, direction presets, and inline controls).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Keystroke, Modifiers, MouseButton, VisualTestContext, point};
use voxid::config::{
    AudioGraphConfig, BinauralDirectionPreset, BinauralMode, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, InputDevice, NodePosition, OutputDevice, VoxidConfig,
    effective_binaural_azimuth_deg,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{
    binaural_pad_pos_to_polar, binaural_polar_to_pad_norm, clamp_dsp_node_param,
    dsp_node_param_summary,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0064-{label}-{}-{n}", std::process::id()));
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
fn adr0064_i8_i9_a5_binaural_pad_mapping_and_inline_controls(cx: &mut gpui::TestAppContext) {
    // 1. Pure coordinate conversion boundary and roundtrip accuracy (I8)
    let (az_top, _) = binaural_pad_pos_to_polar(72.0, 8.64, 144.0, 144.0);
    assert!(az_top.abs() < 0.5, "expected ~0° at top, got {az_top}");

    let (az_right, dist_right) = binaural_pad_pos_to_polar(144.0, 72.0, 144.0, 144.0);
    assert!(
        (az_right - 90.0).abs() < 0.5,
        "expected ~90° at right edge, got {az_right}"
    );
    assert!(
        (dist_right - 20.0).abs() < 0.02,
        "expected ~20m at right edge, got {dist_right}"
    );

    let (_, dist_center) = binaural_pad_pos_to_polar(72.0, 72.0, 144.0, 144.0);
    assert!(
        (dist_center - 0.2).abs() < 0.02,
        "expected ~0.2m at center, got {dist_center}"
    );

    for az in [-165.0_f32, -90.0, -45.0, 0.0, 30.0, 90.0, 135.0, 180.0] {
        for dist in [0.25_f32, 0.5, 1.0, 3.5, 10.0, 19.5] {
            let (nx, ny) = binaural_polar_to_pad_norm(az, dist);
            let (rt_az, rt_dist) = binaural_pad_pos_to_polar(nx * 144.0, ny * 144.0, 144.0, 144.0);
            let az_err = effective_binaural_azimuth_deg(rt_az, az).abs();
            assert!(
                az_err <= 0.5,
                "az roundtrip error {az_err} for ({az}, {dist})"
            );
            assert!(
                (rt_dist - dist).abs() <= 0.02,
                "dist roundtrip error {} for ({az}, {dist})",
                (rt_dist - dist).abs()
            );
        }
    }

    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::BinauralPanner, "distance_m", 0.05),
        0.2
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::BinauralPanner, "elevation_deg", 120.0),
        90.0
    );

    // 2. GPUI VisualTestContext integration test
    let dir = temp_dir("i8-a5-pad");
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

    // Add Binaural Panner node via + Add Node palette popover (ADR 0201)
    click_selector(&mut vcx, "add-node-palette-trigger");
    click_selector(&mut vcx, "add-node-binaural");

    let node_id = window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let bin = graph
                .nodes
                .iter()
                .find(|n| n.kind == GraphNodeKind::BinauralPanner)
                .expect("BinauralPanner node added");
            assert_eq!(
                app.state.graph_selection,
                Some(GraphSelectionTarget::GraphNode(bin.id.clone()))
            );
            assert_eq!(
                dsp_node_param_summary(bin).as_deref(),
                Some("ITD Front 1.0m")
            );
            bin.id.clone()
        })
        .unwrap();

    // Switch mode to HRTF on inline panel
    click_selector(&mut vcx, "inline-bin-mode-hrtf");

    // Click FL preset on inline panel -> azimuth_deg == -45.0
    click_selector(&mut vcx, "inline-bin-dir-fl");
    window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let bin = graph.nodes.iter().find(|n| n.id == node_id).unwrap();
            assert_eq!(bin.params["azimuth_deg"].as_float(), Some(-45.0));
        })
        .unwrap();

    // Click Set Mic Front on inline panel -> reference_yaw_deg == -45.0
    click_selector(&mut vcx, "inline-bin-set-mic-front");
    window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let bin = graph.nodes.iter().find(|n| n.id == node_id).unwrap();
            assert_eq!(bin.params["reference_yaw_deg"].as_float(), Some(-45.0));
            assert_eq!(
                BinauralDirectionPreset::from_effective_azimuth(effective_binaural_azimuth_deg(
                    -45.0, -45.0
                )),
                BinauralDirectionPreset::Front
            );
        })
        .unwrap();

    // Click Mic 0° reset on inline panel -> reference_yaw_deg == 0.0
    click_selector(&mut vcx, "inline-bin-mic-reset");
    window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let bin = graph.nodes.iter().find(|n| n.id == node_id).unwrap();
            assert_eq!(bin.params["reference_yaw_deg"].as_float(), Some(0.0));
        })
        .unwrap();

    // Verify HRTF mode is active
    window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let bin = graph.nodes.iter().find(|n| n.id == node_id).unwrap();
            assert_eq!(
                bin.params["binaural_mode"].as_str(),
                Some(BinauralMode::Hrtf.as_str())
            );
        })
        .unwrap();

    // Drag on 2D spatial pad toward right edge -> azimuth_deg ≈ +90°, distance_m > 1.0
    let pad_bounds = vcx
        .debug_bounds("inline-bin-spatial-pad")
        .expect("inline-bin-spatial-pad bounds");
    let start_pt = point(pad_bounds.center().x, pad_bounds.origin.y + gpui::px(72.0));
    let right_pt = point(
        pad_bounds.origin.x + pad_bounds.size.width * 0.92,
        pad_bounds.origin.y + gpui::px(72.0),
    );
    vcx.simulate_mouse_move(start_pt, None, Modifiers::default());
    vcx.simulate_mouse_down(start_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(right_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(right_pt, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    let (dragged_az, dragged_dist) = window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let bin = graph.nodes.iter().find(|n| n.id == node_id).unwrap();
            (
                bin.params["azimuth_deg"].as_float().unwrap(),
                bin.params["distance_m"].as_float().unwrap(),
            )
        })
        .unwrap();
    assert!(
        (dragged_az - 90.0).abs() < 5.0,
        "expected ~90° after right drag, got {dragged_az}"
    );
    assert!(
        dragged_dist > 10.0,
        "expected far distance after right drag, got {dragged_dist}"
    );

    // Undo (Cmd+Z) restores pre-drag state (-45°, 1.0m)
    window
        .update(&mut vcx, |this, window, cx| {
            this.root_focus.focus(window, cx);
        })
        .unwrap();
    vcx.run_until_parked();

    #[cfg(target_os = "macos")]
    let undo_mod = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    #[cfg(not(target_os = "macos"))]
    let undo_mod = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    vcx.dispatch_keystroke(
        window.into(),
        Keystroke {
            modifiers: undo_mod,
            key: "z".to_string(),
            key_char: None,
        },
    );
    vcx.run_until_parked();

    window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().unwrap();
            let bin = graph.nodes.iter().find(|n| n.id == node_id).unwrap();
            assert_eq!(bin.params["azimuth_deg"].as_float(), Some(-45.0));
            assert_eq!(bin.params["distance_m"].as_float(), Some(1.0));
        })
        .unwrap();
}
