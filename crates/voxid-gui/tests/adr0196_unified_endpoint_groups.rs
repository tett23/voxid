//! Integration tests for root ADR 0196: unified endpoint groups,
//! sidebar/node-editor/waveform synchronization, conflict resolution modal UI,
//! top-bar badge persistence, non-blocking saves, and cross-namespace guards.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{TestAppContext, VisualTestContext};
use voxid::config::{
    AudioGraphConfig, ChannelGroup, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GroupKind, InputDevice, NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::edit::{ChannelReorderTarget, DeviceKind};
use voxid::engine::EngineError;
use voxid::fs as vfs;
use voxid::group_sync::{GroupConflictResolutionPlan, detect_group_sync_conflicts};
use voxid::ui_state::{CenterPaneMode, ReorderPlacement, WaveformScope};
use voxid_gui::app::{BridgeEffect, EscapeOutcome, OverlayKind, VoxidApp};
use voxid_gui::state_actions::{StateAction, reduce};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let n = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0196-{label}-{}-{}",
        std::process::id(),
        n
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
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

fn edge_cfg(from_node: &str, from_port: &str, to_node: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_node.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_node.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn clean_base_config() -> VoxidConfig {
    VoxidConfig {
        inputs: vec![
            InputDevice::new("in-1", "Mic 1"),
            InputDevice::new("in-2", "Mic 2"),
        ],
        outputs: vec![
            OutputDevice::new("out-1", "Virtual Out 1"),
            OutputDevice::new("out-2", "Virtual Out 2"),
        ],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                node_cfg("in-1", GraphNodeKind::Input, Some("in-1"), 40.0, 60.0),
                node_cfg("in-2", GraphNodeKind::Input, Some("in-2"), 40.0, 180.0),
                node_cfg("n-gain", GraphNodeKind::GainPan, None, 320.0, 120.0),
                node_cfg("out-1", GraphNodeKind::Output, Some("out-1"), 600.0, 60.0),
                node_cfg("out-2", GraphNodeKind::Output, Some("out-2"), 600.0, 180.0),
            ],
            edges: vec![
                edge_cfg("in-1", "out", "n-gain", "in"),
                edge_cfg("in-2", "out", "n-gain", "in"),
                edge_cfg("n-gain", "out", "out-1", "in"),
                edge_cfg("n-gain", "out", "out-2", "in"),
            ],
            node_groups: Vec::new(),
        }),
        ..VoxidConfig::default()
    }
    .normalized()
}

fn conflicted_config() -> VoxidConfig {
    let mut cg_out = ChannelGroup::new("out-grp-1", "Out Group 1", GroupKind::Output);
    cg_out.member_ids = vec!["out-1".to_string(), "out-2".to_string()];
    cg_out.enabled = false;

    let mut cg_mic = ChannelGroup::new("grp-1", "Mic", GroupKind::Dca);
    cg_mic.member_ids = vec!["in-1".to_string()];
    cg_mic.enabled = true;

    VoxidConfig {
        inputs: vec![
            InputDevice::new("in-1", "Mic 1"),
            InputDevice::new("in-2", "Mic 2"),
        ],
        outputs: vec![
            OutputDevice::new("out-1", "Virtual Out 1"),
            OutputDevice::new("out-2", "Virtual Out 2"),
        ],
        groups: vec![cg_out, cg_mic],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                node_cfg("in-1", GraphNodeKind::Input, Some("in-1"), 40.0, 60.0),
                node_cfg("in-2", GraphNodeKind::Input, Some("in-2"), 40.0, 180.0),
                node_cfg("n-gain", GraphNodeKind::GainPan, None, 320.0, 120.0),
                node_cfg("out-1", GraphNodeKind::Output, Some("out-1"), 600.0, 60.0),
                node_cfg("out-2", GraphNodeKind::Output, Some("out-2"), 600.0, 180.0),
            ],
            edges: vec![
                edge_cfg("grp-3", "out", "grp-1", "in"),
                edge_cfg("grp-1", "out", "grp-4", "in"),
            ],
            node_groups: vec![
                NodeGroupConfig {
                    id: "grp-1".to_string(),
                    name: "Mic".to_string(),
                    node_ids: vec!["n-gain".to_string()],
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 300.0, y: 60.0 },
                },
                NodeGroupConfig {
                    id: "grp-3".to_string(),
                    name: "Group 4".to_string(),
                    node_ids: vec!["in-1".to_string()],
                    enabled: false,
                    bypass: false,
                    position: NodePosition { x: 20.0, y: 10.0 },
                },
                NodeGroupConfig {
                    id: "grp-4".to_string(),
                    name: "Group 4".to_string(),
                    node_ids: vec!["out-1".to_string(), "out-2".to_string()],
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 580.0, y: 10.0 },
                },
            ],
        }),
        ..VoxidConfig::default()
    }
    .normalized()
}

