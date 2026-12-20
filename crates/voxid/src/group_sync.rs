//! Single-source-of-truth endpoint group synchronization, conflict detection,
//! conflict resolution, and cross-namespace unique ID/name allocation
//! (docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::config::{
    AudioGraphConfig, ChannelGroup, GraphNodeConfig, GraphNodeKind, GraphPortRef, GroupKind,
    NodeGroupConfig, NodeGroupKind, NodePosition, VoxidConfig, classify_node_group,
    default_group_position,
};
use crate::engine::EngineError;

/// Horizontal padding subtracted from the leftmost member node when creating a projected frame
/// (matches `voxid_gui::node_editor::GROUP_PAD_X`).
const GROUP_PAD_X: f32 = 18.0;
/// Top padding subtracted from the topmost member node when creating a projected frame
/// (matches `voxid_gui::node_editor::GROUP_PAD_TOP`).
const GROUP_PAD_TOP: f32 = 66.0;

/// Returns the canonical ID prefix for a channel group of the given `kind`.
#[must_use]
pub const fn group_id_prefix_for_kind(kind: GroupKind) -> &'static str {
    match kind {
        GroupKind::Output => "out-grp-",
        GroupKind::Dca | GroupKind::Link => "grp-",
    }
}

/// Returns the canonical display-name prefix for a channel group of the given `kind`.
#[must_use]
pub const fn group_name_prefix_for_kind(kind: GroupKind) -> &'static str {
    match kind {
        GroupKind::Output => "Out Group",
        GroupKind::Dca | GroupKind::Link => "Group",
    }
}

/// Kind of mismatch or collision between `VoxidConfig::groups` and `graph.node_groups`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GroupSyncConflictKind {
    IdCollisionWithDspGroup,
    DuplicateGroupName,
    EnabledMismatch,
    MembershipMismatch,
    NameMismatch,
    OrphanEndpointNodeGroup,
    MissingEndpointProjection,
}

impl GroupSyncConflictKind {
    /// Returns a concise human-readable label for UI display.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::IdCollisionWithDspGroup => "ID Collision (DSP)",
            Self::DuplicateGroupName => "Duplicate Name",
            Self::EnabledMismatch => "Enabled Mismatch",
            Self::MembershipMismatch => "Membership Mismatch",
            Self::NameMismatch => "Name Mismatch",
            Self::OrphanEndpointNodeGroup => "Orphan Node Group",
            Self::MissingEndpointProjection => "Missing Projection",
        }
    }
}

/// Summary snapshot of either a `ChannelGroup` or a `NodeGroupConfig` for UI diff tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSnapshotSummary {
    pub id: String,
    pub name: String,
    pub member_device_ids: Vec<String>,
    pub node_ids: Vec<String>,
    pub enabled: Option<bool>,
    pub kind_label: String,
}

/// A single deterministic conflict record reported by [`detect_group_sync_conflicts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSyncConflict {
    pub conflict_id: String,
    pub kind: GroupSyncConflictKind,
    pub sidebar_group: Option<GroupSnapshotSummary>,
    pub node_group: Option<GroupSnapshotSummary>,
    pub affected_waveform_channels: Vec<String>,
    pub summary: String,
}

/// Per-conflict resolution choice presented in the conflict resolution modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictResolution {
    UseSidebar,
    UseNodeEditor,
    /// Keeps the sidebar group's ID/name and assigns a fresh unique ID/name to the colliding group.
    ReassignCollidingDspOrNodeGroup,
}

/// Resolution plan passed to [`resolve_group_sync_conflicts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupConflictResolutionPlan {
    ApplySidebarAsSource,
    ApplyNodeEditorAsSource,
    ApplyPerConflict(Vec<(String, ConflictResolution)>),
}

/// Errors produced by endpoint group synchronization and invariant checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupSyncError {
    UnresolvedConflictRemains(Vec<GroupSyncConflictKind>),
    InvalidGroupKindForNodeSync { group_id: String },
    ValidationFailed(String),
}

impl fmt::Display for GroupSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnresolvedConflictRemains(kinds) => {
                let labels: Vec<&'static str> = kinds.iter().map(|k| k.label()).collect();
                write!(
                    f,
                    "unresolved group sync conflicts remain: {}",
                    labels.join(", ")
                )
            }
            Self::InvalidGroupKindForNodeSync { group_id } => {
                write!(
                    f,
                    "group `{group_id}` cannot be synchronized as an endpoint group due to incompatible node group kind"
                )
            }
            Self::ValidationFailed(msg) => write!(f, "group sync validation failed: {msg}"),
        }
    }
}

impl std::error::Error for GroupSyncError {}

