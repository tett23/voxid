//! Integration tests for ADR 0098 node editor group frame drag-move, Undo/persistence,
//! member node reorder drag, minimum width header layout, and port-to-member non-overlap
//! (docs/adr/0098-node-editor-drag-move-group.md).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext, point, px};
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, InputDevice, NodeGroupConfig, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::node_editor::compute_group_bounds;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0098-{label}-{}-{n}", std::process::id()));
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
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    (window, vcx, cfg_path, dir)
}

fn config_with_empty_group() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 700.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: Vec::new(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 260.0, y: 120.0 },
        }],
    });
    cfg.normalized()
}

fn config_with_two_member_group(group_name: &str) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 120.0),
            node_cfg("n-gain", GraphNodeKind::GainPan, None, 278.0, 186.0),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, 278.0, 260.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 700.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: group_name.to_string(),
            node_ids: vec!["n-gain".to_string(), "n-comp".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 260.0, y: 120.0 },
        }],
    });
    cfg.normalized()
}

#[gpui::test]
fn adr0098_i2_group_drag_mouseup_commits_and_pushes_undo(cx: &mut gpui::TestAppContext) {
    let (window, mut vcx, cfg_path, dir) = setup_app(cx, "i2-drag-undo", config_with_empty_group());

    let frame_bounds = vcx
        .debug_bounds("node-group-frame-grp-1")
        .expect("group frame bounds");
    let start_pt = frame_bounds.center();

    // 1. Click without moving: position unchanged, no Undo entry added.
    vcx.simulate_mouse_move(start_pt, None, Modifiers::default());
    vcx.simulate_mouse_down(start_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(start_pt, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            let snap = this.current_graph_snapshot().unwrap();
            assert_eq!(
                snap.node_groups[0].position,
                NodePosition { x: 260.0, y: 120.0 }
            );
            assert!(!this.undo_config(), "click without move must not push undo");
        })
        .unwrap();

    // 2. Drag to new position and mouse_up: commits, persists, and pushes 1 Undo step.
    // Re-read bounds after step 1 because selecting the group may shift toolbar/canvas layout.
    let drag_frame_bounds = vcx
        .debug_bounds("node-group-frame-grp-1")
        .expect("group frame bounds after select");
    let drag_start = drag_frame_bounds.center();
    let end_pt = drag_start + point(px(64.0), px(64.0));
    vcx.simulate_mouse_move(drag_start, None, Modifiers::default());
    vcx.simulate_mouse_down(drag_start, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(end_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(end_pt, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            let snap = this.current_graph_snapshot().unwrap();
            let pos = snap.node_groups[0].position;
            assert!((pos.x - 320.0).abs() <= 16.0);
            assert!((pos.y - 176.0).abs() <= 16.0);
            assert_ne!(pos, NodePosition { x: 260.0, y: 120.0 });

            // Persisted on disk
            let saved = vfs::load_config(&cfg_path).unwrap();
            assert_eq!(saved.unwrap().graph.unwrap().node_groups[0].position, pos);

            // Undo restores previous position
            assert!(this.undo_config());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            let snap = this.current_graph_snapshot().unwrap();
            assert_eq!(
                snap.node_groups[0].position,
                NodePosition { x: 260.0, y: 120.0 }
            );
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0098_i3_member_node_drag_reorders_within_group(cx: &mut gpui::TestAppContext) {
    let (window, mut vcx, _cfg_path, dir) = setup_app(
        cx,
        "i3-member-reorder",
        config_with_two_member_group("Group 1"),
    );

    let gain_bounds = vcx
        .debug_bounds("graph-node-n-gain")
        .expect("n-gain bounds");
    let comp_bounds = vcx
        .debug_bounds("graph-node-n-comp")
        .expect("n-comp bounds");

    let start_pt = point(
        gain_bounds.origin.x + px(16.0),
        gain_bounds.origin.y + px(4.0),
    );
    let end_pt = point(start_pt.x, comp_bounds.origin.y + px(24.0));

    vcx.simulate_mouse_move(start_pt, None, Modifiers::default());
    vcx.simulate_mouse_down(start_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(end_pt, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(end_pt, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            assert!(
                this.last_error.is_none(),
                "last_error: {:?}",
                this.last_error
            );
            let snap = this.current_graph_snapshot().unwrap();
            let grp = &snap.node_groups[0];
            assert_eq!(grp.position, NodePosition { x: 260.0, y: 120.0 });
            let n_comp = snap.nodes.iter().find(|n| n.id == "n-comp").unwrap();
            let n_gain = snap.nodes.iter().find(|n| n.id == "n-gain").unwrap();
            assert_eq!(
                grp.node_ids,
                vec!["n-comp".to_string(), "n-gain".to_string()],
                "gain={:?}, comp={:?}, gain_bounds={:?}, comp_bounds={:?}",
                n_gain.position,
                n_comp.position,
                gain_bounds,
                comp_bounds,
            );
            assert!(n_comp.position.y < n_gain.position.y);
            assert!((n_comp.position.x - n_gain.position.x).abs() < 0.01);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0098_i4_a4_group_header_fits_within_min_width(cx: &mut gpui::TestAppContext) {
    let long_name = "Very Long Group Name For Layout Test";
    let (window, mut vcx, _cfg_path, dir) = setup_app(
        cx,
        "i4-header-width",
        config_with_two_member_group(long_name),
    );

    window
        .update(&mut vcx, |this, _, _| {
            let snap = this.current_graph_snapshot().unwrap();
            let bounds = compute_group_bounds(&snap.node_groups[0], &snap.nodes).unwrap();
            assert!(
                bounds.2 >= 260.0,
                "group width must be >= 260.0, got {}",
                bounds.2
            );
        })
        .unwrap();

    let frame = vcx
        .debug_bounds("node-group-frame-grp-1")
        .expect("group frame bounds");
    let bypass = vcx
        .debug_bounds("group-byp-grp-1")
        .expect("series group BYP button bounds");
    assert!(vcx.debug_bounds("group-en-grp-1").is_none());
    let ungroup = vcx
        .debug_bounds("group-ungroup-grp-1")
        .expect("group Ungroup button bounds");

    let frame_right: f32 = (frame.origin.x + frame.size.width).into();
    let bypass_right: f32 = (bypass.origin.x + bypass.size.width).into();
    let ungroup_right: f32 = (ungroup.origin.x + ungroup.size.width).into();

    assert!(bypass_right <= frame_right, "BYP button overflowed frame");
    assert!(
        ungroup_right <= frame_right,
        "Ungroup button ({ungroup_right}) overflowed frame right ({frame_right})"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0235_i2_a1_group_ports_do_not_overlap_first_member(cx: &mut gpui::TestAppContext) {
    let (_window, mut vcx, _cfg_path, dir) = setup_app(
        cx,
        "i5-ports-nonoverlap",
        config_with_two_member_group("Group 1"),
    );

    let port_in = vcx
        .debug_bounds("port-group-in-grp-1")
        .expect("port-group-in bounds");
    let port_out = vcx
        .debug_bounds("port-group-out-grp-1")
        .expect("port-group-out bounds");
    let first_member = vcx
        .debug_bounds("graph-node-n-gain")
        .expect("first member node bounds");

    let port_in_bottom: f32 = (port_in.origin.y + port_in.size.height).into();
    let port_out_bottom: f32 = (port_out.origin.y + port_out.size.height).into();
    let first_member_top: f32 = first_member.origin.y.into();

    assert!(
        port_in_bottom <= first_member_top,
        "port-in bottom ({port_in_bottom}) overlapped first member top ({first_member_top})"
    );
    assert!(
        port_out_bottom <= first_member_top,
        "port-out bottom ({port_out_bottom}) overlapped first member top ({first_member_top})"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0269_i1_a1_group_port_row_follows_its_header_at_each_zoom(cx: &mut gpui::TestAppContext) {
    let (window, mut vcx, _, _dir) = setup_app(cx, "divider", config_with_empty_group());
    for zoom in [1.0, 0.625] {
        window
            .update(&mut vcx, |this, _, cx| {
                this.layout_mut_for_test()
                    .edit_for_test(|config| config.graph_zoom = zoom);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let header = vcx
            .debug_bounds("group-header-grp-1")
            .expect("group header");
        let boundary = f32::from(header.origin.y + header.size.height);
        for id in ["port-group-in-grp-1", "port-group-out-grp-1"] {
            let port = vcx.debug_bounds(id).expect("group port");
            if vcx.debug_bounds("group-byp-grp-1").is_some() {
                assert!((f32::from(port.origin.y) - boundary).abs() <= 1.0);
            } else {
                assert_eq!(f32::from(port.size.height), 4.0);
                assert!(f32::from(port.origin.y) >= boundary);
            }
        }
    }
}