#[gpui::test]
fn adr0196_i2_a2_sidebar_and_node_editor_endpoint_groups_stay_synced_with_waveform(
    cx: &mut TestAppContext,
) {
    let dir = temp_dir("sync-waveform");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &clean_base_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.waveform_scope = WaveformScope::EnabledOnly;

            // Create Output endpoint group from selection -> must allocate "out-grp-1" / "Out Group 1".
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("out-1");
            this.node_editor_mut_for_test().toggle_node("out-2");
            assert!(this.create_node_group_from_selection(None));
            assert!(this.last_error.is_none());
            let cg = this
                .desired_config
                .groups
                .iter()
                .find(|g| g.id == "out-grp-1")
                .expect("Output group must be registered in VoxidConfig::groups");
            assert_eq!(cg.name, "Out Group 1");
            assert_eq!(cg.kind, GroupKind::Output);
            assert!(cg.enabled);

            // Toggle OFF from node editor -> syncs to sidebar and excludes out-1/out-2 from EnabledOnly waveform.
            assert!(this.set_node_group_enabled_with_undo("out-grp-1", false));
            assert!(!this.desired_config.groups[0].enabled);
            let visible_ids: Vec<String> = this
                .state
                .visible_waveform_channels()
                .into_iter()
                .map(|c| c.name.clone())
                .collect();
            assert!(!visible_ids.contains(&"Virtual Out 1".to_string()));
            assert!(!visible_ids.contains(&"Virtual Out 2".to_string()));

            // Rename from node editor -> updates sidebar name.
            assert!(this.rename_node_group_with_undo("out-grp-1", "Main Outs"));
            assert_eq!(this.desired_config.groups[0].name, "Main Outs");
            assert_eq!(
                this.desired_config.graph.as_ref().unwrap().node_groups[0].name,
                "Main Outs"
            );

            // Toggle back ON from sidebar -> syncs back to node editor and waveform.
            let out_gid = voxid::ui_state::GroupId(0);
            this.apply_group_enabled(out_gid, true);
            assert!(this.desired_config.graph.as_ref().unwrap().node_groups[0].enabled);
            let visible_after_on: Vec<String> = this
                .state
                .visible_waveform_channels()
                .into_iter()
                .map(|c| c.name.clone())
                .collect();
            assert!(visible_after_on.contains(&"Virtual Out 1".to_string()));

            // Remove out-1 via sidebar reorder_channel -> syncs node_group membership.
            let out1_cid = this
                .state
                .channels
                .iter()
                .find(|c| c.name == "Virtual Out 1")
                .unwrap()
                .id;
            this.reorder_channel(out1_cid, ReorderPlacement::Bottom, Some(None));
            assert!(this.last_error.is_none());
            assert_eq!(
                this.desired_config.groups[0].member_ids,
                vec!["out-2".to_string()]
            );
            assert_eq!(
                this.desired_config.graph.as_ref().unwrap().node_groups[0].node_ids,
                vec!["out-2".to_string()]
            );

            // Remove last member from node editor -> keeps empty endpoint-origin frame in both places.
            assert!(this.remove_node_from_group_with_undo("out-grp-1", "out-2"));
            assert!(
                this.desired_config
                    .groups
                    .iter()
                    .any(|g| g.id == "out-grp-1")
            );
            assert!(
                this.desired_config
                    .graph
                    .as_ref()
                    .unwrap()
                    .node_groups
                    .iter()
                    .any(|ng| ng.id == "out-grp-1" && ng.node_ids.is_empty())
            );

            // Single Undo restores out-2 into out-grp-1 in both namespaces.
            assert!(this.undo_config());
            assert_eq!(
                this.desired_config.groups[0].member_ids,
                vec!["out-2".to_string()]
            );
            assert_eq!(
                this.desired_config.graph.as_ref().unwrap().node_groups[0].node_ids,
                vec!["out-2".to_string()]
            );

            // Ungroup endpoint group -> deletes ChannelGroup + node group frame + group edges.
            assert!(this.ungroup_node_group_with_undo("out-grp-1"));
            assert!(this.desired_config.groups.is_empty());
            assert!(
                this.desired_config
                    .graph
                    .as_ref()
                    .unwrap()
                    .node_groups
                    .is_empty()
            );

            // Undo ungroup restores both ChannelGroup and node group projection.
            assert!(this.undo_config());
            assert!(
                this.desired_config
                    .groups
                    .iter()
                    .any(|g| g.id == "out-grp-1")
            );
            assert!(
                this.desired_config
                    .graph
                    .as_ref()
                    .unwrap()
                    .node_groups
                    .iter()
                    .any(|ng| ng.id == "out-grp-1")
            );
            assert!(detect_group_sync_conflicts(&this.desired_config).is_empty());

            // Single node delete removes ONLY node_id, keeping ChannelGroup and its member_ids.
            this.node_editor_mut_for_test().clear_selection();
            this.state.graph_selection = Some(voxid::ui_state::GraphSelectionTarget::GraphNode(
                "out-2".to_string(),
            ));
            this.delete_selected_graph_target();
            assert!(
                this.desired_config
                    .groups
                    .iter()
                    .any(|g| g.id == "out-grp-1")
            );
            assert!(
                this.desired_config.groups[0]
                    .member_ids
                    .contains(&"out-2".to_string())
            );
            assert!(
                this.desired_config
                    .graph
                    .as_ref()
                    .unwrap()
                    .node_groups
                    .iter()
                    .any(|ng| ng.id == "out-grp-1" && ng.node_ids.is_empty())
            );
            assert!(detect_group_sync_conflicts(&this.desired_config).is_empty());

            cx.notify();
        })
        .unwrap();
}