impl From<GroupSyncError> for EngineError {
    fn from(err: GroupSyncError) -> Self {
        Self::InvalidConfig(err.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum NameEntrySource {
    Sidebar(String),
    NodeGroup(String),
}

#[derive(Debug, Clone)]
struct NameEntry {
    source: NameEntrySource,
    id: String,
    raw_name: String,
    norm_name: String,
    is_series_or_dsp_empty: bool,
    kind_label: String,
}

fn normalize_name(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

fn node_map_of(graph: &AudioGraphConfig) -> BTreeMap<&str, &GraphNodeConfig> {
    graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect()
}

fn channel_group_effective_enabled(cg: &ChannelGroup) -> bool {
    cg.enabled && !cg.mute
}

fn channel_group_kind_label(kind: GroupKind) -> String {
    match kind {
        GroupKind::Dca => "dca".to_string(),
        GroupKind::Link => "link".to_string(),
        GroupKind::Output => "output".to_string(),
    }
}

fn node_group_kind_label(kind: NodeGroupKind) -> String {
    match kind {
        NodeGroupKind::Empty => "empty".to_string(),
        NodeGroupKind::Series => "series".to_string(),
        NodeGroupKind::InputEndpoint => "input_endpoint".to_string(),
        NodeGroupKind::OutputEndpoint => "output_endpoint".to_string(),
    }
}

fn summarize_channel_group(cg: &ChannelGroup) -> GroupSnapshotSummary {
    GroupSnapshotSummary {
        id: cg.id.clone(),
        name: cg.name.clone(),
        member_device_ids: cg.member_ids.clone(),
        node_ids: Vec::new(),
        enabled: Some(channel_group_effective_enabled(cg)),
        kind_label: channel_group_kind_label(cg.kind),
    }
}

fn endpoint_device_ids_for_node_group(
    ng: &NodeGroupConfig,
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
) -> Vec<String> {
    let mut devices = BTreeSet::new();
    for nid in &ng.node_ids {
        if let Some(node) = node_map.get(nid.as_str())
            && matches!(node.kind, GraphNodeKind::Input | GraphNodeKind::Output)
            && let Some(ref dev_id) = node.device_id
        {
            devices.insert(dev_id.clone());
        }
    }
    devices.into_iter().collect()
}

fn summarize_node_group(
    ng: &NodeGroupConfig,
    kind: NodeGroupKind,
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
) -> GroupSnapshotSummary {
    GroupSnapshotSummary {
        id: ng.id.clone(),
        name: ng.name.clone(),
        member_device_ids: endpoint_device_ids_for_node_group(ng, node_map),
        node_ids: ng.node_ids.clone(),
        enabled: Some(ng.enabled),
        kind_label: node_group_kind_label(kind),
    }
}

fn graph_backed_device_set_for_channel_group(
    cg: &ChannelGroup,
    graph: &AudioGraphConfig,
) -> BTreeSet<String> {
    let expected_kind = if cg.kind.is_output() {
        GraphNodeKind::Output
    } else {
        GraphNodeKind::Input
    };
    let available: BTreeSet<&str> = graph
        .nodes
        .iter()
        .filter(|n| n.kind == expected_kind)
        .filter_map(|n| n.device_id.as_deref())
        .collect();
    cg.member_ids
        .iter()
        .filter(|m| available.contains(m.as_str()))
        .cloned()
        .collect()
}

fn waveform_channel_names_for_device_ids(
    config: &VoxidConfig,
    is_output: bool,
    device_ids: &BTreeSet<String>,
) -> Vec<String> {
    let mut names = Vec::new();
    if is_output {
        for out in &config.outputs {
            if device_ids.contains(&out.id) {
                names.push(if out.name.is_empty() {
                    out.id.clone()
                } else {
                    out.name.clone()
                });
            }
        }
    } else {
        for inp in &config.inputs {
            if device_ids.contains(&inp.id) {
                names.push(if inp.name.is_empty() {
                    inp.id.clone()
                } else {
                    inp.name.clone()
                });
            }
        }
    }
    names
}

fn waveform_channels_for_channel_group(config: &VoxidConfig, cg: &ChannelGroup) -> Vec<String> {
    let device_ids: BTreeSet<String> = cg.member_ids.iter().cloned().collect();
    waveform_channel_names_for_device_ids(config, cg.kind.is_output(), &device_ids)
}

fn waveform_channels_for_node_group(
    config: &VoxidConfig,
    ng: &NodeGroupConfig,
    kind: NodeGroupKind,
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
) -> Vec<String> {
    let is_output = match kind {
        NodeGroupKind::OutputEndpoint => true,
        NodeGroupKind::InputEndpoint => false,
        NodeGroupKind::Empty | NodeGroupKind::Series => return Vec::new(),
    };
    let device_ids: BTreeSet<String> = endpoint_device_ids_for_node_group(ng, node_map)
        .into_iter()
        .collect();
    waveform_channel_names_for_device_ids(config, is_output, &device_ids)
}

fn merge_affected_channels(mut a: Vec<String>, b: Vec<String>) -> Vec<String> {
    let mut seen: BTreeSet<String> = a.iter().cloned().collect();
    for item in b {
        if seen.insert(item.clone()) {
            a.push(item);
        }
    }
    a
}

fn find_pair_candidate_channel_group<'a>(
    config: &'a VoxidConfig,
    graph: &AudioGraphConfig,
    ng: &NodeGroupConfig,
    ng_kind: NodeGroupKind,
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
    ng_by_id: &BTreeMap<&str, &NodeGroupConfig>,
) -> Option<&'a ChannelGroup> {
    let is_output = match ng_kind {
        NodeGroupKind::OutputEndpoint => true,
        NodeGroupKind::InputEndpoint => false,
        NodeGroupKind::Empty | NodeGroupKind::Series => return None,
    };
    let ng_devices: BTreeSet<String> = endpoint_device_ids_for_node_group(ng, node_map)
        .into_iter()
        .collect();
    if ng_devices.is_empty() {
        return None;
    }
    let mut candidates: Vec<&ChannelGroup> = config
        .groups
        .iter()
        .filter(|cg| {
            if cg.kind.is_output() != is_output {
                return false;
            }
            // Skip channel groups that already have a non-Series node group with matching ID.
            if let Some(existing_ng) = ng_by_id.get(cg.id.as_str())
                && classify_node_group(existing_ng, node_map).ok() != Some(NodeGroupKind::Series)
            {
                return false;
            }
            graph_backed_device_set_for_channel_group(cg, graph) == ng_devices
        })
        .collect();
    candidates.sort_by(|a, b| a.id.cmp(&b.id));
    candidates.into_iter().next()
}

fn sort_key(conflict: &GroupSyncConflict) -> (String, GroupSyncConflictKind, String) {
    let primary_id = conflict
        .sidebar_group
        .as_ref()
        .map(|g| g.id.clone())
        .or_else(|| conflict.node_group.as_ref().map(|g| g.id.clone()))
        .unwrap_or_else(|| conflict.conflict_id.clone());
    (primary_id, conflict.kind, conflict.conflict_id.clone())
}

/// Detects all 7 categories of endpoint group synchronization conflicts and cross-namespace
/// collisions deterministically without mutating `config`.
#[must_use]
pub fn detect_group_sync_conflicts(config: &VoxidConfig) -> Vec<GroupSyncConflict> {
    let mut conflicts = Vec::new();
    let cg_by_id: BTreeMap<&str, &ChannelGroup> =
        config.groups.iter().map(|g| (g.id.as_str(), g)).collect();

    // Check duplicate names within `config.groups` even when `config.graph` is None.
    let mut name_entries: Vec<NameEntry> = config
        .groups
        .iter()
        .map(|cg| NameEntry {
            source: NameEntrySource::Sidebar(cg.id.clone()),
            id: cg.id.clone(),
            raw_name: cg.name.clone(),
            norm_name: normalize_name(&cg.name),
            is_series_or_dsp_empty: false,
            kind_label: channel_group_kind_label(cg.kind),
        })
        .collect();

    let mut ng_kinds_by_id: BTreeMap<String, NodeGroupKind> = BTreeMap::new();

    if let Some(ref graph) = config.graph {
        let node_map = node_map_of(graph);
        let ng_by_id: BTreeMap<&str, &NodeGroupConfig> = graph
            .node_groups
            .iter()
            .map(|ng| (ng.id.as_str(), ng))
            .collect();

        for ng in &graph.node_groups {
            let kind = classify_node_group(ng, &node_map).unwrap_or(NodeGroupKind::Empty);
            ng_kinds_by_id.insert(ng.id.clone(), kind);
            let is_endpoint_origin_empty =
                kind == NodeGroupKind::Empty && cg_by_id.contains_key(ng.id.as_str());
            name_entries.push(NameEntry {
                source: NameEntrySource::NodeGroup(ng.id.clone()),
                id: ng.id.clone(),
                raw_name: ng.name.clone(),
                norm_name: normalize_name(&ng.name),
                is_series_or_dsp_empty: matches!(kind, NodeGroupKind::Series)
                    || (kind == NodeGroupKind::Empty && !is_endpoint_origin_empty),
                kind_label: node_group_kind_label(kind),
            });
        }

        // 1. ChannelGroup-centric checks (same-ID pairs, IdCollisionWithDspGroup, MissingEndpointProjection).
        for cg in &config.groups {
            let cg_summary = summarize_channel_group(cg);
            let cg_affected = waveform_channels_for_channel_group(config, cg);
            let cg_graph_devices = graph_backed_device_set_for_channel_group(cg, graph);

            match ng_by_id.get(cg.id.as_str()) {
                Some(ng) => {
                    let ng_kind = ng_kinds_by_id
                        .get(&ng.id)
                        .copied()
                        .unwrap_or(NodeGroupKind::Empty);
                    let ng_summary = summarize_node_group(ng, ng_kind, &node_map);
                    if ng_kind == NodeGroupKind::Series {
                        conflicts.push(GroupSyncConflict {
                            conflict_id: format!("id-collision:{}", cg.id),
                            kind: GroupSyncConflictKind::IdCollisionWithDspGroup,
                            sidebar_group: Some(cg_summary.clone()),
                            node_group: Some(ng_summary),
                            affected_waveform_channels: cg_affected.clone(),
                            summary: format!(
                                "Sidebar group `{}` collides with DSP Series node group `{}`",
                                cg.id, ng.id
                            ),
                        });
                        if !cg_graph_devices.is_empty() {
                            conflicts.push(GroupSyncConflict {
                                conflict_id: format!("missing-projection:{}", cg.id),
                                kind: GroupSyncConflictKind::MissingEndpointProjection,
                                sidebar_group: Some(cg_summary),
                                node_group: None,
                                affected_waveform_channels: cg_affected,
                                summary: format!(
                                    "Sidebar group `{}` has endpoint nodes but no endpoint node group projection",
                                    cg.id
                                ),
                            });
                        }
                    } else {
                        // Same-ID endpoint group (including endpoint-origin Empty frame).
                        let ng_devices: BTreeSet<String> =
                            endpoint_device_ids_for_node_group(ng, &node_map)
                                .into_iter()
                                .collect();
                        let ng_affected =
                            waveform_channels_for_node_group(config, ng, ng_kind, &node_map);
                        let affected = merge_affected_channels(cg_affected, ng_affected);

                        if cg_graph_devices != ng_devices {
                            conflicts.push(GroupSyncConflict {
                                conflict_id: format!("membership-mismatch:{}:{}", cg.id, ng.id),
                                kind: GroupSyncConflictKind::MembershipMismatch,
                                sidebar_group: Some(cg_summary.clone()),
                                node_group: Some(ng_summary.clone()),
                                affected_waveform_channels: affected.clone(),
                                summary: format!(
                                    "Group `{}` members differ between sidebar ({:?}) and node editor ({:?})",
                                    cg.id, cg_graph_devices, ng_devices
                                ),
                            });
                        }
                        if channel_group_effective_enabled(cg) != ng.enabled {
                            conflicts.push(GroupSyncConflict {
                                conflict_id: format!("enabled-mismatch:{}:{}", cg.id, ng.id),
                                kind: GroupSyncConflictKind::EnabledMismatch,
                                sidebar_group: Some(cg_summary.clone()),
                                node_group: Some(ng_summary.clone()),
                                affected_waveform_channels: affected.clone(),
                                summary: format!(
                                    "Group `{}` enabled state differs (sidebar={}, node_editor={})",
                                    cg.id,
                                    channel_group_effective_enabled(cg),
                                    ng.enabled
                                ),
                            });
                        }
                        if cg.name.trim() != ng.name.trim() {
                            conflicts.push(GroupSyncConflict {
                                conflict_id: format!("name-mismatch:{}:{}", cg.id, ng.id),
                                kind: GroupSyncConflictKind::NameMismatch,
                                sidebar_group: Some(cg_summary),
                                node_group: Some(ng_summary),
                                affected_waveform_channels: affected,
                                summary: format!(
                                    "Group `{}` name differs (sidebar=`{}`, node_editor=`{}`)",
                                    cg.id, cg.name, ng.name
                                ),
                            });
                        }
                    }
                }
                None => {
                    if !cg_graph_devices.is_empty() {
                        conflicts.push(GroupSyncConflict {
                            conflict_id: format!("missing-projection:{}", cg.id),
                            kind: GroupSyncConflictKind::MissingEndpointProjection,
                            sidebar_group: Some(cg_summary),
                            node_group: None,
                            affected_waveform_channels: cg_affected,
                            summary: format!(
                                "Sidebar group `{}` has endpoint nodes but no node group projection",
                                cg.id
                            ),
                        });
                    }
                }
            }
        }

        // 2. Orphan endpoint node groups (and pair-candidate comparisons).
        for ng in &graph.node_groups {
            if cg_by_id.contains_key(ng.id.as_str()) {
                continue;
            }
            let ng_kind = ng_kinds_by_id
                .get(&ng.id)
                .copied()
                .unwrap_or(NodeGroupKind::Empty);
            if !matches!(
                ng_kind,
                NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint
            ) {
                continue;
            }
            let ng_summary = summarize_node_group(ng, ng_kind, &node_map);
            let ng_affected = waveform_channels_for_node_group(config, ng, ng_kind, &node_map);
            let pair_candidate =
                find_pair_candidate_channel_group(config, graph, ng, ng_kind, &node_map, &ng_by_id);

            let cg_summary = pair_candidate.map(summarize_channel_group);
            let affected = match pair_candidate {
                Some(cg) => merge_affected_channels(
                    waveform_channels_for_channel_group(config, cg),
                    ng_affected,
                ),
                None => ng_affected,
            };

            conflicts.push(GroupSyncConflict {
                conflict_id: format!("orphan-endpoint:{}", ng.id),
                kind: GroupSyncConflictKind::OrphanEndpointNodeGroup,
                sidebar_group: cg_summary.clone(),
                node_group: Some(ng_summary.clone()),
                affected_waveform_channels: affected.clone(),
                summary: match pair_candidate {
                    Some(cg) => format!(
                        "Orphan endpoint node group `{}` matches devices of sidebar group `{}`",
                        ng.id, cg.id
                    ),
                    None => format!(
                        "Orphan endpoint node group `{}` has no matching sidebar channel group",
                        ng.id
                    ),
                },
            });

            if let Some(cg) = pair_candidate {
                if channel_group_effective_enabled(cg) != ng.enabled {
                    conflicts.push(GroupSyncConflict {
                        conflict_id: format!("enabled-mismatch:{}:{}", cg.id, ng.id),
                        kind: GroupSyncConflictKind::EnabledMismatch,
                        sidebar_group: cg_summary.clone(),
                        node_group: Some(ng_summary.clone()),
                        affected_waveform_channels: affected.clone(),
                        summary: format!(
                            "Paired groups `{}` (sidebar={}) and `{}` (node_editor={}) differ in enabled state",
                            cg.id,
                            channel_group_effective_enabled(cg),
                            ng.id,
                            ng.enabled
                        ),
                    });
                }
                if cg.name.trim() != ng.name.trim() {
                    conflicts.push(GroupSyncConflict {
                        conflict_id: format!("name-mismatch:{}:{}", cg.id, ng.id),
                        kind: GroupSyncConflictKind::NameMismatch,
                        sidebar_group: cg_summary,
                        node_group: Some(ng_summary),
                        affected_waveform_channels: affected,
                        summary: format!(
                            "Paired groups `{}` (`{}`) and `{}` (`{}`) differ in name",
                            cg.id, cg.name, ng.id, ng.name
                        ),
                    });
                }
            }
        }
    }

    // 3. DuplicateGroupName across distinct groups in both namespaces.
    let mut grouped_names: BTreeMap<String, Vec<NameEntry>> = BTreeMap::new();
    for entry in name_entries {
        if entry.norm_name.is_empty() {
            continue;
        }
        grouped_names
            .entry(entry.norm_name.clone())
            .or_default()
            .push(entry);
    }

    let node_map_opt = config.graph.as_ref().map(node_map_of);
    let ng_by_id_opt: Option<BTreeMap<&str, &NodeGroupConfig>> = config.graph.as_ref().map(|g| {
        g.node_groups
            .iter()
            .map(|ng| (ng.id.as_str(), ng))
            .collect()
    });

    for (norm_name, entries) in grouped_names {
        for i in 0..entries.len() {
            for j in (i + 1)..entries.len() {
                let a = &entries[i];
                let b = &entries[j];
                // Legitimate 1:1 projection pair sharing the exact same ID (excluding Series collisions).
                let is_projected_pair = a.id == b.id
                    && !a.is_series_or_dsp_empty
                    && !b.is_series_or_dsp_empty
                    && matches!(
                        (&a.source, &b.source),
                        (NameEntrySource::Sidebar(_), NameEntrySource::NodeGroup(_))
                            | (NameEntrySource::NodeGroup(_), NameEntrySource::Sidebar(_))
                    );
                if is_projected_pair {
                    continue;
                }

                let tag = |e: &NameEntry| match &e.source {
                    NameEntrySource::Sidebar(id) => format!("cg:{id}"),
                    NameEntrySource::NodeGroup(id) => format!("ng:{id}"),
                };
                let (sidebar_group, node_group, affected) = build_duplicate_name_context(
                    config,
                    a,
                    b,
                    &cg_by_id,
                    node_map_opt.as_ref(),
                    ng_by_id_opt.as_ref(),
                );
                let (left_tag, right_tag) = {
                    let ta = tag(a);
                    let tb = tag(b);
                    if ta <= tb { (ta, tb) } else { (tb, ta) }
                };
                conflicts.push(GroupSyncConflict {
                    conflict_id: format!("duplicate-name:{norm_name}:{left_tag}:{right_tag}"),
                    kind: GroupSyncConflictKind::DuplicateGroupName,
                    sidebar_group,
                    node_group,
                    affected_waveform_channels: affected,
                    summary: format!(
                        "Duplicate group name `{}` shared by `{}` ({}) and `{}` ({})",
                        a.raw_name.trim(),
                        a.id,
                        a.kind_label,
                        b.id,
                        b.kind_label
                    ),
                });
            }
        }
    }

    conflicts.sort_by_key(sort_key);
    conflicts
}

fn build_duplicate_name_context(
    config: &VoxidConfig,
    a: &NameEntry,
    b: &NameEntry,
    cg_by_id: &BTreeMap<&str, &ChannelGroup>,
    node_map_opt: Option<&BTreeMap<&str, &GraphNodeConfig>>,
    ng_by_id_opt: Option<&BTreeMap<&str, &NodeGroupConfig>>,
) -> (
    Option<GroupSnapshotSummary>,
    Option<GroupSnapshotSummary>,
    Vec<String>,
) {
    let mut sidebar = None;
    let mut node_grp = None;
    let mut affected = Vec::new();
    for entry in [a, b] {
        match &entry.source {
            NameEntrySource::Sidebar(id) => {
                if let Some(cg) = cg_by_id.get(id.as_str()) {
                    if sidebar.is_none() {
                        sidebar = Some(summarize_channel_group(cg));
                    }
                    affected = merge_affected_channels(
                        affected,
                        waveform_channels_for_channel_group(config, cg),
                    );
                }
            }
            NameEntrySource::NodeGroup(id) => {
                if let (Some(node_map), Some(ng_by_id)) = (node_map_opt, ng_by_id_opt)
                    && let Some(ng) = ng_by_id.get(id.as_str())
                {
                    let kind = classify_node_group(ng, node_map).unwrap_or(NodeGroupKind::Empty);
                    if node_grp.is_none() {
                        node_grp = Some(summarize_node_group(ng, kind, node_map));
                    }
                    affected = merge_affected_channels(
                        affected,
                        waveform_channels_for_node_group(config, ng, kind, node_map),
                    );
                }
            }
        }
    }
    (sidebar, node_grp, affected)
}

/// Validates that `config` has zero endpoint sync conflicts or cross-namespace collisions.
pub fn validate_group_sync_invariants(config: &VoxidConfig) -> Result<(), GroupSyncError> {
    let conflicts = detect_group_sync_conflicts(config);
    if conflicts.is_empty() {
        Ok(())
    } else {
        let mut kinds: Vec<GroupSyncConflictKind> = Vec::new();
        for c in conflicts {
            if !kinds.contains(&c.kind) {
                kinds.push(c.kind);
            }
        }
        Err(GroupSyncError::UnresolvedConflictRemains(kinds))
    }
}

/// Returns the smallest `format!("{prefix}{n}")` (`n >= 1`) unused in both `config.groups`
/// and `config.graph.node_groups`.
#[must_use]
pub fn next_unique_group_id(config: &VoxidConfig, prefix: &str) -> String {
    let mut used: BTreeSet<&str> = config.groups.iter().map(|g| g.id.as_str()).collect();
    if let Some(ref graph) = config.graph {
        for ng in &graph.node_groups {
            used.insert(ng.id.as_str());
        }
    }
    let mut n = 1usize;
    loop {
        let candidate = format!("{prefix}{n}");
        if !used.contains(candidate.as_str()) {
            return candidate;
        }
        n += 1;
    }
}

/// Returns the smallest `format!("{prefix} {n}")` (`n >= 1`) whose trimmed ASCII-lowercased form
/// is unused in both `config.groups` and `config.graph.node_groups`.
#[must_use]
pub fn next_unique_group_name(config: &VoxidConfig, prefix: &str) -> String {
    let mut used: BTreeSet<String> = config
        .groups
        .iter()
        .map(|g| normalize_name(&g.name))
        .collect();
    if let Some(ref graph) = config.graph {
        for ng in &graph.node_groups {
            used.insert(normalize_name(&ng.name));
        }
    }
    let mut n = 1usize;
    loop {
        let candidate = format!("{prefix} {n}");
        if !used.contains(&normalize_name(&candidate)) {
            return candidate;
        }
        n += 1;
    }
}

fn rewire_endpoint_group_edges(
    graph: &mut AudioGraphConfig,
    group_id: &str,
    is_output: bool,
    member_set: &BTreeSet<String>,
) -> Result<(), GroupSyncError> {
    // Reject reverse external edges attached to the group port.
    for edge in &graph.edges {
        if !is_output
            && edge.to.node_id == group_id
            && edge.from.node_id != group_id
            && !member_set.contains(&edge.from.node_id)
        {
            return Err(GroupSyncError::ValidationFailed(format!(
                "input endpoint group `{group_id}` cannot have incoming edge from `{}`",
                edge.from.node_id
            )));
        }
        if is_output
            && edge.from.node_id == group_id
            && edge.to.node_id != group_id
            && !member_set.contains(&edge.to.node_id)
        {
            return Err(GroupSyncError::ValidationFailed(format!(
                "output endpoint group `{group_id}` cannot have outgoing edge to `{}`",
                edge.to.node_id
            )));
        }
    }

    let mut next_edges = Vec::with_capacity(graph.edges.len());
    let mut seen_pairs: BTreeSet<(GraphPortRef, GraphPortRef)> = BTreeSet::new();
    for mut edge in graph.edges.drain(..) {
        let from_in = member_set.contains(&edge.from.node_id);
        let to_in = member_set.contains(&edge.to.node_id);
        let is_direct =
            (from_in && edge.to.node_id == group_id) || (edge.from.node_id == group_id && to_in);
        if is_direct || (from_in && to_in) {
            continue;
        }
        if !is_output && from_in && edge.from.port == "out" {
            edge.from = GraphPortRef {
                node_id: group_id.to_string(),
                port: "out".to_string(),
            };
        } else if is_output && to_in && edge.to.port == "in" {
            edge.to = GraphPortRef {
                node_id: group_id.to_string(),
                port: "in".to_string(),
            };
        }
        if edge.from.node_id == edge.to.node_id {
            continue;
        }
        if seen_pairs.insert((edge.from.clone(), edge.to.clone())) {
            next_edges.push(edge);
        }
    }
    graph.edges = next_edges;
    Ok(())
}

/// Deterministically projects `VoxidConfig::groups` onto `config.graph.node_groups`
/// for all endpoint groups while leaving `config.graph == None` untouched.
pub fn sync_endpoint_groups_from_channel_groups(
    config: &mut VoxidConfig,
) -> Result<(), GroupSyncError> {
    let Some(ref mut graph) = config.graph else {
        return Ok(());
    };

    let cg_ids: BTreeSet<String> = config.groups.iter().map(|g| g.id.clone()).collect();

    // First drop orphan endpoint groups (deleted channel groups) and their connected edges.
    let mut orphan_endpoint_ids: BTreeSet<String> = BTreeSet::new();
    {
        let node_map = node_map_of(graph);
        for ng in &graph.node_groups {
            if cg_ids.contains(&ng.id) {
                continue;
            }
            let kind = classify_node_group(ng, &node_map).unwrap_or(NodeGroupKind::Empty);
            if matches!(
                kind,
                NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint
            ) {
                orphan_endpoint_ids.insert(ng.id.clone());
            }
        }
    }
    if !orphan_endpoint_ids.is_empty() {
        graph
            .node_groups
            .retain(|ng| !orphan_endpoint_ids.contains(&ng.id));
        graph.edges.retain(|e| {
            !orphan_endpoint_ids.contains(&e.from.node_id)
                && !orphan_endpoint_ids.contains(&e.to.node_id)
        });
    }

    // Collect node lookup metadata once per snapshot.
    for cg in &config.groups {
        let is_output = cg.kind.is_output();
        let expected_node_kind = if is_output {
            GraphNodeKind::Output
        } else {
            GraphNodeKind::Input
        };
        let member_dev_set: BTreeSet<&str> = cg.member_ids.iter().map(String::as_str).collect();
        let mut matching_nodes: Vec<(String, NodePosition)> = graph
            .nodes
            .iter()
            .filter(|n| n.kind == expected_node_kind)
            .filter(|n| {
                n.device_id
                    .as_deref()
                    .is_some_and(|did| member_dev_set.contains(did))
            })
            .map(|n| (n.id.clone(), n.position))
            .collect();
        matching_nodes.sort_by(|a, b| {
            a.1.y
                .total_cmp(&b.1.y)
                .then_with(|| a.1.x.total_cmp(&b.1.x))
                .then_with(|| a.0.cmp(&b.0))
        });
        let matching_id_set: BTreeSet<String> =
            matching_nodes.iter().map(|(id, _)| id.clone()).collect();

        let existing_idx = graph.node_groups.iter().position(|ng| ng.id == cg.id);
        let projected_enabled = channel_group_effective_enabled(cg);

        if let Some(idx) = existing_idx {
            // Verify existing group is compatible (not Series and not opposite endpoint kind).
            {
                let node_map = node_map_of(graph);
                let existing = &graph.node_groups[idx];
                let existing_kind = classify_node_group(existing, &node_map)
                    .map_err(|e| GroupSyncError::ValidationFailed(e.to_string()))?;
                let expected_group_kind = if is_output {
                    NodeGroupKind::OutputEndpoint
                } else {
                    NodeGroupKind::InputEndpoint
                };
                if existing_kind != NodeGroupKind::Empty && existing_kind != expected_group_kind {
                    return Err(GroupSyncError::InvalidGroupKindForNodeSync {
                        group_id: cg.id.clone(),
                    });
                }
            }

            // Preserve existing order for retained members, then append newly joined nodes by (y, x, id).
            let existing_ids = graph.node_groups[idx].node_ids.clone();
            let mut next_node_ids: Vec<String> = existing_ids
                .into_iter()
                .filter(|id| matching_id_set.contains(id))
                .collect();
            let already_present: BTreeSet<String> = next_node_ids.iter().cloned().collect();
            for (nid, _) in &matching_nodes {
                if !already_present.contains(nid) {
                    next_node_ids.push(nid.clone());
                }
            }

            let ng = &mut graph.node_groups[idx];
            ng.name = cg.name.clone();
            ng.enabled = projected_enabled;
            ng.node_ids = next_node_ids;
            // Position is intentionally preserved for existing frames.
            if !matching_id_set.is_empty() {
                rewire_endpoint_group_edges(graph, &cg.id, is_output, &matching_id_set)?;
            }
        } else if !matching_nodes.is_empty() {
            let min_x = matching_nodes
                .iter()
                .map(|(_, p)| p.x)
                .fold(f32::INFINITY, f32::min);
            let min_y = matching_nodes
                .iter()
                .map(|(_, p)| p.y)
                .fold(f32::INFINITY, f32::min);
            let position = if min_x.is_finite() && min_y.is_finite() {
                NodePosition {
                    x: min_x - GROUP_PAD_X,
                    y: min_y - GROUP_PAD_TOP,
                }
            } else {
                default_group_position()
            };
            let node_ids: Vec<String> = matching_nodes.into_iter().map(|(id, _)| id).collect();
            graph.node_groups.push(NodeGroupConfig {
                id: cg.id.clone(),
                name: cg.name.clone(),
                node_ids,
                enabled: projected_enabled,
                bypass: false,
                position,
            });
            rewire_endpoint_group_edges(graph, &cg.id, is_output, &matching_id_set)?;
        }
    }

    Ok(())
}

fn rewrite_graph_group_id(graph: &mut AudioGraphConfig, old_id: &str, new_id: &str) {
    if let Some(ng) = graph.node_groups.iter_mut().find(|g| g.id == old_id) {
        ng.id = new_id.to_string();
    }
    for edge in &mut graph.edges {
        if edge.from.node_id == old_id {
            edge.from.node_id = new_id.to_string();
        }
        if edge.to.node_id == old_id {
            edge.to.node_id = new_id.to_string();
        }
    }
}

fn reassign_colliding_series_ids(config: &mut VoxidConfig) {
    let cg_ids: BTreeSet<String> = config.groups.iter().map(|g| g.id.clone()).collect();
    let colliding_ids: Vec<String> = {
        let Some(ref graph) = config.graph else {
            return;
        };
        let node_map = node_map_of(graph);
        let mut ids: Vec<String> = graph
            .node_groups
            .iter()
            .filter(|ng| {
                cg_ids.contains(&ng.id)
                    && classify_node_group(ng, &node_map).ok() == Some(NodeGroupKind::Series)
            })
            .map(|ng| ng.id.clone())
            .collect();
        ids.sort();
        ids
    };
    for old_id in colliding_ids {
        let new_id = next_unique_group_id(config, "grp-");
        if let Some(ref mut graph) = config.graph {
            rewrite_graph_group_id(graph, &old_id, &new_id);
        }
    }
}

fn remove_devices_from_other_groups(
    groups: &mut [ChannelGroup],
    keep_group_id: &str,
    is_output: bool,
    devices: &BTreeSet<String>,
) {
    for group in groups {
        if group.id != keep_group_id && group.kind.is_output() == is_output {
            group.member_ids.retain(|m| !devices.contains(m));
        }
    }
}

fn deduplicate_group_names(config: &mut VoxidConfig) {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut cg_indices: Vec<usize> = (0..config.groups.len()).collect();
    cg_indices.sort_by(|&a, &b| config.groups[a].id.cmp(&config.groups[b].id));
    for idx in cg_indices {
        let norm = normalize_name(&config.groups[idx].name);
        if !norm.is_empty() && seen.insert(norm) {
            continue;
        }
        let prefix = group_name_prefix_for_kind(config.groups[idx].kind);
        let new_name = next_unique_group_name(config, prefix);
        seen.insert(normalize_name(&new_name));
        config.groups[idx].name = new_name;
    }

    let cg_ids: BTreeSet<String> = config.groups.iter().map(|g| g.id.clone()).collect();
    let ng_ids_to_rename: Vec<String> = {
        let Some(ref graph) = config.graph else {
            return;
        };
        let mut indices: Vec<usize> = (0..graph.node_groups.len()).collect();
        indices.sort_by(|&a, &b| graph.node_groups[a].id.cmp(&graph.node_groups[b].id));
        let mut to_rename = Vec::new();
        for idx in indices {
            let ng = &graph.node_groups[idx];
            if cg_ids.contains(&ng.id) {
                // Projected endpoint group name will be overwritten by sync_endpoint_groups_from_channel_groups.
                continue;
            }
            let norm = normalize_name(&ng.name);
            if !norm.is_empty() && seen.insert(norm) {
                continue;
            }
            to_rename.push(ng.id.clone());
        }
        to_rename
    };
    for ng_id in ng_ids_to_rename {
        let new_name = next_unique_group_name(config, "Group");
        seen.insert(normalize_name(&new_name));
        if let Some(ref mut graph) = config.graph
            && let Some(ng) = graph.node_groups.iter_mut().find(|g| g.id == ng_id)
        {
            ng.name = new_name;
        }
    }
}

fn import_orphan_node_group_into_sidebar(
    config: &mut VoxidConfig,
    orphan_id: &str,
    overwrite_pair_fields: bool,
) {
    let Some(ref graph) = config.graph else {
        return;
    };
    let node_map = node_map_of(graph);
    let ng_by_id: BTreeMap<&str, &NodeGroupConfig> = graph
        .node_groups
        .iter()
        .map(|ng| (ng.id.as_str(), ng))
        .collect();
    let Some(ng) = ng_by_id.get(orphan_id).copied().cloned() else {
        return;
    };
    let ng_kind = classify_node_group(&ng, &node_map).unwrap_or(NodeGroupKind::Empty);
    let is_output = match ng_kind {
        NodeGroupKind::OutputEndpoint => true,
        NodeGroupKind::InputEndpoint => false,
        NodeGroupKind::Empty | NodeGroupKind::Series => return,
    };
    let devices: BTreeSet<String> = endpoint_device_ids_for_node_group(&ng, &node_map)
        .into_iter()
        .collect();
    let pair_id =
        find_pair_candidate_channel_group(config, graph, &ng, ng_kind, &node_map, &ng_by_id)
            .map(|cg| cg.id.clone());

    if let Some(target_cg_id) = pair_id {
        if overwrite_pair_fields
            && let Some(cg) = config.groups.iter_mut().find(|g| g.id == target_cg_id)
        {
            cg.name = ng.name.clone();
            cg.enabled = ng.enabled;
            if ng.enabled {
                cg.mute = false;
            }
        }
        if let Some(ref mut graph_mut) = config.graph {
            rewrite_graph_group_id(graph_mut, orphan_id, &target_cg_id);
        }
    } else {
        let mut new_cg = ChannelGroup::new(
            ng.id.clone(),
            ng.name.clone(),
            if is_output {
                GroupKind::Output
            } else {
                GroupKind::Dca
            },
        );
        new_cg.member_ids = devices.iter().cloned().collect();
        new_cg.enabled = ng.enabled;
        new_cg.mute = false;
        remove_devices_from_other_groups(&mut config.groups, &new_cg.id, is_output, &devices);
        config.groups.push(new_cg);
    }
}

fn apply_same_id_node_editor_membership(
    config: &mut VoxidConfig,
    group_id: &str,
    copy_name_and_enabled: bool,
) {
    let Some((is_output, ng_empty, ng_devices, non_graph_members, ng_name, ng_enabled)) = ({
        let Some(ref graph) = config.graph else {
            return;
        };
        let Some(cg) = config.groups.iter().find(|g| g.id == group_id) else {
            return;
        };
        let Some(ng) = graph.node_groups.iter().find(|g| g.id == group_id) else {
            return;
        };
        let node_map = node_map_of(graph);
        let ng_kind = classify_node_group(ng, &node_map).unwrap_or(NodeGroupKind::Empty);
        if ng_kind == NodeGroupKind::Series {
            return;
        }
        let is_output = cg.kind.is_output();
        let ng_devices: BTreeSet<String> = endpoint_device_ids_for_node_group(ng, &node_map)
            .into_iter()
            .collect();
        let graph_backed = graph_backed_device_set_for_channel_group(cg, graph);
        let non_graph_members: Vec<String> = cg
            .member_ids
            .iter()
            .filter(|m| !graph_backed.contains(*m))
            .cloned()
            .collect();
        Some((
            is_output,
            ng.node_ids.is_empty(),
            ng_devices,
            non_graph_members,
            ng.name.clone(),
            ng.enabled,
        ))
    }) else {
        return;
    };

    if ng_empty {
        if let Some(cg) = config.groups.iter_mut().find(|g| g.id == group_id) {
            cg.member_ids.clear();
            if copy_name_and_enabled {
                cg.name = ng_name;
                cg.enabled = ng_enabled;
                if ng_enabled {
                    cg.mute = false;
                }
            }
        }
    } else {
        remove_devices_from_other_groups(&mut config.groups, group_id, is_output, &ng_devices);
        if let Some(cg) = config.groups.iter_mut().find(|g| g.id == group_id) {
            let mut merged: Vec<String> = ng_devices.into_iter().collect();
            for m in non_graph_members {
                if !merged.contains(&m) {
                    merged.push(m);
                }
            }
            cg.member_ids = merged;
            if copy_name_and_enabled {
                cg.name = ng_name;
                cg.enabled = ng_enabled;
                if ng_enabled {
                    cg.mute = false;
                }
            }
        }
    }
}

/// Resolves endpoint group conflicts according to `plan` and guarantees that the resulting
/// configuration has zero remaining conflicts under [`detect_group_sync_conflicts`].
pub fn resolve_group_sync_conflicts(
    config: &VoxidConfig,
    plan: &GroupConflictResolutionPlan,
) -> Result<VoxidConfig, GroupSyncError> {
    let mut next = config.clone();

    match plan {
        GroupConflictResolutionPlan::ApplySidebarAsSource => {
            reassign_colliding_series_ids(&mut next);
            deduplicate_group_names(&mut next);
            sync_endpoint_groups_from_channel_groups(&mut next)?;
        }
        GroupConflictResolutionPlan::ApplyNodeEditorAsSource => {
            reassign_colliding_series_ids(&mut next);

            let same_id_non_series: Vec<String> = {
                if let Some(ref graph) = next.graph {
                    let node_map = node_map_of(graph);
                    let cg_ids: BTreeSet<&str> =
                        next.groups.iter().map(|g| g.id.as_str()).collect();
                    let mut ids: Vec<String> = graph
                        .node_groups
                        .iter()
                        .filter(|ng| {
                            cg_ids.contains(ng.id.as_str())
                                && classify_node_group(ng, &node_map).ok()
                                    != Some(NodeGroupKind::Series)
                        })
                        .map(|ng| ng.id.clone())
                        .collect();
                    ids.sort();
                    ids
                } else {
                    Vec::new()
                }
            };
            for gid in same_id_non_series {
                apply_same_id_node_editor_membership(&mut next, &gid, true);
            }

            let orphan_ids: Vec<String> = {
                if let Some(ref graph) = next.graph {
                    let node_map = node_map_of(graph);
                    let cg_ids: BTreeSet<&str> =
                        next.groups.iter().map(|g| g.id.as_str()).collect();
                    let mut ids: Vec<String> = graph
                        .node_groups
                        .iter()
                        .filter(|ng| {
                            !cg_ids.contains(ng.id.as_str())
                                && matches!(
                                    classify_node_group(ng, &node_map).ok(),
                                    Some(
                                        NodeGroupKind::InputEndpoint
                                            | NodeGroupKind::OutputEndpoint
                                    )
                                )
                        })
                        .map(|ng| ng.id.clone())
                        .collect();
                    ids.sort();
                    ids
                } else {
                    Vec::new()
                }
            };
            for orphan_id in orphan_ids {
                import_orphan_node_group_into_sidebar(&mut next, &orphan_id, true);
            }

            deduplicate_group_names(&mut next);
            sync_endpoint_groups_from_channel_groups(&mut next)?;
        }
        GroupConflictResolutionPlan::ApplyPerConflict(entries) => {
            let choices: BTreeMap<String, ConflictResolution> = entries.iter().cloned().collect();
            let conflicts = detect_group_sync_conflicts(config);

            // Always reassign colliding Series IDs first (Series can never be merged into ChannelGroup).
            reassign_colliding_series_ids(&mut next);

            // Apply field-level overrides before dropping or absorbing orphans.
            for conflict in &conflicts {
                let choice = choices
                    .get(&conflict.conflict_id)
                    .copied()
                    .unwrap_or(ConflictResolution::UseSidebar);
                match conflict.kind {
                    GroupSyncConflictKind::MembershipMismatch => {
                        if choice == ConflictResolution::UseNodeEditor
                            && let Some(ref sg) = conflict.sidebar_group
                        {
                            apply_same_id_node_editor_membership(&mut next, &sg.id, false);
                        }
                    }
                    GroupSyncConflictKind::EnabledMismatch => {
                        if choice == ConflictResolution::UseNodeEditor
                            && let (Some(sg), Some(ng)) =
                                (&conflict.sidebar_group, &conflict.node_group)
                            && let Some(enabled) = ng.enabled
                            && let Some(cg) = next.groups.iter_mut().find(|g| g.id == sg.id)
                        {
                            cg.enabled = enabled;
                            if enabled {
                                cg.mute = false;
                            }
                        }
                    }
                    GroupSyncConflictKind::NameMismatch => {
                        if choice == ConflictResolution::UseNodeEditor
                            && let (Some(sg), Some(ng)) =
                                (&conflict.sidebar_group, &conflict.node_group)
                            && let Some(cg) = next.groups.iter_mut().find(|g| g.id == sg.id)
                        {
                            cg.name = ng.name.clone();
                        }
                    }
                    GroupSyncConflictKind::OrphanEndpointNodeGroup => {
                        if choice == ConflictResolution::UseNodeEditor
                            && let Some(ref ng) = conflict.node_group
                        {
                            import_orphan_node_group_into_sidebar(&mut next, &ng.id, false);
                        }
                    }
                    GroupSyncConflictKind::IdCollisionWithDspGroup
                    | GroupSyncConflictKind::DuplicateGroupName
                    | GroupSyncConflictKind::MissingEndpointProjection => {}
                }
            }

            // Reassign any remaining duplicate names deterministically.
            deduplicate_group_names(&mut next);
            sync_endpoint_groups_from_channel_groups(&mut next)?;
        }
    }

    validate_group_sync_invariants(&next)?;
    Ok(next)
}

fn project_single_channel_group(
    config: &mut VoxidConfig,
    group_id: &str,
    preserve_meta: bool,
) -> Result<(), GroupSyncError> {
    let Some(cg) = config.groups.iter().find(|g| g.id == group_id).cloned() else {
        return Ok(());
    };
    let Some(ref mut graph) = config.graph else {
        return Ok(());
    };
    let is_output = cg.kind.is_output();
    let expected_node_kind = if is_output {
        GraphNodeKind::Output
    } else {
        GraphNodeKind::Input
    };
    let member_dev_set: BTreeSet<&str> = cg.member_ids.iter().map(String::as_str).collect();
    let mut matching_nodes: Vec<(String, NodePosition)> = graph
        .nodes
        .iter()
        .filter(|n| n.kind == expected_node_kind)
        .filter(|n| {
            n.device_id
                .as_deref()
                .is_some_and(|did| member_dev_set.contains(did))
        })
        .map(|n| (n.id.clone(), n.position))
        .collect();
    matching_nodes.sort_by(|a, b| {
        a.1.y
            .total_cmp(&b.1.y)
            .then_with(|| a.1.x.total_cmp(&b.1.x))
            .then_with(|| a.0.cmp(&b.0))
    });
    let matching_id_set: BTreeSet<String> =
        matching_nodes.iter().map(|(id, _)| id.clone()).collect();
    let existing_idx = graph.node_groups.iter().position(|ng| ng.id == cg.id);
    let projected_enabled = channel_group_effective_enabled(&cg);

    if let Some(idx) = existing_idx {
        {
            let node_map = node_map_of(graph);
            let existing = &graph.node_groups[idx];
            let existing_kind = classify_node_group(existing, &node_map)
                .map_err(|e| GroupSyncError::ValidationFailed(e.to_string()))?;
            let expected_group_kind = if is_output {
                NodeGroupKind::OutputEndpoint
            } else {
                NodeGroupKind::InputEndpoint
            };
            if existing_kind != NodeGroupKind::Empty && existing_kind != expected_group_kind {
                return Err(GroupSyncError::InvalidGroupKindForNodeSync {
                    group_id: cg.id.clone(),
                });
            }
        }
        let existing_ids = graph.node_groups[idx].node_ids.clone();
        let mut next_node_ids: Vec<String> = existing_ids
            .into_iter()
            .filter(|id| matching_id_set.contains(id))
            .collect();
        let already_present: BTreeSet<String> = next_node_ids.iter().cloned().collect();
        for (nid, _) in &matching_nodes {
            if !already_present.contains(nid) {
                next_node_ids.push(nid.clone());
            }
        }
        let ng = &mut graph.node_groups[idx];
        if !preserve_meta {
            ng.name = cg.name.clone();
            ng.enabled = projected_enabled;
        }
        ng.node_ids = next_node_ids;
        if !matching_id_set.is_empty() {
            rewire_endpoint_group_edges(graph, &cg.id, is_output, &matching_id_set)?;
        }
    } else if !matching_nodes.is_empty() {
        let min_x = matching_nodes
            .iter()
            .map(|(_, p)| p.x)
            .fold(f32::INFINITY, f32::min);
        let min_y = matching_nodes
            .iter()
            .map(|(_, p)| p.y)
            .fold(f32::INFINITY, f32::min);
        let position = if min_x.is_finite() && min_y.is_finite() {
            NodePosition {
                x: min_x - GROUP_PAD_X,
                y: min_y - GROUP_PAD_TOP,
            }
        } else {
            default_group_position()
        };
        let node_ids: Vec<String> = matching_nodes.into_iter().map(|(id, _)| id).collect();
        graph.node_groups.push(NodeGroupConfig {
            id: cg.id.clone(),
            name: cg.name.clone(),
            node_ids,
            enabled: projected_enabled,
            bypass: false,
            position,
        });
        rewire_endpoint_group_edges(graph, &cg.id, is_output, &matching_id_set)?;
    }
    Ok(())
}

/// Resolves a single conflict identified by `conflict_id` without modifying unrelated conflicts.
///
/// Other unresolved conflicts may remain in the returned configuration so callers can resolve
/// conflicts one click at a time and re-run [`detect_group_sync_conflicts`].
pub fn resolve_single_group_sync_conflict(
    config: &VoxidConfig,
    conflict_id: &str,
    resolution: ConflictResolution,
) -> Result<VoxidConfig, GroupSyncError> {
    let conflicts = detect_group_sync_conflicts(config);
    let Some(conflict) = conflicts.iter().find(|c| c.conflict_id == conflict_id) else {
        return Ok(config.clone());
    };
    let mut next = config.clone();

    match conflict.kind {
        GroupSyncConflictKind::IdCollisionWithDspGroup => {
            if let Some(ref ng) = conflict.node_group {
                let new_id = next_unique_group_id(&next, "grp-");
                if let Some(ref mut graph) = next.graph {
                    rewrite_graph_group_id(graph, &ng.id, &new_id);
                }
            }
        }
        GroupSyncConflictKind::DuplicateGroupName => {
            if let Some(ref ng) = conflict.node_group {
                // Check whether both colliding entries live in the graph namespace.
                let new_name = next_unique_group_name(&next, "Group");
                if let Some(ref mut graph) = next.graph
                    && let Some(target) = graph.node_groups.iter_mut().find(|g| g.id == ng.id)
                {
                    target.name = new_name;
                }
            } else if let Some(ref sg) = conflict.sidebar_group {
                let prefix = next
                    .groups
                    .iter()
                    .find(|g| g.id == sg.id)
                    .map(|g| group_name_prefix_for_kind(g.kind))
                    .unwrap_or("Group");
                let new_name = next_unique_group_name(&next, prefix);
                if let Some(target) = next.groups.iter_mut().find(|g| g.id == sg.id) {
                    target.name = new_name;
                }
            }
        }
        GroupSyncConflictKind::MissingEndpointProjection => {
            if let Some(ref sg) = conflict.sidebar_group {
                // If a colliding Series node group still occupies this ID, reassign it first.
                let has_series_collision = next.graph.as_ref().is_some_and(|graph| {
                    let node_map = node_map_of(graph);
                    graph.node_groups.iter().any(|ng| {
                        ng.id == sg.id
                            && classify_node_group(ng, &node_map).ok()
                                == Some(NodeGroupKind::Series)
                    })
                });
                if has_series_collision {
                    let new_id = next_unique_group_id(&next, "grp-");
                    if let Some(ref mut graph) = next.graph {
                        rewrite_graph_group_id(graph, &sg.id, &new_id);
                    }
                }
                // If a paired orphan endpoint node group already holds this sidebar group's nodes,
                // absorb it under `sg.id` instead of creating a duplicate-membership group.
                let paired_orphan_id = next.graph.as_ref().and_then(|graph| {
                    let cg = next.groups.iter().find(|g| g.id == sg.id)?;
                    let node_map = node_map_of(graph);
                    let ng_by_id: BTreeMap<&str, &NodeGroupConfig> = graph
                        .node_groups
                        .iter()
                        .map(|ng| (ng.id.as_str(), ng))
                        .collect();
                    let cg_ids: BTreeSet<&str> =
                        next.groups.iter().map(|g| g.id.as_str()).collect();
                    graph.node_groups.iter().find_map(|ng| {
                        if cg_ids.contains(ng.id.as_str()) {
                            return None;
                        }
                        let kind = classify_node_group(ng, &node_map).ok()?;
                        if !matches!(
                            kind,
                            NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint
                        ) {
                            return None;
                        }
                        let candidate = find_pair_candidate_channel_group(
                            &next, graph, ng, kind, &node_map, &ng_by_id,
                        )?;
                        (candidate.id == cg.id).then(|| ng.id.clone())
                    })
                });
                if let Some(orphan_id) = paired_orphan_id
                    && let Some(ref mut graph) = next.graph
                {
                    rewrite_graph_group_id(graph, &orphan_id, &sg.id);
                }
                project_single_channel_group(&mut next, &sg.id, false)?;
            }
        }
        GroupSyncConflictKind::OrphanEndpointNodeGroup => {
            if let Some(ref ng) = conflict.node_group {
                match resolution {
                    ConflictResolution::UseNodeEditor => {
                        import_orphan_node_group_into_sidebar(&mut next, &ng.id, false);
                        let target_cg_id = next
                            .graph
                            .as_ref()
                            .and_then(|g| g.node_groups.iter().find(|g| g.id == ng.id))
                            .map(|g| g.id.clone());
                        if let Some(gid) = target_cg_id {
                            project_single_channel_group(&mut next, &gid, true)?;
                        }
                    }
                    ConflictResolution::UseSidebar
                    | ConflictResolution::ReassignCollidingDspOrNodeGroup => {
                        if let Some(ref mut graph) = next.graph {
                            let orphan_id = ng.id.clone();
                            graph.node_groups.retain(|g| g.id != orphan_id);
                            graph.edges.retain(|e| {
                                e.from.node_id != orphan_id && e.to.node_id != orphan_id
                            });
                        }
                    }
                }
            }
        }
        GroupSyncConflictKind::MembershipMismatch => {
            if let Some(ref sg) = conflict.sidebar_group {
                match resolution {
                    ConflictResolution::UseNodeEditor => {
                        apply_same_id_node_editor_membership(&mut next, &sg.id, false);
                        project_single_channel_group(&mut next, &sg.id, true)?;
                    }
                    ConflictResolution::UseSidebar
                    | ConflictResolution::ReassignCollidingDspOrNodeGroup => {
                        project_single_channel_group(&mut next, &sg.id, true)?;
                    }
                }
            }
        }
        GroupSyncConflictKind::EnabledMismatch => {
            if let (Some(sg), Some(ng)) = (&conflict.sidebar_group, &conflict.node_group) {
                match resolution {
                    ConflictResolution::UseNodeEditor => {
                        if let Some(enabled) = ng.enabled
                            && let Some(cg) = next.groups.iter_mut().find(|g| g.id == sg.id)
                        {
                            cg.enabled = enabled;
                            if enabled {
                                cg.mute = false;
                            }
                        }
                    }
                    ConflictResolution::UseSidebar
                    | ConflictResolution::ReassignCollidingDspOrNodeGroup => {
                        let desired_enabled = next
                            .groups
                            .iter()
                            .find(|g| g.id == sg.id)
                            .map(channel_group_effective_enabled);
                        if let (Some(enabled), Some(graph)) = (desired_enabled, next.graph.as_mut())
                            && let Some(target) =
                                graph.node_groups.iter_mut().find(|g| g.id == ng.id)
                        {
                            target.enabled = enabled;
                        }
                    }
                }
            }
        }
        GroupSyncConflictKind::NameMismatch => {
            if let (Some(sg), Some(ng)) = (&conflict.sidebar_group, &conflict.node_group) {
                let chosen_name = match resolution {
                    ConflictResolution::UseNodeEditor => ng.name.clone(),
                    ConflictResolution::UseSidebar
                    | ConflictResolution::ReassignCollidingDspOrNodeGroup => next
                        .groups
                        .iter()
                        .find(|g| g.id == sg.id)
                        .map(|g| g.name.clone())
                        .unwrap_or_else(|| sg.name.clone()),
                };
                if let Some(cg) = next.groups.iter_mut().find(|g| g.id == sg.id) {
                    cg.name = chosen_name.clone();
                }
                if let Some(graph) = next.graph.as_mut() {
                    if let Some(target) = graph.node_groups.iter_mut().find(|g| g.id == ng.id) {
                        target.name = chosen_name;
                    }
                    // If this was a paired orphan (different IDs), merge its ID into `sg.id`
                    // so the matching name forms a valid 1:1 projection instead of `DuplicateGroupName`.
                    if sg.id != ng.id {
                        rewrite_graph_group_id(graph, &ng.id, &sg.id);
                    }
                }
            }
        }
    }

    Ok(next)
}
