//! Tests for root ADR 0196: single-source-of-truth endpoint group synchronization,
//! conflict detection (all 7 kinds), conflict resolution (all 3 plans), and
//! cross-namespace unique ID/name allocation.

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, ChannelGroup, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GroupKind, InputDevice, NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::EngineError;
use voxid::group_sync::{
    ConflictResolution, GroupConflictResolutionPlan, GroupSyncConflictKind, GroupSyncError,
    detect_group_sync_conflicts, next_unique_group_id, next_unique_group_name,
    resolve_group_sync_conflicts, sync_endpoint_groups_from_channel_groups,
    validate_group_sync_invariants,
};

fn make_node(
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

fn make_edge(from_node: &str, from_port: &str, to_node: &str, to_port: &str) -> GraphEdgeConfig {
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

fn make_channel_group(
    id: &str,
    name: &str,
    kind: GroupKind,
    member_ids: &[&str],
    enabled: bool,
    mute: bool,
) -> ChannelGroup {
    let mut g = ChannelGroup::new(id, name, kind);
    g.member_ids = member_ids.iter().map(|s| (*s).to_string()).collect();
    g.enabled = enabled;
    g.mute = mute;
    g
}

fn make_node_group(
    id: &str,
    name: &str,
    node_ids: &[&str],
    enabled: bool,
    position: NodePosition,
) -> NodeGroupConfig {
    NodeGroupConfig {
        id: id.to_string(),
        name: name.to_string(),
        node_ids: node_ids.iter().map(|s| (*s).to_string()).collect(),
        enabled,
        bypass: false,
        position,
    }
}

/// Builds a config mirroring the 4 real-world conflicts documented in root ADR 0196.
fn build_conflicted_real_world_config() -> VoxidConfig {
    let mut cfg = VoxidConfig {
        inputs: vec![
            InputDevice::new("in-4", "Mic Main"),
            InputDevice::new("in-5", "BGM"),
            InputDevice::new("in-6", "Alert"),
            InputDevice::new("in-7", "Mic Backup"),
            InputDevice::new("se-queue-1", "SE Deck"),
        ],
        outputs: vec![
            OutputDevice::new("out-3", "Virtual Out 1"),
            OutputDevice::new("out-4", "Virtual Out 2"),
        ],
        groups: vec![
            make_channel_group(
                "out-grp-1",
                "Out Group 1",
                GroupKind::Output,
                &["out-3", "out-4"],
                false,
                false,
            ),
            make_channel_group(
                "grp-1",
                "Mic",
                GroupKind::Dca,
                &["in-4", "in-7"],
                true,
                false,
            ),
            make_channel_group(
                "grp-2",
                "BGM-SE",
                GroupKind::Dca,
                &["in-5", "in-6", "se-queue-1"],
                false,
                false,
            ),
        ],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                make_node("in-in-4", GraphNodeKind::Input, Some("in-4"), 100.0, 100.0),
                make_node("in-in-7", GraphNodeKind::Input, Some("in-7"), 100.0, 200.0),
                make_node("in-in-5", GraphNodeKind::Input, Some("in-5"), 100.0, 320.0),
                make_node("in-in-6", GraphNodeKind::Input, Some("in-6"), 100.0, 420.0),
                make_node(
                    "in-se-queue-1",
                    GraphNodeKind::Input,
                    Some("se-queue-1"),
                    100.0,
                    520.0,
                ),
                make_node("node-comp-1", GraphNodeKind::Compressor, None, 380.0, 150.0),
                make_node(
                    "out-out-3",
                    GraphNodeKind::Output,
                    Some("out-3"),
                    660.0,
                    100.0,
                ),
                make_node(
                    "out-out-4",
                    GraphNodeKind::Output,
                    Some("out-4"),
                    660.0,
                    200.0,
                ),
            ],
            edges: vec![
                make_edge("grp-3", "out", "grp-1", "in"),
                make_edge("grp-1", "out", "grp-4", "in"),
            ],
            node_groups: vec![
                make_node_group(
                    "grp-1",
                    "Mic",
                    &["node-comp-1"],
                    true,
                    NodePosition { x: 360.0, y: 80.0 },
                ),
                make_node_group(
                    "grp-2",
                    "BGM-SE",
                    &[],
                    true,
                    NodePosition { x: 80.0, y: 260.0 },
                ),
                make_node_group(
                    "grp-3",
                    "Group 4",
                    &["in-in-4", "in-in-7"],
                    false,
                    NodePosition { x: 82.0, y: 34.0 },
                ),
                make_node_group(
                    "grp-4",
                    "Group 4",
                    &["out-out-3", "out-out-4"],
                    true,
                    NodePosition { x: 642.0, y: 34.0 },
                ),
            ],
        }),
        ..VoxidConfig::default()
    };
    cfg = cfg.normalized();
    cfg
}