#[gpui::test]
fn adr0196_i3_i4_a3_conflict_modal_opens_on_load_persists_badge_on_escape_and_resolves_with_undo(
    cx: &mut TestAppContext,
) {
    let dir = temp_dir("conflict-modal");
    let cfg_path = dir.join("config.toml");
    let bad_cfg = conflicted_config();
    vfs::save_config(&cfg_path, &bad_cfg).unwrap();
    let expected_count = detect_group_sync_conflicts(&bad_cfg).len();
    assert!(expected_count > 0);

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1. Startup opened GroupSyncConflict without silently overwriting desired_config.
    window
        .update(&mut vcx, |this, _, _cx| {
            assert_eq!(this.active_overlay_kind(), OverlayKind::GroupSyncConflict);
            assert_eq!(this.group_sync_conflict_count(), expected_count);
            assert!(!detect_group_sync_conflicts(&this.desired_config).is_empty());
        })
        .unwrap();
    assert!(vcx.debug_bounds("group-sync-conflict-modal").is_some());

    // 2. Escape dismisses modal temporarily; top-bar badge stays visible with >= 24px height.
    window
        .update(&mut vcx, |this, _, cx| {
            assert_eq!(this.handle_escape_key(), EscapeOutcome::ClosedOverlay);
            assert_eq!(this.active_overlay_kind(), OverlayKind::None);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let badge_bounds = vcx
        .debug_bounds("group-sync-conflict-badge")
        .expect("top-bar conflict badge must stay visible after Escape");
    let badge_h: f32 = badge_bounds.size.height.into();
    assert!(
        badge_h >= 24.0,
        "group-sync-conflict-badge height ({badge_h}) must be >= 24.0 px"
    );

    // 3. Non-group edits (e.g. gain change) and SaveConfigNow are NOT blocked while conflicts remain.
    window
        .update(&mut vcx, |this, _, _cx| {
            assert!(this.dispatch_action(StateAction::SetInputGainDb {
                id: "in-1".to_string(),
                gain_db: -3.0,
            }));
            assert!(this.dispatch_effect(BridgeEffect::SaveConfigNow));
            // Group edits ARE rejected while unresolved conflicts exist.
            assert!(!this.dispatch_with_undo(StateAction::CreateChannelGroup {
                id: "grp-99".to_string(),
                name: "Blocked".to_string(),
                kind: GroupKind::Dca,
                member_ids: Vec::new(),
            }));
            assert!(this.last_error.is_some());
            this.last_error = None;
        })
        .unwrap();

    // 4. Re-open modal and apply resolution -> clears conflicts, removes badge, saves config, and supports Undo.
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_group_sync_conflict_modal();
            assert_eq!(this.active_overlay_kind(), OverlayKind::GroupSyncConflict);
            assert!(
                this.apply_group_sync_resolution(GroupConflictResolutionPlan::ApplySidebarAsSource)
            );
            assert_eq!(this.active_overlay_kind(), OverlayKind::None);
            assert_eq!(this.group_sync_conflict_count(), 0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("group-sync-conflict-badge").is_none());

    // Persisted file has zero conflicts.
    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!(detect_group_sync_conflicts(&saved).is_empty());

    // Undo restores the conflicted config in memory.
    window
        .update(&mut vcx, |this, _, _cx| {
            assert!(this.undo_config());
            assert_eq!(this.group_sync_conflict_count(), expected_count);
        })
        .unwrap();

    // External reload with conflicted TOML re-opens the modal without silent overwrite.
    let raw_bad = bad_cfg.to_toml_string().unwrap();
    window
        .update(&mut vcx, |this, _, _cx| {
            // Clear back to resolved first so external reload represents a real change.
            assert!(this.redo_config());
            assert_eq!(this.group_sync_conflict_count(), 0);
            let _outcome = this.apply_external_config_str_for_test(&raw_bad);
            assert_eq!(this.active_overlay_kind(), OverlayKind::GroupSyncConflict);
            assert_eq!(this.group_sync_conflict_count(), expected_count);
        })
        .unwrap();
}

#[gpui::test]
fn adr0196_i1_i6_a4_rejects_dsp_drop_into_endpoint_empty_and_series_collision(
    cx: &mut TestAppContext,
) {
    let dir = temp_dir("reject-collisions");
    let cfg_path = dir.join("config.toml");
    let mut cfg = clean_base_config();
    let mut out_cg = ChannelGroup::new("out-grp-1", "Empty Out", GroupKind::Output);
    out_cg.member_ids = Vec::new();
    cfg.groups.push(out_cg);
    cfg.graph
        .as_mut()
        .unwrap()
        .node_groups
        .push(NodeGroupConfig {
            id: "out-grp-1".to_string(),
            name: "Empty Out".to_string(),
            node_ids: Vec::new(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 400.0, y: 260.0 },
        });
    vfs::save_config(&cfg_path, &cfg).unwrap();

    // Pure reducer rejects creating a Series group that collides with ChannelGroup ID or name.
    let mut colliding_id_graph = cfg.graph.clone().unwrap();
    colliding_id_graph.node_groups.push(NodeGroupConfig {
        id: "grp-series".to_string(),
        name: "Empty Out".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 200.0, y: 200.0 },
    });
    let err = reduce(
        &cfg,
        StateAction::SetGraph {
            graph: colliding_id_graph,
        },
    )
    .unwrap_err();
    assert!(matches!(err, EngineError::InvalidConfig(_)));

    // Pure reducer rejects ReorderChannel with group change when conflicts exist, while allowing display-order-only reorder.
    let bad_cfg = conflicted_config();
    let err = reduce(
        &bad_cfg,
        StateAction::ReorderChannel {
            direction: DeviceKind::Input,
            source_id: "in-2".to_string(),
            target: ChannelReorderTarget::Top,
            target_group_id: Some(Some("grp-1".to_string())),
        },
    )
    .unwrap_err();
    assert!(matches!(err, EngineError::InvalidConfig(_)));
    let ok = reduce(
        &bad_cfg,
        StateAction::ReorderChannel {
            direction: DeviceKind::Input,
            source_id: "in-2".to_string(),
            target: ChannelReorderTarget::Top,
            target_group_id: None,
        },
    );
    assert!(ok.is_ok());

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);

    window
        .update(&mut vcx, |this, _, _cx| {
            // Endpoint-origin empty output group rejects DSP node drop (GainPan).
            assert!(!this.add_node_to_group_with_undo("out-grp-1", "n-gain"));
            assert!(this.last_error.is_some());
            this.last_error = None;

            // Endpoint-origin empty output group rejects Input node drop.
            assert!(!this.add_node_to_group_with_undo("out-grp-1", "in-1"));
            assert!(this.last_error.is_some());
            this.last_error = None;

            // Creating a Series group with a duplicate name is rejected.
            this.node_editor_mut_for_test().clear_selection();
            this.node_editor_mut_for_test().toggle_node("n-gain");
            assert!(!this.create_node_group_from_selection(Some("Empty Out")));
            assert!(this.last_error.is_some());
            assert_eq!(this.desired_config.groups.len(), 1);
            this.last_error = None;

            // Valid Series group succeeds without entering VoxidConfig::groups.
            assert!(this.create_node_group_from_selection(Some("FX Chain")));
            assert_eq!(this.desired_config.groups.len(), 1);
            assert!(detect_group_sync_conflicts(&this.desired_config).is_empty());
        })
        .unwrap();
}

