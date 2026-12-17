//! Integration tests for ADR 0045 (Node Editor Undo/Redo, Auto Align, Inline Inspector, and Double-Click Rename).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoiceTuningMode, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::{GRAPH_UNDO_LIMIT, VoxidApp};
use voxid_gui::node_editor::{clamp_dsp_node_param, compute_auto_align_positions};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0045-{label}-{}-{n}", std::process::id()));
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

fn sample_serial_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 400.0, 200.0),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, 100.0, 100.0),
            node_cfg("n-lim", GraphNodeKind::Limiter, None, 50.0, 300.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 20.0, 50.0),
        ],
        edges: vec![
            edge_cfg("n-in", "n-comp"),
            edge_cfg("n-comp", "n-lim"),
            edge_cfg("n-lim", "n-out"),
        ],
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0045_i1_undo_redo_caps_at_64_and_clears_redo_on_edit(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i1-undo-redo");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_serial_config()).unwrap();

    let window =
        cx.add_window(|_window, cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, dir));
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.right_pane_collapsed = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Empty undo stack: Cmd+Z / undo_graph is a no-op with no error.
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            assert!(!this.undo_graph());
            assert!(this.last_error.is_none());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Perform 65 edits; stack should be capped at 64.
    window
        .update(&mut vcx, |this, _, _| {
            for step in 1..=65 {
                let ratio = 1.0 + (step as f64) * 0.1;
                assert!(this.set_graph_node_param_with_undo(
                    "n-comp",
                    "ratio",
                    toml::Value::Float(ratio),
                ));
            }
            assert_eq!(this.graph_undo_stack.len(), GRAPH_UNDO_LIMIT);
            assert!(this.graph_redo_stack.is_empty());
            let oldest = this.graph_undo_stack.front().unwrap();
            let oldest_ratio = oldest
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .unwrap()
                .params
                .get("ratio")
                .and_then(|v| v.as_float());
            // Step 1's pre-edit state had no ratio (pushed at edit 1), so edit 2's pre-edit state
            // had ratio 1.1 and becomes the oldest after edit 65 drops edit 1's snapshot.
            assert_eq!(oldest_ratio, Some(1.1));
        })
        .unwrap();

    // Focus root and test Cmd+Z (Undo) and Cmd+Shift+Z (Redo).
    window
        .update(&mut vcx, |this, window, cx| {
            this.root_focus.focus(window, cx);
        })
        .unwrap();
    vcx.run_until_parked();

    vcx.dispatch_keystroke(
        window.into(),
        Keystroke {
            modifiers: Modifiers {
                platform: true,
                ..Default::default()
            },
            key: "z".to_string(),
            key_char: None,
        },
    );
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.graph_undo_stack.len(), GRAPH_UNDO_LIMIT - 1);
            assert_eq!(this.graph_redo_stack.len(), 1);
            let ratio = this
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .unwrap()
                .params
                .get("ratio")
                .and_then(|v| v.as_float())
                .unwrap();
            assert!((ratio - 7.4).abs() < 1e-6);
        })
        .unwrap();

    // Redo with Cmd+Shift+Z
    vcx.dispatch_keystroke(
        window.into(),
        Keystroke {
            modifiers: Modifiers {
                platform: true,
                shift: true,
                ..Default::default()
            },
            key: "z".to_string(),
            key_char: None,
        },
    );
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert_eq!(this.graph_undo_stack.len(), GRAPH_UNDO_LIMIT);
            assert!(this.graph_redo_stack.is_empty());
            let ratio = this
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .unwrap()
                .params
                .get("ratio")
                .and_then(|v| v.as_float())
                .unwrap();
            assert!((ratio - 7.5).abs() < 1e-6);
        })
        .unwrap();

    // Undo once, then perform a new edit: redo stack must be cleared.
    window
        .update(&mut vcx, |this, _, _| {
            assert!(this.undo_graph());
            assert_eq!(this.graph_redo_stack.len(), 1);
            assert!(this.set_graph_node_enabled_with_undo("n-comp", false));
            assert!(this.graph_redo_stack.is_empty());
        })
        .unwrap();
}

#[test]
fn adr0045_i2_auto_align_layers_and_avoids_overlap() {
    // 1. Serial graph: Input -> Comp -> Limiter -> Output
    let serial = sample_serial_config().graph.unwrap();
    let aligned = compute_auto_align_positions(&serial);
    let x_in = aligned["n-in"].x;
    let x_comp = aligned["n-comp"].x;
    let x_lim = aligned["n-lim"].x;
    let x_out = aligned["n-out"].x;
    assert!(x_in < x_comp);
    assert!(x_comp < x_lim);
    assert!(x_lim < x_out);

    // 2. Parallel graph: 3 intermediate nodes in the same topological column (col 1)
    let parallel = AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 0.0, 0.0),
            node_cfg("n-mid-a", GraphNodeKind::GainPan, None, 100.0, 300.0),
            node_cfg("n-mid-b", GraphNodeKind::Delay, None, 100.0, 100.0),
            node_cfg("n-mid-c", GraphNodeKind::NoiseGate, None, 100.0, 200.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 500.0, 0.0),
        ],
        edges: vec![
            edge_cfg("n-in", "n-mid-a"),
            edge_cfg("n-mid-a", "n-out"),
            edge_cfg("n-in", "n-mid-b"),
            edge_cfg("n-mid-b", "n-out"),
            edge_cfg("n-in", "n-mid-c"),
            edge_cfg("n-mid-c", "n-out"),
        ],
    };
    let pos = compute_auto_align_positions(&parallel);
    // Same column X
    assert_eq!(pos["n-mid-a"].x, pos["n-mid-b"].x);
    assert_eq!(pos["n-mid-b"].x, pos["n-mid-c"].x);
    // Preserves relative Y order (b at 100 < c at 200 < a at 300) and avoids overlap
    let ys = [pos["n-mid-b"].y, pos["n-mid-c"].y, pos["n-mid-a"].y];
    assert!(ys[1] - ys[0] >= 80.0);
    assert!(ys[2] - ys[1] >= 80.0);
}