#[test]
fn adr0196_i3_a1_detects_all_seven_group_sync_conflict_kinds() {
    // Empty config and `graph == None` report zero conflicts (including no MissingEndpointProjection).
    let mut empty = VoxidConfig::default();
    assert!(detect_group_sync_conflicts(&empty).is_empty());
    empty.inputs.push(InputDevice::new("in-1", "Mic"));
    empty.groups.push(make_channel_group(
        "grp-1",
        "Mic Group",
        GroupKind::Dca,
        &["in-1"],
        true,
        false,
    ));
    empty.graph = None;
    assert!(
        detect_group_sync_conflicts(&empty).is_empty(),
        "graph == None must not emit MissingEndpointProjection"
    );

    let cfg = build_conflicted_real_world_config();
    let conflicts = detect_group_sync_conflicts(&cfg);
    assert!(!conflicts.is_empty());

    let has_kind = |k: GroupSyncConflictKind| conflicts.iter().any(|c| c.kind == k);
    assert!(has_kind(GroupSyncConflictKind::IdCollisionWithDspGroup));
    assert!(has_kind(GroupSyncConflictKind::DuplicateGroupName));
    assert!(has_kind(GroupSyncConflictKind::EnabledMismatch));
    assert!(has_kind(GroupSyncConflictKind::MembershipMismatch));
    assert!(has_kind(GroupSyncConflictKind::NameMismatch));
    assert!(has_kind(GroupSyncConflictKind::OrphanEndpointNodeGroup));
    assert!(has_kind(GroupSyncConflictKind::MissingEndpointProjection));

    // Output group mismatch lists affected waveform channel names.
    let out_enabled = conflicts
        .iter()
        .find(|c| {
            c.kind == GroupSyncConflictKind::EnabledMismatch
                && c.sidebar_group.as_ref().map(|g| g.id.as_str()) == Some("out-grp-1")
        })
        .expect("expected out-grp-1 EnabledMismatch");
    assert_eq!(
        out_enabled.affected_waveform_channels,
        vec!["Virtual Out 1".to_string(), "Virtual Out 2".to_string()]
    );

    // Detection order is deterministic across repeated calls.
    assert_eq!(conflicts, detect_group_sync_conflicts(&cfg));
}

