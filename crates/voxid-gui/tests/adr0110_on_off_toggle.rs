//! Integration tests for ADR 0110: unify ON/OFF toggle presentation and active color
//! across sidebar and node editor (docs/adr/0110-unify-on-off-toggle-presentation-and-active-color.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{MouseButton, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, ChannelGroup, GraphNodeConfig, GraphNodeKind, GroupKind, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, ChannelId, SelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::tooltip::context_abbreviated_tooltip;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0110-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    enabled: bool,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn setup_app(
    cx: &mut gpui::TestAppContext,
    label: &str,
    cfg: VoxidConfig,
) -> (gpui::WindowHandle<VoxidApp>, VisualTestContext) {
    let dir = temp_dir(label);
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &cfg).unwrap();
    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    (window, vcx)
}

#[test]
fn adr0110_a3_tooltip_resolves_for_all_on_off_toggle_ids() {
    for id in [
        "grp-en-1",
        "ch-en-0",
        "insp-grp-en",
        "card-en-n-1",
        "group-en-grp-1",
        "inline-node-en",
        "node-en",
    ] {
        for label in ["ON", "OFF"] {
            let tip = context_abbreviated_tooltip(id, label)
                .unwrap_or_else(|| panic!("expected tooltip for id={id:?}, label={label:?}"));
            assert!(!tip.title.is_empty());
            assert!(!tip.description.is_empty());
        }
    }
}

#[gpui::test]
fn adr0110_i4_a1_a2_sidebar_and_node_editor_on_off_toggles_switch_to_active_on_click(
    cx: &mut gpui::TestAppContext,
) {
    let mut cfg = VoxidConfig::default();
    let mut in_dev = InputDevice::new("in-1", "Mic 1");
    in_dev.enabled = false;
    cfg.inputs.push(in_dev);
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    let mut grp = ChannelGroup::new("grp-1", "Sidebar Group", GroupKind::Output);
    grp.enabled = false;
    grp.member_ids.push("out-1".to_string());
    cfg.groups.push(grp);
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), true, 40.0, 40.0),
            node_cfg("n-fx", GraphNodeKind::GainPan, None, false, 240.0, 40.0),
            node_cfg(
                "n-out",
                GraphNodeKind::Output,
                Some("out-1"),
                true,
                70.0,
                211.0,
            ),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Sidebar Group".to_string(),
            node_ids: vec!["n-out".to_string()],
            enabled: false,
            bypass: false,
            position: NodePosition { x: 40.0, y: 140.0 },
        }],
    });

    let (window, mut vcx) = setup_app(cx, "on-off-toggles", cfg);

    // 1. Click sidebar channel OFF toggle (ch-en-0) -> enabled becomes true.
    let ch_btn = vcx
        .debug_bounds("ch-en-0")
        .expect("ch-en-0 toggle bounds must exist");
    vcx.simulate_mouse_move(ch_btn.center(), None, Default::default());
    vcx.simulate_mouse_down(ch_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(ch_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert!(
                this.state.channel(ChannelId(0)).expect("channel 0").enabled,
                "ch-en-0 click must enable channel"
            );
        })
        .unwrap();

    // 2. Click sidebar group OFF toggle (grp-en-0) -> enabled becomes true.
    let grp_id = window
        .read_with(&vcx, |this, _| this.state.groups.first().unwrap().id)
        .unwrap();
    let grp_sel: &'static str = Box::leak(format!("grp-en-{}", grp_id.0).into_boxed_str());
    let grp_btn = vcx
        .debug_bounds(grp_sel)
        .expect("grp-en toggle bounds must exist");
    vcx.simulate_mouse_move(grp_btn.center(), None, Default::default());
    vcx.simulate_mouse_down(grp_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(grp_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert!(
                this.state.group(grp_id).expect("group").enabled,
                "grp-en click must enable group"
            );
        })
        .unwrap();

    // 3. Select sidebar group -> click insp-grp-en to toggle back to false, then click again to true.
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.selected_target = Some(SelectionTarget::Group(grp_id));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let insp_grp_btn = vcx
        .debug_bounds("insp-grp-en")
        .expect("insp-grp-en toggle bounds must exist");
    vcx.simulate_mouse_down(insp_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(insp_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(!this.state.group(grp_id).expect("group").enabled);
        })
        .unwrap();

    let insp_grp_btn = vcx
        .debug_bounds("insp-grp-en")
        .expect("insp-grp-en toggle bounds must exist");
    vcx.simulate_mouse_down(insp_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(insp_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(this.state.group(grp_id).expect("group").enabled);
        })
        .unwrap();

    // 4. `grp-1` is synchronized via ADR 0196 single source of truth, so `group-en-grp-1`
    // starts `true` after step 3; click once to disable, then click again to enable.
    let node_grp_btn = vcx
        .debug_bounds("group-en-grp-1")
        .expect("group-en-grp-1 toggle bounds must exist");
    vcx.simulate_mouse_down(node_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(node_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let snap = this.current_graph_snapshot().unwrap();
            let grp = snap.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert!(!grp.enabled, "group-en-grp-1 click must disable node group");
            assert!(!this.state.group(grp_id).expect("group").enabled);
        })
        .unwrap();

    let node_grp_btn = vcx
        .debug_bounds("group-en-grp-1")
        .expect("group-en-grp-1 toggle bounds must exist");
    vcx.simulate_mouse_down(node_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(node_grp_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let snap = this.current_graph_snapshot().unwrap();
            let grp = snap.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert!(grp.enabled, "group-en-grp-1 click must enable node group");
            assert!(this.state.group(grp_id).expect("group").enabled);
        })
        .unwrap();

    // 5. Click node card OFF toggle (card-en-n-fx) -> enabled becomes true.
    let card_btn = vcx
        .debug_bounds("card-en-n-fx")
        .expect("card-en-n-fx toggle bounds must exist");
    vcx.simulate_mouse_down(card_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(card_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let snap = this.current_graph_snapshot().unwrap();
            let node = snap.nodes.iter().find(|n| n.id == "n-fx").unwrap();
            assert!(node.enabled, "card-en-n-fx click must enable node");
        })
        .unwrap();

    // 6. Select n-fx, disable it, then enable via inline-node-en, then disable and enable via node-en.
    window
        .update(&mut vcx, |this, _, cx| {
            this.node_editor_mut_for_test().select_node("n-fx");
            this.set_graph_node_enabled_with_undo("n-fx", false);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let inline_btn = vcx
        .debug_bounds("inline-node-en")
        .expect("inline-node-en toggle bounds must exist");
    vcx.simulate_mouse_down(inline_btn.center(), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(inline_btn.center(), MouseButton::Left, Default::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let snap = this.current_graph_snapshot().unwrap();
            let node = snap.nodes.iter().find(|n| n.id == "n-fx").unwrap();
            assert!(node.enabled, "inline-node-en click must enable node");
        })
        .unwrap();

    window
        .update(&mut vcx, |this, _, cx| {
            this.set_graph_node_enabled_with_undo("n-fx", false);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let insp_node_btn = vcx
        .debug_bounds("inline-node-en")
        .expect("inline-node-en toggle bounds must exist");
    vcx.simulate_mouse_down(
        insp_node_btn.center(),
        MouseButton::Left,
        Default::default(),
    );
    vcx.simulate_mouse_up(
        insp_node_btn.center(),
        MouseButton::Left,
        Default::default(),
    );
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let snap = this.current_graph_snapshot().unwrap();
            let node = snap.nodes.iter().find(|n| n.id == "n-fx").unwrap();
            assert!(node.enabled, "node-en click must enable node");
        })
        .unwrap();
}