#[gpui::test]
fn adr0045_i2_auto_align_is_undoable(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i2-align-undo");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_serial_config()).unwrap();

    let window =
        cx.add_window(|_window, cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, dir));
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.right_pane_collapsed = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            let before = this.current_graph_snapshot().unwrap();
            assert!(this.auto_align_graph());
            let aligned = this.current_graph_snapshot().unwrap();
            let pos = |g: &AudioGraphConfig, id: &str| {
                g.nodes.iter().find(|n| n.id == id).unwrap().position
            };
            assert!(pos(&aligned, "n-in").x < pos(&aligned, "n-comp").x);
            assert!(pos(&aligned, "n-comp").x < pos(&aligned, "n-lim").x);
            assert!(pos(&aligned, "n-lim").x < pos(&aligned, "n-out").x);

            assert!(this.undo_graph());
            let restored = this.current_graph_snapshot().unwrap();
            assert_eq!(pos(&restored, "n-in").x, pos(&before, "n-in").x);
            assert_eq!(pos(&restored, "n-out").x, pos(&before, "n-out").x);
        })
        .unwrap();
}

#[gpui::test]
fn adr0045_i3_inline_panel_and_card_toggles_stop_propagation(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i3-inline-panel");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_serial_config()).unwrap();

    let window =
        cx.add_window(|_window, cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, dir));
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.right_pane_collapsed = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            this.state.graph_selection =
                Some(GraphSelectionTarget::GraphNode("n-comp".to_string()));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Floating inline param panel and its scroll container must be rendered.
    let panel_bounds = vcx
        .debug_bounds("inline-graph-param-panel")
        .expect("inline-graph-param-panel should be rendered when a node is selected");
    assert!(vcx.debug_bounds("inline-graph-param-scroll").is_some());

    // Mouse down on inline panel must not start canvas panning.
    vcx.simulate_mouse_down(panel_bounds.center(), MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(!this.is_panning_canvas());
        })
        .unwrap();
    vcx.simulate_mouse_up(panel_bounds.center(), MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();

    // EQ / DSP clamping invariant check
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Equalizer, "low_gain_db", 99.0),
        18.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Equalizer, "low_gain_db", -99.0),
        -18.0
    );
}

#[gpui::test]
fn adr0045_i4_rename_ignores_blank_input(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i4-rename");
    let cfg_path = dir.join("config.toml");
    let mut cfg = sample_serial_config();
    cfg.active_profile = Some("default".to_string());
    vfs::save_config(&cfg_path, &cfg).unwrap();
    let prof = voxid::edit::create_voice_profile(
        "default",
        Some("Default Voice"),
        VoiceTuningMode::Manual,
    )
    .unwrap();
    vfs::save_profile(&cfg_path, &prof).unwrap();

    let window =
        cx.add_window(|_window, cx| VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path, dir));
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.right_pane_collapsed = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. Voice profile double-click rename: blank input ignored, non-blank applied.
    let prof_center = vcx
        .debug_bounds("prof-row-default")
        .expect("prof-row-default should be rendered")
        .center();
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: prof_center,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: prof_center,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.profile_rename.is_some());
            if let Some((_, ref mut buf, _)) = this.profile_rename {
                *buf = "   ".to_string();
            }
            this.commit_profile_rename();
            let name = this
                .profiles_snapshot()
                .into_iter()
                .find(|p| p.id == "default")
                .unwrap()
                .name;
            assert_eq!(name, "Default Voice");

            // Now apply valid name
            this.profile_rename = Some((
                "default".to_string(),
                "  Broadcast Warm  ".to_string(),
                cx.focus_handle(),
            ));
            this.commit_profile_rename();
            let updated = this
                .profiles_snapshot()
                .into_iter()
                .find(|p| p.id == "default")
                .unwrap()
                .name;
            assert_eq!(updated, "Broadcast Warm");
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 2. Conversion Pipeline stage double-click rename: blank input ignored, non-blank applied & undoable.
    let stage_center = vcx
        .debug_bounds("stage-name-n-comp")
        .expect("stage-name-n-comp should be rendered")
        .center();
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: stage_center,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: stage_center,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            assert!(this.stage_rename.is_some());
            if let Some(ref mut ren) = this.stage_rename {
                ren.buffer = "   ".to_string();
            }
            this.commit_stage_rename();
            let label_after_blank = this
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .unwrap()
                .label
                .clone();
            assert_eq!(label_after_blank, None);

            this.begin_stage_rename("n-comp".to_string(), "Compressor".to_string(), window, cx);
            if let Some(ref mut ren) = this.stage_rename {
                ren.buffer = "  Vocal Comp  ".to_string();
            }
            this.commit_stage_rename();
            let label_after_valid = this
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == "n-comp")
                .unwrap()
                .label
                .clone();
            assert_eq!(label_after_valid.as_deref(), Some("Vocal Comp"));
            assert!(!this.graph_undo_stack.is_empty());
        })
        .unwrap();
}