#[test]
fn adr0196_i1_i4_i6_a1_resolves_conflicts_under_all_three_plans() {
    let cfg = build_conflicted_real_world_config();

    // 1. ApplySidebarAsSource
    let sidebar_resolved =
        resolve_group_sync_conflicts(&cfg, &GroupConflictResolutionPlan::ApplySidebarAsSource)
            .expect("sidebar resolution should succeed");
    assert!(detect_group_sync_conflicts(&sidebar_resolved).is_empty());
    let g_sidebar = sidebar_resolved.graph.as_ref().unwrap();
    // grp-1 Series was reassigned away from grp-1, and never added to VoxidConfig::groups.
    let series_ng = g_sidebar
        .node_groups
        .iter()
        .find(|ng| ng.node_ids.contains(&"node-comp-1".to_string()))
        .expect("Series group must be preserved");
    assert_ne!(series_ng.id, "grp-1");
    assert!(!sidebar_resolved.groups.iter().any(|g| g.id == series_ng.id));
    // grp-2 absorbed in-in-5, in-in-6, in-se-queue-1 with sidebar enabled=false.
    let grp2_ng = g_sidebar
        .node_groups
        .iter()
        .find(|ng| ng.id == "grp-2")
        .unwrap();
    assert_eq!(grp2_ng.node_ids.len(), 3);
    assert!(!grp2_ng.enabled);
    // out-grp-1 projected from sidebar with enabled=false, orphan grp-4 removed.
    let out_ng = g_sidebar
        .node_groups
        .iter()
        .find(|ng| ng.id == "out-grp-1")
        .unwrap();
    assert!(!out_ng.enabled);
    assert!(!g_sidebar.node_groups.iter().any(|ng| ng.id == "grp-4"));
    assert!(!g_sidebar.node_groups.iter().any(|ng| ng.id == "grp-3"));

    // 2. ApplyNodeEditorAsSource
    let node_resolved =
        resolve_group_sync_conflicts(&cfg, &GroupConflictResolutionPlan::ApplyNodeEditorAsSource)
            .expect("node editor resolution should succeed");
    assert!(detect_group_sync_conflicts(&node_resolved).is_empty());
    let g_node = node_resolved.graph.as_ref().unwrap();
    // Series group was reassigned and never added to VoxidConfig::groups.
    let series_ng_2 = g_node
        .node_groups
        .iter()
        .find(|ng| ng.node_ids.contains(&"node-comp-1".to_string()))
        .expect("Series group must be preserved");
    assert_ne!(series_ng_2.id, "grp-1");
    assert!(!node_resolved.groups.iter().any(|g| g.id == series_ng_2.id));
    // grp-2 had empty node_ids in node editor: ChannelGroup kept, member_ids cleared, enabled=true.
    let grp2_cg = node_resolved
        .groups
        .iter()
        .find(|g| g.id == "grp-2")
        .expect("grp-2 ChannelGroup must be retained");
    assert!(grp2_cg.member_ids.is_empty());
    assert!(grp2_cg.enabled);
    assert!(!grp2_cg.mute);
    // Paired out-grp-1 took node editor enabled=true.
    let out_cg = node_resolved
        .groups
        .iter()
        .find(|g| g.id == "out-grp-1")
        .expect("out-grp-1 ChannelGroup must remain");
    assert!(out_cg.enabled);
    // MissingEndpointProjection is generated rather than deleting ChannelGroup.
    let mut missing_only = VoxidConfig {
        inputs: vec![InputDevice::new("in-1", "Mic 1")],
        groups: vec![make_channel_group(
            "grp-1",
            "Mic Solo",
            GroupKind::Dca,
            &["in-1"],
            true,
            false,
        )],
        graph: Some(AudioGraphConfig {
            nodes: vec![make_node(
                "in-in-1",
                GraphNodeKind::Input,
                Some("in-1"),
                50.0,
                50.0,
            )],
            edges: Vec::new(),
            node_groups: Vec::new(),
        }),
        ..VoxidConfig::default()
    };
    missing_only = missing_only.normalized();
    let missing_resolved = resolve_group_sync_conflicts(
        &missing_only,
        &GroupConflictResolutionPlan::ApplyNodeEditorAsSource,
    )
    .expect("missing projection should be created, not deleted");
    assert!(missing_resolved.groups.iter().any(|g| g.id == "grp-1"));
    assert!(
        missing_resolved
            .graph
            .as_ref()
            .unwrap()
            .node_groups
            .iter()
            .any(|ng| ng.id == "grp-1")
    );
    assert!(detect_group_sync_conflicts(&missing_resolved).is_empty());

    // 3. ApplyPerConflict
    let conflicts = detect_group_sync_conflicts(&cfg);
    let mut choices: Vec<(String, ConflictResolution)> = Vec::new();
    for c in &conflicts {
        let choice = match c.kind {
            GroupSyncConflictKind::IdCollisionWithDspGroup
            | GroupSyncConflictKind::DuplicateGroupName => {
                ConflictResolution::ReassignCollidingDspOrNodeGroup
            }
            GroupSyncConflictKind::EnabledMismatch
                if c.sidebar_group.as_ref().map(|g| g.id.as_str()) == Some("out-grp-1") =>
            {
                ConflictResolution::UseNodeEditor
            }
            _ => ConflictResolution::UseSidebar,
        };
        choices.push((c.conflict_id.clone(), choice));
    }
    let per_resolved = resolve_group_sync_conflicts(
        &cfg,
        &GroupConflictResolutionPlan::ApplyPerConflict(choices),
    )
    .expect("per-conflict resolution should succeed");
    assert!(detect_group_sync_conflicts(&per_resolved).is_empty());
    // Selected override applied to out-grp-1 only.
    assert!(
        per_resolved
            .groups
            .iter()
            .find(|g| g.id == "out-grp-1")
            .unwrap()
            .enabled
    );
    assert!(
        !per_resolved
            .groups
            .iter()
            .find(|g| g.id == "grp-2")
            .unwrap()
            .enabled
    );
}