#[gpui::test]
fn adr0196_modal_scrolls_many_conflicts_inside_card_bounds(cx: &mut TestAppContext) {
    let dir = temp_dir("modal-overflow");
    let cfg_path = dir.join("config.toml");
    let mut cfg = clean_base_config();
    // Add many mismatched endpoint groups so the table height exceeds modal max height.
    for i in 1..=14 {
        let dev_id = format!("in-many-{i}");
        let node_id = format!("node-in-many-{i}");
        cfg.inputs
            .push(InputDevice::new(dev_id.clone(), format!("Mic {i}")));
        cfg.graph.as_mut().unwrap().nodes.push(node_cfg(
            &node_id,
            GraphNodeKind::Input,
            Some(&dev_id),
            40.0,
            100.0 + i as f32 * 20.0,
        ));
        let id = format!("grp-many-{i}");
        let mut cg = ChannelGroup::new(id.clone(), format!("Group {i}"), GroupKind::Dca);
        cg.enabled = true;
        cg.member_ids = vec![dev_id];
        cfg.groups.push(cg);
        cfg.graph
            .as_mut()
            .unwrap()
            .node_groups
            .push(NodeGroupConfig {
                id,
                name: format!("Other Name {i}"),
                node_ids: vec![node_id],
                enabled: false,
                bypass: false,
                position: NodePosition {
                    x: 100.0,
                    y: 100.0 + i as f32 * 20.0,
                },
            });
    }
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _cx| {
            assert_eq!(this.active_overlay_kind(), OverlayKind::GroupSyncConflict);
            assert!(this.group_sync_conflict_count() >= 13);
        })
        .unwrap();

    let modal_bounds = vcx
        .debug_bounds("group-sync-conflict-modal")
        .expect("group-sync-conflict-modal bounds");
    let scroll_bounds = vcx
        .debug_bounds("group-sync-conflict-rows-scroll")
        .expect("group-sync-conflict-rows-scroll bounds");
    let apply_sidebar = vcx
        .debug_bounds("group-sync-apply-sidebar")
        .expect("group-sync-apply-sidebar bounds");
    let dismiss_later = vcx
        .debug_bounds("group-sync-dismiss-later")
        .expect("group-sync-dismiss-later bounds");

    assert!(
        scroll_bounds.bottom() <= modal_bounds.bottom(),
        "scroll area bottom {:?} exceeded modal bottom {:?}",
        scroll_bounds.bottom(),
        modal_bounds.bottom()
    );
    assert!(
        apply_sidebar.bottom() <= modal_bounds.bottom(),
        "apply button bottom {:?} exceeded modal bottom {:?}",
        apply_sidebar.bottom(),
        modal_bounds.bottom()
    );
    assert!(
        dismiss_later.bottom() <= modal_bounds.bottom(),
        "dismiss button bottom {:?} exceeded modal bottom {:?}",
        dismiss_later.bottom(),
        modal_bounds.bottom()
    );
    assert!(
        f32::from(modal_bounds.size.height) <= 680.5,
        "modal height {} exceeded 680px cap",
        f32::from(modal_bounds.size.height)
    );
}

