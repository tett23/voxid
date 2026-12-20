//! GUI integration tests for ADR 0122 (`VoiceProfile` node in node editor)
//! (docs/adr/0122-node-editor-voice-profile-node.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, InputDevice, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::{INSERTABLE_EDGE_NODE_KINDS, dsp_node_param_summary};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0122-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to be rendered"));
    vcx.simulate_mouse_move(bounds.center(), None, Modifiers::default());
    vcx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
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

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 700.0, 120.0),
        ],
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
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0122_i5_a1_a2_toolbar_add_and_badge_display(cx: &mut gpui::TestAppContext) {
    // I5: dsp_node_param_summary resolution order.
    let mut vp_node = node_cfg("vp-test", GraphNodeKind::VoiceProfile, None, 0.0, 0.0);
    assert_eq!(dsp_node_param_summary(&vp_node).as_deref(), Some("(none)"));
    vp_node.params.insert(
        "profile_id".to_string(),
        toml::Value::String("moe-voice".to_string()),
    );
    assert_eq!(dsp_node_param_summary(&vp_node).as_deref(), Some("萌え声"));
    vp_node.params.insert(
        "profile_id".to_string(),
        toml::Value::String("custom-id".to_string()),
    );
    assert_eq!(
        dsp_node_param_summary(&vp_node).as_deref(),
        Some("custom-id")
    );
    vp_node.params.insert(
        "profile_name".to_string(),
        toml::Value::String("My Custom Voice".to_string()),
    );
    assert_eq!(
        dsp_node_param_summary(&vp_node).as_deref(),
        Some("My Custom Voice")
    );

    // A1: edge insertable list includes VoiceProfile.
    assert!(INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::VoiceProfile));

    let dir = temp_dir("toolbar-badge");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // A1: + Voice Profile toolbar button exists and clicking it adds a VoiceProfile node.
    click_selector(&mut vcx, "add-node-palette-trigger");
    click_selector(&mut vcx, "add-node-vp");

    let node_id = window
        .update(&mut vcx, |this, _, cx| {
            let vp = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.kind == GraphNodeKind::VoiceProfile)
                .expect("VoiceProfile node should be added")
                .clone();
            let moe = this
                .bridge_mut()
                .unwrap()
                .ensure_preset_profile(BuiltInVoicePreset::MoeVoice)
                .unwrap();
            assert!(this.set_voice_profile_node_with_undo(&vp.id, &moe));
            cx.notify();
            vp.id
        })
        .unwrap();
    vcx.run_until_parked();

    // A2: inspector renders preset buttons and badge reflects 萌え声.
    let preset_sel: &'static str =
        Box::leak(format!("inline-vp-preset-{node_id}-moe-voice").into_boxed_str());
    assert!(vcx.debug_bounds(preset_sel).is_some());
    window
        .update(&mut vcx, |this, _, _| {
            let vp = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .unwrap();
            assert_eq!(dsp_node_param_summary(vp).as_deref(), Some("萌え声"));
        })
        .unwrap();
}

#[gpui::test]
fn adr0122_i7_a5_undo_redo_voice_profile_selection(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("undo-redo");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "add-node-palette-trigger");
    click_selector(&mut vcx, "add-node-vp");

    window
        .update(&mut vcx, |this, _, cx| {
            let node_id = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.kind == GraphNodeKind::VoiceProfile)
                .unwrap()
                .id
                .clone();
            let moe = this
                .bridge_mut()
                .unwrap()
                .ensure_preset_profile(BuiltInVoicePreset::MoeVoice)
                .unwrap();
            assert!(this.set_voice_profile_node_with_undo(&node_id, &moe));

            let ikemen = this
                .bridge_mut()
                .unwrap()
                .ensure_preset_profile(BuiltInVoicePreset::IkemenVoice)
                .unwrap();
            assert!(this.set_voice_profile_node_with_undo(&node_id, &ikemen));

            let node_after = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .unwrap();
            assert_eq!(
                node_after
                    .params
                    .get("profile_id")
                    .and_then(toml::Value::as_str),
                Some("ikemen-voice")
            );
            assert_eq!(
                node_after
                    .params
                    .get("pitch_semitones")
                    .and_then(toml::Value::as_float),
                Some(-2.0)
            );

            // I7 / A5: single undo restores moe-voice + DSP params.
            assert!(this.undo_config());
            let node_undone = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .unwrap();
            assert_eq!(
                node_undone
                    .params
                    .get("profile_id")
                    .and_then(toml::Value::as_str),
                Some("moe-voice")
            );
            assert_eq!(
                node_undone
                    .params
                    .get("pitch_semitones")
                    .and_then(toml::Value::as_float),
                Some(8.5)
            );

            // Single redo reapplies ikemen-voice + DSP params.
            assert!(this.redo_config());
            let node_redone = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .unwrap();
            assert_eq!(
                node_redone
                    .params
                    .get("profile_id")
                    .and_then(toml::Value::as_str),
                Some("ikemen-voice")
            );
            assert_eq!(
                node_redone
                    .params
                    .get("pitch_semitones")
                    .and_then(toml::Value::as_float),
                Some(-2.0)
            );
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0122_a3_group_drop_voice_profile_node(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("group-drop");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "add-node-palette-trigger");
    click_selector(&mut vcx, "add-node-vp");

    window
        .update(&mut vcx, |this, _, cx| {
            let node_id = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|n| n.kind == GraphNodeKind::VoiceProfile)
                .unwrap()
                .id
                .clone();

            assert!(this.add_empty_group());
            let group_id = this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .node_groups[0]
                .id
                .clone();

            assert!(this.add_node_to_group_with_undo(&group_id, &node_id));
            let group = &this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .node_groups[0];
            assert!(group.node_ids.contains(&node_id));

            assert!(this.remove_node_from_group_with_undo(&group_id, &node_id));
            let group_after = &this
                .bridge()
                .unwrap()
                .config()
                .graph
                .as_ref()
                .unwrap()
                .node_groups[0];
            assert!(!group_after.node_ids.contains(&node_id));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}
