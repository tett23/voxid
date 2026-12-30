//! Integration tests for ADR 0104: hide BYP buttons for in-group nodes,
//! and restore them when a node leaves the group
//! (docs/adr/0104-node-group-off-bypasses-remove-byp-button.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext, point};
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, InputDevice, NodeGroupConfig, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0104-{label}-{}-{n}", std::process::id()));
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

fn setup_app(
    cx: &mut gpui::TestAppContext,
    label: &str,
    cfg: VoxidConfig,
) -> (
    gpui::WindowHandle<VoxidApp>,
    VisualTestContext,
    PathBuf,
    PathBuf,
) {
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
    (window, vcx, cfg_path, dir)
}

fn config_with_grouped_and_standalone_nodes() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("n-grouped", GraphNodeKind::GainPan, None, 280.0, 186.0),
            node_cfg("n-free", GraphNodeKind::GainPan, None, 560.0, 120.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 820.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-grouped".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 260.0, y: 120.0 },
        }],
    });
    cfg
}

#[gpui::test]
fn adr0104_i4_a2_hide_byp_in_group_and_restore_on_ungroup(cx: &mut gpui::TestAppContext) {
    let (window, mut vcx, _cfg_path, _dir) = setup_app(
        cx,
        "hide-byp-in-group",
        config_with_grouped_and_standalone_nodes(),
    );

    // 1. In-group node cards hide BYP; standalone node cards show it.
    assert!(
        vcx.debug_bounds("card-en-n-grouped").is_some(),
        "in-group node ON/OFF button must be rendered"
    );
    assert!(
        vcx.debug_bounds("card-byp-n-grouped").is_none(),
        "in-group node card BYP button must not be rendered"
    );
    assert!(
        vcx.debug_bounds("card-byp-n-free").is_some(),
        "standalone node card BYP button must be rendered"
    );

    // 2. Select in-group node: inline panel and right inspector must hide BYP.
    window
        .update(&mut vcx, |this, _, cx| {
            this.node_editor_mut_for_test().select_node("n-grouped");
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("inline-node-byp").is_none());
    assert!(vcx.debug_bounds("node-byp").is_none());

    // Right-click in-group node: context menu must hide ctx-node-bypass.
    let grouped_bounds = vcx
        .debug_bounds("graph-node-n-grouped")
        .expect("n-grouped bounds");
    let grouped_center = point(
        grouped_bounds.origin.x + grouped_bounds.size.width * 0.5,
        grouped_bounds.origin.y + grouped_bounds.size.height * 0.5,
    );
    vcx.simulate_mouse_down(grouped_center, MouseButton::Right, Modifiers::default());
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("ctx-node-edit-params").is_some());
    assert!(vcx.debug_bounds("ctx-node-bypass").is_none());

    // 3. Select standalone node: inline panel, right inspector, and context menu must show BYP.
    window
        .update(&mut vcx, |this, _, cx| {
            this.node_editor_mut_for_test().select_node("n-free");
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("inline-node-byp").is_some());
    assert!(vcx.debug_bounds("node-byp").is_none());

    let free_bounds = vcx
        .debug_bounds("graph-node-n-free")
        .expect("n-free bounds");
    let free_center = point(
        free_bounds.origin.x + free_bounds.size.width * 0.5,
        free_bounds.origin.y + free_bounds.size.height * 0.5,
    );
    vcx.simulate_mouse_down(free_center, MouseButton::Right, Modifiers::default());
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("ctx-node-bypass").is_some());

    // 4. Remove n-grouped from group: all node BYP controls must reappear.
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.remove_node_from_group_with_undo("grp-1", "n-grouped"));
            this.node_editor_mut_for_test().select_node("n-grouped");
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("card-byp-n-grouped").is_some());
    assert!(vcx.debug_bounds("inline-node-byp").is_some());
    assert!(vcx.debug_bounds("node-byp").is_none());

    let grouped_bounds_after = vcx
        .debug_bounds("graph-node-n-grouped")
        .expect("n-grouped bounds after ungroup");
    let grouped_center_after = point(
        grouped_bounds_after.origin.x + grouped_bounds_after.size.width * 0.5,
        grouped_bounds_after.origin.y + grouped_bounds_after.size.height * 0.5,
    );
    vcx.simulate_mouse_down(
        grouped_center_after,
        MouseButton::Right,
        Modifiers::default(),
    );
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("ctx-node-bypass").is_some());
}

#[gpui::test]
fn adr0269_i2_i3_a2_series_group_header_and_menu_share_undoable_bypass(
    cx: &mut gpui::TestAppContext,
) {
    let mut cfg = config_with_grouped_and_standalone_nodes();
    let group = &mut cfg.graph.as_mut().unwrap().node_groups[0];
    group.enabled = false;
    group.bypass = true;
    let (window, mut vcx, _, _dir) = setup_app(cx, "series-byp", cfg);

    assert!(vcx.debug_bounds("group-en-grp-1").is_none());
    let swaps_before = window
        .read_with(&vcx, |this, _| {
            this.bridge().unwrap().structural_graph_swap_count()
        })
        .unwrap();
    let button = vcx.debug_bounds("group-byp-grp-1").expect("BYP button");
    vcx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    window
        .update(&mut vcx, |this, _, cx| {
            let graph = this.current_graph_snapshot().unwrap();
            assert!(graph.node_groups[0].enabled);
            assert!(!graph.node_groups[0].bypass);
            assert!(this.undo_config());
            let graph = this.current_graph_snapshot().unwrap();
            assert!(!graph.node_groups[0].enabled);
            assert!(graph.node_groups[0].bypass);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let title = vcx.debug_bounds("group-title-grp-1").expect("group title");
    vcx.simulate_mouse_down(title.center(), MouseButton::Right, Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("ctx-group-enable").is_none());
    let menu = vcx
        .debug_bounds("ctx-group-bypass")
        .expect("group BYP menu item");
    vcx.simulate_mouse_down(menu.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(menu.center(), MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().unwrap();
            assert!(graph.node_groups[0].enabled);
            assert!(!graph.node_groups[0].bypass);
        })
        .unwrap();

    let button = vcx.debug_bounds("group-byp-grp-1").expect("BYP button");
    vcx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().unwrap();
            assert!(graph.node_groups[0].enabled);
            assert!(graph.node_groups[0].bypass);
            assert_eq!(
                this.bridge().unwrap().structural_graph_swap_count(),
                swaps_before
            );
        })
        .unwrap();
}