#[gpui::test]
fn adr0196_row_buttons_apply_immediately_and_remove_item_without_batch_button(
    cx: &mut TestAppContext,
) {
    let dir = temp_dir("instant-row-apply");
    let cfg_path = dir.join("config.toml");
    let bad_cfg = conflicted_config();
    vfs::save_config(&cfg_path, &bad_cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let initial_count = window
        .update(&mut vcx, |this, _, _cx| {
            assert_eq!(this.active_overlay_kind(), OverlayKind::GroupSyncConflict);
            this.group_sync_conflict_count()
        })
        .unwrap();
    assert!(initial_count >= 2);
    assert!(
        vcx.debug_bounds("group-sync-apply-per-conflict").is_none(),
        "batch apply-per-conflict button must be removed"
    );

    // Clicking a single conflict row button removes that conflict immediately while keeping modal open if others remain.
    let btn_bounds = vcx
        .debug_bounds("group-sync-choice-reassign-0")
        .or_else(|| vcx.debug_bounds("group-sync-choice-sidebar-0"))
        .expect("row 0 button bounds");
    vcx.simulate_click(btn_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();

    let after_one = window
        .update(&mut vcx, |this, _, _cx| this.group_sync_conflict_count())
        .unwrap();
    assert!(
        after_one < initial_count,
        "expected conflict count to shrink after single click: before={initial_count}, after={after_one}"
    );

    // Continue clicking row 0 until all conflicts are cleared and the modal closes automatically.
    for _ in 0..32 {
        let count = window
            .update(&mut vcx, |this, _, _cx| this.group_sync_conflict_count())
            .unwrap();
        if count == 0 {
            break;
        }
        let next_btn = vcx
            .debug_bounds("group-sync-choice-reassign-0")
            .or_else(|| vcx.debug_bounds("group-sync-choice-sidebar-0"))
            .expect("remaining row 0 button bounds");
        vcx.simulate_click(next_btn.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
    }

    window
        .update(&mut vcx, |this, _, _cx| {
            let remaining = detect_group_sync_conflicts(&this.desired_config);
            assert_eq!(
                remaining.len(),
                0,
                "remaining conflicts: {remaining:#?}, last_error={:?}",
                this.last_error
            );
            assert_ne!(this.active_overlay_kind(), OverlayKind::GroupSyncConflict);
        })
        .unwrap();

    let saved = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!(detect_group_sync_conflicts(&saved).is_empty());
}
