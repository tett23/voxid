use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{clamp_dsp_node_param, dsp_node_param_summary};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0037-{label}-{}-{n}", std::process::id()));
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

fn sample_dsp_graph_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, 220.0, 80.0),
            node_cfg("n-lim", GraphNodeKind::Limiter, None, 400.0, 80.0),
            node_cfg("n-gate", GraphNodeKind::NoiseGate, None, 220.0, 165.0),
            node_cfg("n-eq", GraphNodeKind::Equalizer, None, 400.0, 165.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 580.0, 80.0),
        ],
        edges: vec![
            edge_cfg("n-in", "n-comp"),
            edge_cfg("n-comp", "n-lim"),
            edge_cfg("n-lim", "n-out"),
            edge_cfg("n-in", "n-gate"),
            edge_cfg("n-gate", "n-eq"),
            edge_cfg("n-eq", "n-out"),
        ],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[test]
fn adr0037_a3_param_clamping_and_summary_helpers() {
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Compressor, "threshold_db", -100.0),
        -60.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Compressor, "ratio", 100.0),
        20.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Compressor, "attack_ms", 0.01),
        0.1
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Compressor, "release_ms", 5000.0),
        1000.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Compressor, "makeup_db", 40.0),
        24.0
    );

    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Limiter, "ceiling_db", -50.0),
        -24.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Limiter, "release_ms", 900.0),
        500.0
    );

    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::NoiseGate, "threshold_db", -120.0),
        -90.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::NoiseGate, "attack_ms", 200.0),
        100.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::NoiseGate, "release_ms", 1.0),
        5.0
    );

    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Equalizer, "low_gain_db", 30.0),
        18.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Equalizer, "mid_gain_db", -30.0),
        -18.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Equalizer, "high_gain_db", f64::NAN),
        0.0
    );

    let comp = node_cfg("c", GraphNodeKind::Compressor, None, 0.0, 0.0);
    assert_eq!(dsp_node_param_summary(&comp).as_deref(), Some("-18dB 4:1"));

    let lim = node_cfg("l", GraphNodeKind::Limiter, None, 0.0, 0.0);
    assert_eq!(dsp_node_param_summary(&lim).as_deref(), Some("-1.0dB"));

    let gate = node_cfg("g", GraphNodeKind::NoiseGate, None, 0.0, 0.0);
    assert_eq!(dsp_node_param_summary(&gate).as_deref(), Some("-40dB"));

    let mut eq = node_cfg("e", GraphNodeKind::Equalizer, None, 0.0, 0.0);
    assert_eq!(dsp_node_param_summary(&eq).as_deref(), Some("L0/M0/H0"));
    eq.params
        .insert("low_gain_db".to_string(), toml::Value::Float(3.0));
    eq.params
        .insert("high_gain_db".to_string(), toml::Value::Float(-6.0));
    assert_eq!(dsp_node_param_summary(&eq).as_deref(), Some("L+3/M0/H-6"));
}

#[gpui::test]
fn adr0037_i3_a3_gui_param_controls_badge_and_double_click_reveal(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i3-a3");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_dsp_graph_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    // Verify parameter summary badges exist on DSP node cards.
    for badge_id in [
        "node-param-badge-n-comp",
        "node-param-badge-n-lim",
        "node-param-badge-n-gate",
        "node-param-badge-n-eq",
    ] {
        assert!(
            vcx.debug_bounds(badge_id).is_some(),
            "expected badge {badge_id} to be rendered"
        );
    }

    // 1. Double-clicking Compressor card opens right inspector and selects n-comp.
    let comp_center = vcx
        .debug_bounds("graph-node-n-comp")
        .expect("n-comp card should be rendered")
        .center();
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: comp_center,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: comp_center,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.state.graph_selection,
                Some(GraphSelectionTarget::GraphNode("n-comp".to_string()))
            );
            assert!(!this.state.right_pane_collapsed);
        })
        .unwrap();

    // Verify Compressor parameter controls are rendered in single canonical inline-graph-param-panel (ADR 0201).
    assert!(vcx.debug_bounds("inline-dsp-threshold_db-minus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-ratio-plus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-attack_ms-plus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-release_ms-plus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-makeup_db-plus").is_some());

    let ratio_plus = vcx.debug_bounds("inline-dsp-ratio-plus").unwrap().center();
    vcx.simulate_mouse_down(ratio_plus, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(ratio_plus, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.graph_node_param_for_test("n-comp", "ratio"), Some(4.5));
        })
        .unwrap();

    // 2. Collapse right pane again, right-click Equalizer, and click Edit Parameters.
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.right_pane_collapsed = true;
            this.state.graph_selection = None;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let eq_center = vcx
        .debug_bounds("graph-node-n-eq")
        .expect("n-eq card should be rendered")
        .center();
    vcx.simulate_mouse_down(eq_center, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(eq_center, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();

    let edit_btn = vcx
        .debug_bounds("ctx-node-edit-params")
        .expect("Edit Parameters menu item should be rendered")
        .center();
    vcx.simulate_mouse_down(edit_btn, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(edit_btn, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(
                this.state.graph_selection,
                Some(GraphSelectionTarget::GraphNode("n-eq".to_string()))
            );
            assert!(!this.state.right_pane_collapsed);
        })
        .unwrap();

    // Verify Equalizer controls are rendered in single canonical inline inspector, and Limiter / NoiseGate controls render when selected.
    assert!(vcx.debug_bounds("inline-dsp-low_gain_db-plus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-mid_gain_db-plus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-high_gain_db-plus").is_some());

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.graph_selection = Some(GraphSelectionTarget::GraphNode("n-lim".to_string()));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("inline-dsp-ceiling_db-minus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-release_ms-plus").is_some());

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.graph_selection =
                Some(GraphSelectionTarget::GraphNode("n-gate".to_string()));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("inline-dsp-threshold_db-minus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-attack_ms-plus").is_some());
    assert!(vcx.debug_bounds("inline-dsp-release_ms-plus").is_some());
}
