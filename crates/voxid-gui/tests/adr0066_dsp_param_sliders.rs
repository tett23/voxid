//! Integration tests for ADR 0066: DSP parameter row interactive sliders and 1-drag 1-undo
//! (docs/adr/0066-dsp-param-row-interactive-sliders.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, VisualTestContext, point,
    px,
};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::{VoxidApp, WCAG_TARGET_MIN_PX};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0066-{label}-{}-{n}", std::process::id()));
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

fn full_dsp_graph_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 160.0, 80.0),
            node_cfg("n-delay", GraphNodeKind::Delay, None, 280.0, 80.0),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, 400.0, 80.0),
            node_cfg("n-lim", GraphNodeKind::Limiter, None, 520.0, 80.0),
            node_cfg("n-gate", GraphNodeKind::NoiseGate, None, 160.0, 220.0),
            node_cfg("n-eq", GraphNodeKind::Equalizer, None, 280.0, 220.0),
            node_cfg("n-ns", GraphNodeKind::NoiseSuppressor, None, 400.0, 220.0),
            node_cfg("n-vc", GraphNodeKind::VoiceConversion, None, 520.0, 220.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 680.0, 80.0),
        ],
        edges: vec![
            edge_cfg("n-in", "n-gain"),
            edge_cfg("n-gain", "n-delay"),
            edge_cfg("n-delay", "n-comp"),
            edge_cfg("n-comp", "n-lim"),
            edge_cfg("n-lim", "n-out"),
            edge_cfg("n-in", "n-gate"),
            edge_cfg("n-gate", "n-eq"),
            edge_cfg("n-eq", "n-ns"),
            edge_cfg("n-ns", "n-vc"),
            edge_cfg("n-vc", "n-out"),
        ],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn assert_slider_and_buttons_non_overlapping(
    vcx: &mut VisualTestContext,
    prefix: &str,
    keys: &[&str],
) {
    for key in keys {
        let slider_sel: &'static str =
            Box::leak(format!("{prefix}dsp-{key}-slider").into_boxed_str());
        let minus_sel: &'static str =
            Box::leak(format!("{prefix}dsp-{key}-minus").into_boxed_str());
        let plus_sel: &'static str = Box::leak(format!("{prefix}dsp-{key}-plus").into_boxed_str());
        let reset_sel: &'static str =
            Box::leak(format!("{prefix}dsp-{key}-reset").into_boxed_str());

        let sb = vcx
            .debug_bounds(slider_sel)
            .unwrap_or_else(|| panic!("missing slider {slider_sel}"));
        let mb = vcx
            .debug_bounds(minus_sel)
            .unwrap_or_else(|| panic!("missing minus {minus_sel}"));
        let pb = vcx
            .debug_bounds(plus_sel)
            .unwrap_or_else(|| panic!("missing plus {plus_sel}"));
        let rb = vcx
            .debug_bounds(reset_sel)
            .unwrap_or_else(|| panic!("missing reset {reset_sel}"));

        let sh: f32 = sb.size.height.into();
        assert!(
            sh >= WCAG_TARGET_MIN_PX,
            "{slider_sel} height {sh} < {WCAG_TARGET_MIN_PX}"
        );
        for (bname, bb) in [("minus", mb), ("plus", pb), ("reset", rb)] {
            let overlaps = sb.left() < bb.right()
                && sb.right() > bb.left()
                && sb.top() < bb.bottom()
                && sb.bottom() > bb.top();
            assert!(
                !overlaps,
                "{slider_sel} overlaps {bname} button: slider={sb:?} btn={bb:?}"
            );
        }
    }
}

