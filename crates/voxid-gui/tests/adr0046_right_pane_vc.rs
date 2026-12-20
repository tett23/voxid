//! Integration tests for ADR 0046: Right-pane Voice Conversion panel and left inspector separation
//! (docs/adr/0046-right-pane-voice-conversion-panel.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::{VoxidApp, resolve_active_voice_conversion_node};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0046-{label}-{}-{n}", std::process::id()));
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

fn base_io_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 400.0, 80.0),
        ],
        edges: vec![edge_cfg("n-in", "n-out")],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn two_vc_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("vc-1", GraphNodeKind::VoiceConversion, None, 180.0, 80.0),
            node_cfg("vc-2", GraphNodeKind::VoiceConversion, None, 320.0, 80.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 480.0, 80.0),
        ],
        edges: vec![
            edge_cfg("n-in", "vc-1"),
            edge_cfg("vc-1", "vc-2"),
            edge_cfg("vc-2", "n-out"),
        ],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to be rendered"));
    let center = bounds.center();
    vcx.simulate_mouse_move(center, None, Modifiers::default());
    vcx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
}

#[test]
fn adr0046_i1_resolve_active_voice_conversion_node() {
    let empty_graph = base_io_config().graph.unwrap();
    assert!(resolve_active_voice_conversion_node(&empty_graph, None, &[]).is_none());

    let two_vc_graph = two_vc_config().graph.unwrap();
    let order = vec!["vc-1".to_string(), "vc-2".to_string()];

    // Unselected -> first VoiceConversion node in pipeline order.
    assert_eq!(
        resolve_active_voice_conversion_node(&two_vc_graph, None, &order).map(|n| n.id.as_str()),
        Some("vc-1")
    );

    // Selected second VoiceConversion node -> prefers selected node.
    let sel_vc2 = GraphSelectionTarget::GraphNode("vc-2".to_string());
    assert_eq!(
        resolve_active_voice_conversion_node(&two_vc_graph, Some(&sel_vc2), &order)
            .map(|n| n.id.as_str()),
        Some("vc-2")
    );

    // Selected non-VC node -> falls back to first VoiceConversion node in pipeline order.
    let sel_in = GraphSelectionTarget::GraphNode("n-in".to_string());
    assert_eq!(
        resolve_active_voice_conversion_node(&two_vc_graph, Some(&sel_in), &order)
            .map(|n| n.id.as_str()),
        Some("vc-1")
    );
}