#[test]
fn adr0196_i5_a1_unique_group_id_and_name_skip_both_namespaces() {
    let mut cfg = VoxidConfig {
        groups: vec![
            make_channel_group("grp-1", "Group 3", GroupKind::Dca, &[], true, false),
            make_channel_group(
                "out-grp-1",
                "Out Group 1",
                GroupKind::Output,
                &[],
                true,
                false,
            ),
        ],
        graph: Some(AudioGraphConfig {
            nodes: Vec::new(),
            edges: Vec::new(),
            node_groups: vec![
                make_node_group(
                    "grp-2",
                    "Group 1",
                    &[],
                    true,
                    NodePosition { x: 0.0, y: 0.0 },
                ),
                make_node_group(
                    "grp-4",
                    "Group 2",
                    &[],
                    true,
                    NodePosition { x: 0.0, y: 0.0 },
                ),
                make_node_group(
                    "grp-5",
                    "group 4",
                    &[],
                    true,
                    NodePosition { x: 0.0, y: 0.0 },
                ),
            ],
        }),
        ..VoxidConfig::default()
    };

    assert_eq!(next_unique_group_id(&cfg, "grp-"), "grp-3");
    assert_eq!(next_unique_group_id(&cfg, "out-grp-"), "out-grp-2");
    assert_eq!(next_unique_group_name(&cfg, "Group"), "Group 5");
    assert_eq!(next_unique_group_name(&cfg, "Out Group"), "Out Group 2");

    // Repeated allocations after insertion never collide.
    let id1 = next_unique_group_id(&cfg, "grp-");
    let name1 = next_unique_group_name(&cfg, "Group");
    cfg.groups.push(make_channel_group(
        &id1,
        &name1,
        GroupKind::Dca,
        &[],
        true,
        false,
    ));
    assert_eq!(next_unique_group_id(&cfg, "grp-"), "grp-6");
    assert_eq!(next_unique_group_name(&cfg, "Group"), "Group 6");
}