#[gpui::test]
async fn adr0066_i3_a2_param_rows_render_sliders_and_buttons(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i3-a2");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &full_dsp_graph_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.state.right_pane_collapsed = false;
            app.show_eq_panel = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Right pane VoiceConversion sliders
    assert_slider_and_buttons_non_overlapping(
        &mut vcx,
        "",
        &[
            "pitch_semitones",
            "formant_shift_st",
            "stereo_width_pct",
            "mix_pct",
        ],
    );

    let node_cases: &[(&str, &[&str])] = &[
        ("n-gain", &["gain_db", "pan"]),
        ("n-delay", &["delay_ms"]),
        (
            "n-comp",
            &[
                "threshold_db",
                "ratio",
                "attack_ms",
                "release_ms",
                "makeup_db",
            ],
        ),
        ("n-lim", &["ceiling_db", "release_ms"]),
        ("n-gate", &["threshold_db", "attack_ms", "release_ms"]),
        ("n-eq", &["low_gain_db", "mid_gain_db", "high_gain_db"]),
        ("n-ns", &["strength", "threshold_db"]),
        (
            "n-vc",
            &[
                "pitch_semitones",
                "formant_shift_st",
                "stereo_width_pct",
                "mix_pct",
            ],
        ),
    ];

    for (node_id, keys) in node_cases {
        window
            .update(&mut vcx, |app, _window, cx| {
                app.state.graph_selection =
                    Some(GraphSelectionTarget::GraphNode((*node_id).to_string()));
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        // Inline panel uses "inline-" prefix
        assert_slider_and_buttons_non_overlapping(&mut vcx, "inline-", keys);
        // Bottom inspector uses "" prefix (note: for VC, right pane also uses "" prefix;
        // both are valid and present)
        if *node_id != "n-vc" {
            assert_slider_and_buttons_non_overlapping(&mut vcx, "", keys);
        }
    }
}

#[gpui::test]
async fn adr0066_i4_a2_a3_slider_drag_updates_live_and_pushes_single_undo(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i4-a2-a3");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &full_dsp_graph_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.state.right_pane_collapsed = false;
            app.show_eq_panel = false;
            app.state.graph_selection = Some(GraphSelectionTarget::GraphNode("n-comp".to_string()));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. Compressor threshold_db inline slider drag -> 1 undo entry
    let comp_slider = vcx.debug_bounds("inline-dsp-threshold_db-slider").unwrap();
    let start_undo_len = window
        .read_with(&vcx, |app, _| app.graph_undo_stack.len())
        .unwrap();
    let initial_thresh = window
        .read_with(&vcx, |app, _| {
            app.current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .and_then(|n| n.params.get("threshold_db"))
                .and_then(|v| v.as_float())
                .unwrap_or(-18.0)
        })
        .unwrap();

    let center = comp_slider.center();
    vcx.simulate_event(MouseDownEvent {
        position: center,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();

    // Drag horizontally 5 times
    for frac in [0.2, 0.4, 0.6, 0.8, 0.25] {
        let x = f32::from(comp_slider.left()) + f32::from(comp_slider.size.width) * frac;
        vcx.simulate_event(MouseMoveEvent {
            position: point(px(x), center.y),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
        vcx.run_until_parked();

        let undo_len_during = window
            .read_with(&vcx, |app, _| app.graph_undo_stack.len())
            .unwrap();
        assert_eq!(
            undo_len_during, start_undo_len,
            "undo stack must not grow during drag"
        );
    }

    // Release outside the slider bounds (above and outside)
    vcx.simulate_event(MouseUpEvent {
        position: point(px(10.0), px(10.0)),
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();

    let (undo_len_after, dragged_thresh) = window
        .read_with(&vcx, |app, _| {
            let val = app
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .and_then(|n| n.params.get("threshold_db"))
                .and_then(|v| v.as_float())
                .unwrap_or(-18.0);
            (app.graph_undo_stack.len(), val)
        })
        .unwrap();
    assert_eq!(undo_len_after, start_undo_len + 1);
    assert!((dragged_thresh - initial_thresh).abs() > 0.5);

    // 1 undo restores initial value
    window
        .update(&mut vcx, |app, _window, cx| {
            assert!(app.undo_graph());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let restored_thresh = window
        .read_with(&vcx, |app, _| {
            app.current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .and_then(|n| n.params.get("threshold_db"))
                .and_then(|v| v.as_float())
                .unwrap_or(-18.0)
        })
        .unwrap();
    assert!((restored_thresh - initial_thresh).abs() < 1e-6);

    // 2. Right pane VoiceConversion pitch_semitones slider: click at same value position -> 0 undo
    let vc_slider = vcx.debug_bounds("dsp-pitch_semitones-slider").unwrap();
    let undo_before_noop = window
        .read_with(&vcx, |app, _| app.graph_undo_stack.len())
        .unwrap();
    let vc_center = vc_slider.center();
    vcx.simulate_event(MouseDownEvent {
        position: vc_center,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();
    vcx.simulate_event(MouseUpEvent {
        position: vc_center,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();

    let undo_after_noop = window
        .read_with(&vcx, |app, _| app.graph_undo_stack.len())
        .unwrap();
    assert_eq!(
        undo_after_noop, undo_before_noop,
        "releasing at same value must not push undo"
    );

    // 3. Right pane VoiceConversion pitch_semitones slider: drag to new value -> 1 undo
    vcx.simulate_event(MouseDownEvent {
        position: vc_center,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();
    let drag_x = f32::from(vc_slider.left()) + f32::from(vc_slider.size.width) * 0.75;
    vcx.simulate_event(MouseMoveEvent {
        position: point(px(drag_x), vc_center.y),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    vcx.run_until_parked();
    vcx.simulate_event(MouseUpEvent {
        position: point(px(drag_x), vc_center.y),
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();

    let (undo_after_vc, vc_pitch) = window
        .read_with(&vcx, |app, _| {
            let val = app
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-vc")
                .and_then(|n| n.params.get("pitch_semitones"))
                .and_then(|v| v.as_float())
                .unwrap_or(0.0);
            (app.graph_undo_stack.len(), val)
        })
        .unwrap();
    assert_eq!(undo_after_vc, undo_before_noop + 1);
    assert!(vc_pitch > 1.0);
}