#[gpui::test]
async fn adr0046_i1_a1_right_pane_layout_and_add_vc(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("layout-add");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_io_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::Waveform2D;
            this.state.right_pane_collapsed = false;
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    // Verify vertical order: Voice Profiles -> Voice Conversion (Conversion Pipeline removed by ADR 0048)
    let prof_bounds = vcx
        .debug_bounds("right-pane-profiles-header")
        .expect("Voice Profiles header should be rendered");
    let vc_bounds = vcx
        .debug_bounds("right-pane-vc-header")
        .expect("Voice Conversion header should be rendered");
    assert!(
        prof_bounds.origin.y < vc_bounds.origin.y,
        "expected Voice Profiles ({:?}) < Voice Conversion ({:?})",
        prof_bounds.origin.y,
        vc_bounds.origin.y,
    );
    assert!(vcx.debug_bounds("right-pane-pipeline-header").is_none());

    // No VoiceConversion node -> + Add Voice Conversion button is shown, params are not.
    assert!(vcx.debug_bounds("vc-add-btn").is_some());
    assert!(vcx.debug_bounds("vc-mode-manual").is_none());

    // Click + Add Voice Conversion -> adds node and switches to parameter UI.
    click_selector(&mut vcx, "vc-add-btn");

    assert!(vcx.debug_bounds("vc-add-btn").is_none());
    for selector in [
        "right-pane-vc-mode-manual",
        "right-pane-vc-mode-sampled",
        "right-pane-vc-mode-live",
        "right-pane-dsp-pitch_semitones-plus",
        "right-pane-dsp-formant_shift_st-plus",
        "right-pane-dsp-stereo_width_pct-plus",
        "right-pane-dsp-mix_pct-plus",
        "right-pane-vc-calibrate-sample",
    ] {
        assert!(
            vcx.debug_bounds(selector).is_some(),
            "expected `{selector}` to be rendered after adding VoiceConversion node"
        );
    }

    // Adjust mode and pitch from right pane.
    click_selector(&mut vcx, "right-pane-vc-mode-live");
    click_selector(&mut vcx, "right-pane-dsp-pitch_semitones-plus");

    window
        .read_with(&vcx, |this, _| {
            let vc = this
                .active_voice_conversion_node()
                .expect("VoiceConversion node should exist");
            assert_eq!(
                vc.params.get("voice_tuning_mode").and_then(|v| v.as_str()),
                Some("live_dynamic")
            );
            assert_eq!(
                vc.params.get("pitch_semitones").and_then(|v| v.as_float()),
                Some(0.5)
            );
        })
        .unwrap();

    // Calibrate 3s from right pane (use sync fallback for deterministic test completion).
    window
        .update(&mut vcx, |this, _, _| {
            this.set_sync_voice_calibration_for_test(true);
        })
        .unwrap();
    click_selector(&mut vcx, "right-pane-vc-calibrate-sample");
    window
        .read_with(&vcx, |this, _| {
            let vc = this
                .active_voice_conversion_node()
                .expect("VoiceConversion node should exist");
            let f0 = vc
                .params
                .get("baseline_f0_hz")
                .and_then(|v| v.as_float())
                .unwrap_or(0.0);
            assert!(f0 > 100.0, "expected calibrated baseline_f0_hz, got {f0}");
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0046_i1_multi_vc_and_i2_left_inspector_separation(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("multi-vc-sep");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &two_vc_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = false;
            this.state.graph_selection = Some(GraphSelectionTarget::GraphNode("vc-2".to_string()));
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    // Right pane targets the selected second VoiceConversion node (vc-2).
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.active_voice_conversion_node()
                    .as_ref()
                    .map(|n| n.id.as_str()),
                Some("vc-2")
            );
        })
        .unwrap();

    // When VC node is selected in NodeEditor, right pane suppresses duplicate controls and
    // inline-graph-param-panel is the single canonical editing surface (ADR 0201).
    let left_insp_bounds = vcx
        .debug_bounds("inspector-scroll")
        .expect("left sidebar inspector should be rendered");
    assert!(
        f32::from(left_insp_bounds.origin.x) < 330.0,
        "expected left inspector in left sidebar, got {:?}",
        left_insp_bounds.origin.x
    );
    assert!(vcx.debug_bounds("right-pane-vc-editing-hint").is_some());
    assert!(vcx.debug_bounds("right-pane-vc-mode-manual").is_none());
    assert!(vcx.debug_bounds("vc-mode-manual").is_none());
    assert!(vcx.debug_bounds("inline-vc-mode-manual").is_some());

    // Edit pitch via single canonical node inspector -> updates vc-2, not vc-1.
    click_selector(&mut vcx, "inline-dsp-pitch_semitones-plus");
    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.graph_node_param_for_test("vc-2", "pitch_semitones"),
                Some(0.5)
            );
            assert_eq!(
                this.graph_node_param_for_test("vc-1", "pitch_semitones"),
                None
            );
        })
        .unwrap();

    // Collapse right pane -> NodeEditor inline inspector still allows editing vc-2.
    window
        .update(&mut vcx, |this, window, cx| {
            this.state.right_pane_collapsed = true;
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("right-pane-scroll").is_none());
    assert!(vcx.debug_bounds("inline-vc-mode-manual").is_some());
    click_selector(&mut vcx, "inline-dsp-pitch_semitones-plus");

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.graph_node_param_for_test("vc-2", "pitch_semitones"),
                Some(1.0)
            );
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