#[test]
fn adr0196_i1_i6_a4_rejects_cross_namespace_collision_and_orphan_endpoint_edit() {
    // 1. Conflicted config fails validate_group_sync_invariants -> EngineError::InvalidConfig.
    let cfg = build_conflicted_real_world_config();
    let err = validate_group_sync_invariants(&cfg).expect_err("must reject unresolved conflicts");
    assert!(matches!(err, GroupSyncError::UnresolvedConflictRemains(_)));
    let engine_err: EngineError = err.into();
    assert!(matches!(engine_err, EngineError::InvalidConfig(_)));

    // 2. sync_endpoint_groups_from_channel_groups leaves graph == None untouched.
    let mut no_graph = VoxidConfig {
        inputs: vec![InputDevice::new("in-1", "Mic")],
        groups: vec![make_channel_group(
            "grp-1",
            "Mic Group",
            GroupKind::Dca,
            &["in-1"],
            true,
            false,
        )],
        graph: None,
        ..VoxidConfig::default()
    };
    sync_endpoint_groups_from_channel_groups(&mut no_graph).unwrap();
    assert!(no_graph.graph.is_none());

    // 3. Preserves existing frame position and rewires joining member edges cleanly.
    let mut synced = VoxidConfig {
        inputs: vec![
            InputDevice::new("in-1", "Mic 1"),
            InputDevice::new("in-2", "Mic 2"),
        ],
        outputs: vec![OutputDevice::new("out-1", "Main")],
        groups: vec![make_channel_group(
            "grp-1",
            "Mics",
            GroupKind::Dca,
            &["in-1", "in-2"],
            true,
            false,
        )],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                make_node("in-in-1", GraphNodeKind::Input, Some("in-1"), 100.0, 120.0),
                make_node("in-in-2", GraphNodeKind::Input, Some("in-2"), 100.0, 220.0),
                make_node(
                    "out-out-1",
                    GraphNodeKind::Output,
                    Some("out-1"),
                    500.0,
                    120.0,
                ),
            ],
            edges: vec![
                make_edge("grp-1", "out", "out-out-1", "in"),
                make_edge("in-in-2", "out", "out-out-1", "in"),
            ],
            node_groups: vec![make_node_group(
                "grp-1",
                "Old Name",
                &["in-in-1"],
                false,
                NodePosition { x: 42.0, y: 77.0 },
            )],
        }),
        ..VoxidConfig::default()
    };
    sync_endpoint_groups_from_channel_groups(&mut synced).unwrap();
    let g = synced.graph.as_ref().unwrap();
    let ng = g.node_groups.iter().find(|n| n.id == "grp-1").unwrap();
    assert_eq!(ng.position, NodePosition { x: 42.0, y: 77.0 });
    assert_eq!(ng.name, "Mics");
    assert!(ng.enabled);
    assert_eq!(ng.node_ids, vec!["in-in-1", "in-in-2"]);
    // Edge from in-in-2 was rewired to grp-1.out and deduplicated.
    assert_eq!(g.edges.len(), 1);
    assert_eq!(g.edges[0].from.node_id, "grp-1");
    assert!(detect_group_sync_conflicts(&synced).is_empty());

    // 4. Reverse external edge on endpoint group port fails with ValidationFailed.
    let mut bad_edge = synced.clone();
    bad_edge
        .graph
        .as_mut()
        .unwrap()
        .edges
        .push(make_edge("out-out-1", "out", "grp-1", "in"));
    let err = sync_endpoint_groups_from_channel_groups(&mut bad_edge)
        .expect_err("reverse edge on InputEndpoint must fail");
    assert!(matches!(err, GroupSyncError::ValidationFailed(_)));

    // 5. Series group ID collision rejects sync_endpoint_groups_from_channel_groups.
    let mut series_collision = VoxidConfig {
        groups: vec![make_channel_group(
            "grp-1",
            "Mic",
            GroupKind::Dca,
            &[],
            true,
            false,
        )],
        graph: Some(AudioGraphConfig {
            nodes: vec![make_node(
                "n-comp",
                GraphNodeKind::Compressor,
                None,
                0.0,
                0.0,
            )],
            edges: Vec::new(),
            node_groups: vec![make_node_group(
                "grp-1",
                "DSP",
                &["n-comp"],
                true,
                NodePosition { x: 0.0, y: 0.0 },
            )],
        }),
        ..VoxidConfig::default()
    };
    let err = sync_endpoint_groups_from_channel_groups(&mut series_collision)
        .expect_err("Series collision must fail sync");
    assert!(matches!(
        err,
        GroupSyncError::InvalidGroupKindForNodeSync { .. }
    ));
}
