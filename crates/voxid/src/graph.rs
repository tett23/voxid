//! Editable audio graph configuration, validation, topological sorting, and
//! deterministic conversion from legacy `sends`
//! (docs/adr/0011-node-editor-audio-graph.md).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::{InputDevice, OutputDevice, TomlError, VoxidConfig};

/// Plain-text persisted audio graph.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AudioGraphConfig {
    #[serde(default)]
    pub nodes: Vec<GraphNodeConfig>,
    #[serde(default)]
    pub edges: Vec<GraphEdgeConfig>,
    #[serde(default)]
    pub node_groups: Vec<NodeGroupConfig>,
}

/// Default canvas coordinates for a node group.
#[must_use]
pub const fn default_group_position() -> NodePosition {
    NodePosition { x: 260.0, y: 120.0 }
}

/// Derived behavioral and port-exposure kind of a [`NodeGroupConfig`]
/// (docs/adr/0194-endpoint-node-groups-without-in-or-out.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeGroupKind {
    Empty,
    Series,
    InputEndpoint,
    OutputEndpoint,
}

impl NodeGroupKind {
    /// Returns `(input_ports, output_ports)` exposed by a group of this kind.
    #[must_use]
    pub const fn ports(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Self::Empty | Self::Series => (&["in"], &["out"]),
            Self::InputEndpoint => (&[], &["out"]),
            Self::OutputEndpoint => (&["in"], &[]),
        }
    }
}

/// Classifies `group` strictly from its members in `node_map`, rejecting
/// missing member references (`UnknownGroupNodeReference`), incompatible arities
/// (`Splitter`/`Mixer` -> `IncompatibleGroupNodeArity`), and mixed node
/// categories (`MixedGroupNodeKinds`).
pub fn classify_node_group(
    group: &NodeGroupConfig,
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
) -> Result<NodeGroupKind, GraphValidationError> {
    let mut kind: Option<NodeGroupKind> = None;
    for nid in &group.node_ids {
        let node = node_map.get(nid.as_str()).ok_or_else(|| {
            GraphValidationError::UnknownGroupNodeReference {
                group_id: group.id.clone(),
                node_id: nid.clone(),
            }
        })?;
        let member_kind = match node.kind {
            GraphNodeKind::Input => NodeGroupKind::InputEndpoint,
            GraphNodeKind::Output => NodeGroupKind::OutputEndpoint,
            GraphNodeKind::Splitter | GraphNodeKind::Mixer => {
                return Err(GraphValidationError::IncompatibleGroupNodeArity {
                    group_id: group.id.clone(),
                    node_id: nid.clone(),
                    kind: node.kind,
                });
            }
            _ => {
                let (ins, outs) = node.kind.ports();
                if ins.len() != 1 || outs.len() != 1 {
                    return Err(GraphValidationError::IncompatibleGroupNodeArity {
                        group_id: group.id.clone(),
                        node_id: nid.clone(),
                        kind: node.kind,
                    });
                }
                NodeGroupKind::Series
            }
        };
        match kind {
            None => kind = Some(member_kind),
            Some(existing) if existing != member_kind => {
                return Err(GraphValidationError::MixedGroupNodeKinds {
                    group_id: group.id.clone(),
                    node_id: nid.clone(),
                });
            }
            Some(_) => {}
        }
    }
    Ok(kind.unwrap_or(NodeGroupKind::Empty))
}

/// Logical grouping of nodes sharing a single derived [`NodeGroupKind`]
/// (docs/adr/0091-node-editor-empty-group-button.md,
/// docs/adr/0194-endpoint-node-groups-without-in-or-out.md).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeGroupConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    #[serde(default = "default_group_position")]
    pub position: NodePosition,
}

/// 2D canvas coordinates for a node in the node editor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NodePosition {
    pub x: f32,
    pub y: f32,
}

/// Node kind supported by the audio graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    /// Source endpoint corresponding to a virtual or physical input device.
    Input,
    /// Sink endpoint corresponding to a virtual or physical output bus.
    Output,
    GainPan,
    Delay,
    VoiceConversion,
    VoiceProfile,
    NoiseGate,
    NoiseSuppressor,
    Equalizer,
    Compressor,
    Limiter,
    Splitter,
    Mixer,
    BinauralPanner,
    Reverb,
    VoiceIsolation,
}

impl GraphNodeKind {
    /// Returns a human-readable display name for UI labels.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Output => "Output",
            Self::GainPan => "Gain / Pan",
            Self::Delay => "Delay",
            Self::VoiceConversion => "Voice Conversion",
            Self::VoiceProfile => "Voice Profile",
            Self::NoiseGate => "Noise Gate",
            Self::NoiseSuppressor => "Noise Suppressor",
            Self::Equalizer => "Equalizer",
            Self::Compressor => "Compressor",
            Self::Limiter => "Limiter",
            Self::Splitter => "Splitter",
            Self::Mixer => "Mixer",
            Self::BinauralPanner => "Binaural Panner",
            Self::Reverb => "Reverb",
            Self::VoiceIsolation => "Voice Isolation",
        }
    }

    /// Returns `(input_ports, output_ports)` valid for this node kind.
    #[must_use]
    pub const fn ports(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Self::Input => (&[], &["out"]),
            Self::Output => (&["in"], &[]),
            Self::Splitter => (&["in"], &["out", "out_a", "out_b"]),
            Self::Mixer => (&["in", "in_a", "in_b"], &["out"]),
            Self::VoiceIsolation => (&["in", "ref_in"], &["out"]),
            Self::GainPan
            | Self::Delay
            | Self::VoiceConversion
            | Self::VoiceProfile
            | Self::NoiseGate
            | Self::NoiseSuppressor
            | Self::Equalizer
            | Self::Compressor
            | Self::Limiter
            | Self::BinauralPanner
            | Self::Reverb => (&["in"], &["out"]),
        }
    }

    /// Returns all intermediate (non-endpoint) node kinds that users can add.
    #[must_use]
    pub const fn intermediate_kinds() -> &'static [Self] {
        &[
            Self::GainPan,
            Self::Delay,
            Self::VoiceConversion,
            Self::VoiceProfile,
            Self::NoiseGate,
            Self::NoiseSuppressor,
            Self::Equalizer,
            Self::Compressor,
            Self::Limiter,
            Self::Splitter,
            Self::Mixer,
            Self::BinauralPanner,
            Self::Reverb,
            Self::VoiceIsolation,
        ]
    }
}

/// Single node definition in [`AudioGraphConfig`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNodeConfig {
    pub id: String,
    pub kind: GraphNodeKind,
    #[serde(default)]
    pub label: Option<String>,
    /// Referenced `config.inputs` or `config.outputs` ID for `Input` / `Output` nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    pub position: NodePosition,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
}

/// Port reference on a node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GraphPortRef {
    pub node_id: String,
    pub port: String,
}

/// Directed edge from an output port to an input port.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GraphEdgeConfig {
    pub from: GraphPortRef,
    pub to: GraphPortRef,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

pub(crate) fn default_true() -> bool {
    true
}

/// Port signal direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortDirection {
    Input,
    Output,
}

impl fmt::Display for PortDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Input => "input",
            Self::Output => "output",
        })
    }
}

/// Failure reason when validating [`AudioGraphConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphValidationError {
    EmptyNodeId,
    DuplicateNodeId(String),
    UnknownNodeReference(String),
    UnknownPortReference {
        node_id: String,
        port: String,
    },
    InvalidPortDirection {
        node_id: String,
        port: String,
        expected: PortDirection,
    },
    SelfLoop {
        node_id: String,
    },
    CycleDetected {
        involved_nodes: Vec<String>,
    },
    DuplicateEdge {
        from: GraphPortRef,
        to: GraphPortRef,
    },
    MissingDeviceReference {
        node_id: String,
        device_id: String,
    },
    NonFinitePosition {
        node_id: String,
    },
    InvalidParameter {
        node_id: String,
        key: String,
        reason: String,
    },
    EmptyGroupId,
    DuplicateGroupId(String),
    NonFiniteGroupPosition {
        group_id: String,
    },
    UnknownGroupNodeReference {
        group_id: String,
        node_id: String,
    },
    DuplicateGroupMembership {
        node_id: String,
        group_ids: Vec<String>,
    },
    IncompatibleGroupNodeArity {
        group_id: String,
        node_id: String,
        kind: GraphNodeKind,
    },
    MixedGroupNodeKinds {
        group_id: String,
        node_id: String,
    },
    GroupMemberDirectEdge {
        group_id: String,
        node_id: String,
    },
}

impl fmt::Display for GraphValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyNodeId => f.write_str("graph node has an empty id"),
            Self::DuplicateNodeId(id) => write!(f, "duplicate graph node id `{id}`"),
            Self::UnknownNodeReference(id) => {
                write!(f, "graph edge refers to unknown node `{id}`")
            }
            Self::UnknownPortReference { node_id, port } => {
                write!(f, "node `{node_id}` has no port `{port}`")
            }
            Self::InvalidPortDirection {
                node_id,
                port,
                expected,
            } => write!(
                f,
                "port `{node_id}.{port}` has invalid direction (expected {expected})"
            ),
            Self::SelfLoop { node_id } => {
                write!(f, "self-loop detected on node `{node_id}`")
            }
            Self::CycleDetected { involved_nodes } => {
                write!(
                    f,
                    "cycle detected involving nodes: {}",
                    involved_nodes.join(", ")
                )
            }
            Self::DuplicateEdge { from, to } => write!(
                f,
                "duplicate edge `{}.{}` -> `{}.{}`",
                from.node_id, from.port, to.node_id, to.port
            ),
            Self::MissingDeviceReference { node_id, device_id } => write!(
                f,
                "endpoint node `{node_id}` refers to missing device `{device_id}`"
            ),
            Self::NonFinitePosition { node_id } => {
                write!(f, "node `{node_id}` has non-finite canvas coordinates")
            }
            Self::InvalidParameter {
                node_id,
                key,
                reason,
            } => write!(
                f,
                "node `{node_id}` has invalid parameter `{key}`: {reason}"
            ),
            Self::EmptyGroupId => f.write_str("node group has an empty id"),
            Self::DuplicateGroupId(id) => write!(f, "duplicate node group id `{id}`"),
            Self::NonFiniteGroupPosition { group_id } => {
                write!(
                    f,
                    "node group `{group_id}` has non-finite canvas coordinates"
                )
            }
            Self::UnknownGroupNodeReference { group_id, node_id } => write!(
                f,
                "node group `{group_id}` refers to unknown node `{node_id}`"
            ),
            Self::DuplicateGroupMembership { node_id, group_ids } => write!(
                f,
                "node `{node_id}` belongs to multiple or duplicate group entries: {}",
                group_ids.join(", ")
            ),
            Self::IncompatibleGroupNodeArity {
                group_id,
                node_id,
                kind,
            } => write!(
                f,
                "node `{node_id}` ({}) in group `{group_id}` violates 1-in/1-out group arity",
                kind.display_name()
            ),
            Self::MixedGroupNodeKinds { group_id, node_id } => write!(
                f,
                "node `{node_id}` mixes incompatible node kinds in group `{group_id}`"
            ),
            Self::GroupMemberDirectEdge { group_id, node_id } => write!(
                f,
                "group `{group_id}` member node `{node_id}` cannot have direct edges"
            ),
        }
    }
}

impl std::error::Error for GraphValidationError {}

impl AudioGraphConfig {
    /// Parses a standalone [`AudioGraphConfig`] from TOML, migrating any
    /// legacy ADR 0061 node groups into ADR 0091 format.
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        let mut graph: Self = toml::from_str(text).map_err(|e| TomlError(e.to_string()))?;
        graph.migrate_legacy_node_groups();
        Ok(graph)
    }

    /// Migrates legacy ADR 0061 node groups (Input members and direct member edges)
    /// into ADR 0091 group I/O ports and serial `node_ids` order.
    /// Returns `true` if any group or edge was modified.
    pub fn migrate_legacy_node_groups(&mut self) -> bool {
        if self.node_groups.is_empty() {
            return false;
        }

        let node_kinds: BTreeMap<String, GraphNodeKind> = self
            .nodes
            .iter()
            .map(|node| (node.id.clone(), node.kind))
            .collect();

        let mut modified = false;

        for group in &mut self.node_groups {
            let old_members: BTreeSet<&str> = group.node_ids.iter().map(String::as_str).collect();
            let has_input_member = group
                .node_ids
                .iter()
                .any(|id| node_kinds.get(id.as_str()) == Some(&GraphNodeKind::Input));
            let has_non_input_member = group.node_ids.iter().any(|id| {
                node_kinds
                    .get(id.as_str())
                    .is_some_and(|k| *k != GraphNodeKind::Input)
            });
            let has_member_edge = !old_members.is_empty()
                && self.edges.iter().any(|edge| {
                    old_members.contains(edge.from.node_id.as_str())
                        || old_members.contains(edge.to.node_id.as_str())
                });

            if !has_member_edge && !(has_input_member && has_non_input_member) {
                continue;
            }

            let mut seen_ids = BTreeSet::new();
            let ordered_old: Vec<String> = group
                .node_ids
                .iter()
                .filter(|id| seen_ids.insert(id.as_str()))
                .cloned()
                .collect();

            let sorted_old = topo_sort_group_members(&ordered_old, &self.edges);
            let new_node_ids: Vec<String> = sorted_old
                .iter()
                .filter(|id| node_kinds.get(id.as_str()) != Some(&GraphNodeKind::Input))
                .cloned()
                .collect();

            let old_member_set: BTreeSet<String> = ordered_old.iter().cloned().collect();
            let remaining_set: BTreeSet<String> = new_node_ids.iter().cloned().collect();
            let removed_inputs: BTreeSet<String> = ordered_old
                .iter()
                .filter(|id| node_kinds.get(id.as_str()) == Some(&GraphNodeKind::Input))
                .cloned()
                .collect();

            let new_edges = rewire_edges_for_migrated_group(
                &group.id,
                &old_member_set,
                &remaining_set,
                &removed_inputs,
                &self.edges,
            );

            if group.node_ids != new_node_ids || self.edges != new_edges {
                modified = true;
            }
            group.node_ids = new_node_ids;
            self.edges = new_edges;
        }

        modified
    }

    /// Serializes [`AudioGraphConfig`] deterministically to TOML.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        toml::to_string(&self.normalized()).map_err(|e| TomlError(e.to_string()))
    }

    /// Returns a canonically sorted copy: `nodes` by `id` ascending and `edges`
    /// by `(from.node_id, from.port, to.node_id, to.port, enabled)` ascending.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let mut nodes = self.nodes.clone();
        nodes.sort_by(|a, b| a.id.cmp(&b.id));

        let mut edges = self.edges.clone();
        edges.sort_by(|a, b| {
            (
                &a.from.node_id,
                &a.from.port,
                &a.to.node_id,
                &a.to.port,
                a.enabled,
            )
                .cmp(&(
                    &b.from.node_id,
                    &b.from.port,
                    &b.to.node_id,
                    &b.to.port,
                    b.enabled,
                ))
        });

        let mut node_groups = self.node_groups.clone();
        node_groups.sort_by(|a, b| a.id.cmp(&b.id));

        Self {
            nodes,
            edges,
            node_groups,
        }
    }

    /// Deterministically converts legacy `inputs`, `outputs`, and `sends` into
    /// an equivalent [`AudioGraphConfig`].
    #[must_use]
    pub fn from_legacy_sends(config: &VoxidConfig) -> Self {
        let norm = config.normalized();
        let mut nodes = Vec::with_capacity(norm.inputs.len() + norm.outputs.len());

        for (idx, input) in norm.inputs.iter().enumerate() {
            nodes.push(GraphNodeConfig {
                id: format!("in-{}", input.id),
                kind: GraphNodeKind::Input,
                label: Some(input.name.clone()),
                device_id: Some(input.id.clone()),
                enabled: input.enabled,
                bypass: input.bypass,
                position: NodePosition {
                    x: 80.0,
                    y: 80.0 + (idx as f32) * 110.0,
                },
                params: BTreeMap::new(),
            });
        }

        for (idx, output) in norm.outputs.iter().enumerate() {
            nodes.push(GraphNodeConfig {
                id: format!("out-{}", output.id),
                kind: GraphNodeKind::Output,
                label: Some(output.name.clone()),
                device_id: Some(output.id.clone()),
                enabled: output.enabled,
                bypass: false,
                position: NodePosition {
                    x: 560.0,
                    y: 80.0 + (idx as f32) * 110.0,
                },
                params: BTreeMap::new(),
            });
        }

        let mut seen_pairs = BTreeSet::new();
        let mut edges = Vec::new();
        for send in &norm.sends {
            let from_id = format!("in-{}", send.input_id);
            let to_id = format!("out-{}", send.output_id);
            if seen_pairs.insert((from_id.clone(), to_id.clone())) {
                edges.push(GraphEdgeConfig {
                    from: GraphPortRef {
                        node_id: from_id,
                        port: "out".to_string(),
                    },
                    to: GraphPortRef {
                        node_id: to_id,
                        port: "in".to_string(),
                    },
                    enabled: send.enabled,
                });
            }
        }

        Self {
            nodes,
            edges,
            node_groups: Vec::new(),
        }
        .normalized()
    }

    /// Validates all graph invariants against `inputs` and `outputs` and returns
    /// the deterministic topological ordering of all endpoint IDs (including both
    /// concrete nodes and `node_groups`).
    ///
    /// For concrete `CompiledNode` indexing, use [`Self::sorted_node_ids`] instead.
    pub fn validate_and_sort(
        &self,
        inputs: &[InputDevice],
        outputs: &[OutputDevice],
    ) -> Result<Vec<String>, GraphValidationError> {
        let input_ids: BTreeSet<&str> = inputs.iter().map(|d| d.id.as_str()).collect();
        let output_ids: BTreeSet<&str> = outputs.iter().map(|d| d.id.as_str()).collect();

        let mut node_map: BTreeMap<&str, &GraphNodeConfig> = BTreeMap::new();
        for node in &self.nodes {
            if node.id.is_empty() {
                return Err(GraphValidationError::EmptyNodeId);
            }
            if node_map.insert(node.id.as_str(), node).is_some() {
                return Err(GraphValidationError::DuplicateNodeId(node.id.clone()));
            }
            if !node.position.x.is_finite() || !node.position.y.is_finite() {
                return Err(GraphValidationError::NonFinitePosition {
                    node_id: node.id.clone(),
                });
            }
            validate_node_device_ref(node, &input_ids, &output_ids)?;
            validate_node_params(node)?;
        }

        let mut group_map: BTreeMap<&str, &NodeGroupConfig> = BTreeMap::new();
        for group in &self.node_groups {
            if group.id.is_empty() {
                return Err(GraphValidationError::EmptyGroupId);
            }
            if node_map.contains_key(group.id.as_str())
                || group_map.insert(group.id.as_str(), group).is_some()
            {
                return Err(GraphValidationError::DuplicateGroupId(group.id.clone()));
            }
            if !group.position.x.is_finite() || !group.position.y.is_finite() {
                return Err(GraphValidationError::NonFiniteGroupPosition {
                    group_id: group.id.clone(),
                });
            }
        }

        // Validate group membership, arity, and homogeneity before edge validation so
        // endpoint_ports resolves each group's derived NodeGroupKind::ports().
        let group_kinds = validate_group_membership_and_classify(&self.node_groups, &node_map)?;

        let mut seen_edges = BTreeSet::new();
        let mut adj: BTreeMap<&str, Vec<&str>> = node_map
            .keys()
            .chain(group_map.keys())
            .map(|&id| (id, Vec::new()))
            .collect();
        let mut indegree: BTreeMap<&str, usize> = node_map
            .keys()
            .chain(group_map.keys())
            .map(|&id| (id, 0))
            .collect();

        for edge in &self.edges {
            let from_ports = endpoint_ports(&node_map, &group_kinds, edge.from.node_id.as_str())
                .ok_or_else(|| {
                    GraphValidationError::UnknownNodeReference(edge.from.node_id.clone())
                })?;
            let to_ports = endpoint_ports(&node_map, &group_kinds, edge.to.node_id.as_str())
                .ok_or_else(|| {
                    GraphValidationError::UnknownNodeReference(edge.to.node_id.clone())
                })?;

            if edge.from.node_id == edge.to.node_id {
                return Err(GraphValidationError::SelfLoop {
                    node_id: edge.from.node_id.clone(),
                });
            }

            validate_port_ref(
                &edge.from.node_id,
                from_ports,
                &edge.from.port,
                PortDirection::Output,
            )?;
            validate_port_ref(
                &edge.to.node_id,
                to_ports,
                &edge.to.port,
                PortDirection::Input,
            )?;

            if !seen_edges.insert((&edge.from, &edge.to)) {
                return Err(GraphValidationError::DuplicateEdge {
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                });
            }

            adj.get_mut(edge.from.node_id.as_str())
                .expect("from endpoint in map")
                .push(edge.to.node_id.as_str());
            *indegree
                .get_mut(edge.to.node_id.as_str())
                .expect("to endpoint in map") += 1;
        }

        // Deterministic Kahn's topological sort using BTreeSet as min-heap of endpoint IDs.
        let total_endpoints = node_map.len() + group_map.len();
        let mut ready: BTreeSet<&str> = indegree
            .iter()
            .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
            .collect();
        let mut sorted = Vec::with_capacity(total_endpoints);

        while let Some(id) = ready.pop_first() {
            sorted.push(id.to_string());
            if let Some(neighbors) = adj.get(id) {
                for &next in neighbors {
                    let deg = indegree.get_mut(next).expect("neighbor in indegree");
                    *deg -= 1;
                    if *deg == 0 {
                        ready.insert(next);
                    }
                }
            }
        }

        if sorted.len() != total_endpoints {
            let involved_nodes = indegree
                .into_iter()
                .filter(|&(_, deg)| deg > 0)
                .map(|(id, _)| id.to_string())
                .collect();
            return Err(GraphValidationError::CycleDetected { involved_nodes });
        }

        validate_group_member_edges(&self.node_groups, &self.edges)?;

        Ok(sorted)
    }

    /// Validates and topologically sorts the graph, returning only concrete node IDs
    /// (excluding `node_groups`) in the exact order used by `CompiledAudioGraph::nodes`.
    pub fn sorted_node_ids(
        &self,
        inputs: &[InputDevice],
        outputs: &[OutputDevice],
    ) -> Result<Vec<String>, GraphValidationError> {
        let sorted = self.validate_and_sort(inputs, outputs)?;
        if self.node_groups.is_empty() {
            return Ok(sorted);
        }
        let group_ids: BTreeSet<&str> = self.node_groups.iter().map(|g| g.id.as_str()).collect();
        Ok(sorted
            .into_iter()
            .filter(|id| !group_ids.contains(id.as_str()))
            .collect())
    }
}

/// Stable topological sort of `ordered_old` using internal edges within `ordered_old`,
/// breaking ties by original appearance order.
fn topo_sort_group_members(ordered_old: &[String], edges: &[GraphEdgeConfig]) -> Vec<String> {
    let n = ordered_old.len();
    let idx_of: BTreeMap<&str, usize> = ordered_old
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();

    let mut in_deg = vec![0usize; n];
    let mut adj = vec![Vec::new(); n];
    let mut seen_internal = BTreeSet::new();

    for edge in edges {
        if let (Some(&u), Some(&v)) = (
            idx_of.get(edge.from.node_id.as_str()),
            idx_of.get(edge.to.node_id.as_str()),
        ) && u != v
            && seen_internal.insert((u, v))
        {
            adj[u].push(v);
            in_deg[v] += 1;
        }
    }

    let mut visited = vec![false; n];
    let mut result = Vec::with_capacity(n);

    while let Some(u) = (0..n).find(|&i| !visited[i] && in_deg[i] == 0) {
        visited[u] = true;
        result.push(ordered_old[u].clone());
        for &v in &adj[u] {
            in_deg[v] -= 1;
        }
    }

    for (i, id) in ordered_old.iter().enumerate() {
        if !visited[i] {
            result.push(id.clone());
        }
    }

    result
}

fn rewire_edges_for_migrated_group(
    group_id: &str,
    old_member_set: &BTreeSet<String>,
    remaining_set: &BTreeSet<String>,
    removed_inputs: &BTreeSet<String>,
    edges: &[GraphEdgeConfig],
) -> Vec<GraphEdgeConfig> {
    let mut rewritten = Vec::with_capacity(edges.len());

    if remaining_set.is_empty() {
        for edge in edges {
            if removed_inputs.contains(&edge.from.node_id)
                && !old_member_set.contains(&edge.to.node_id)
            {
                rewritten.push(GraphEdgeConfig {
                    from: edge.from.clone(),
                    to: GraphPortRef {
                        node_id: group_id.to_string(),
                        port: "in".to_string(),
                    },
                    enabled: edge.enabled,
                });
                rewritten.push(GraphEdgeConfig {
                    from: GraphPortRef {
                        node_id: group_id.to_string(),
                        port: "out".to_string(),
                    },
                    to: edge.to.clone(),
                    enabled: edge.enabled,
                });
            } else {
                rewritten.push(edge.clone());
            }
        }
    } else {
        for edge in edges {
            let from_in = remaining_set.contains(&edge.from.node_id);
            let to_in = remaining_set.contains(&edge.to.node_id);
            match (from_in, to_in) {
                (true, true) => {}
                (false, true) => rewritten.push(GraphEdgeConfig {
                    from: edge.from.clone(),
                    to: GraphPortRef {
                        node_id: group_id.to_string(),
                        port: "in".to_string(),
                    },
                    enabled: edge.enabled,
                }),
                (true, false) => rewritten.push(GraphEdgeConfig {
                    from: GraphPortRef {
                        node_id: group_id.to_string(),
                        port: "out".to_string(),
                    },
                    to: edge.to.clone(),
                    enabled: edge.enabled,
                }),
                (false, false) => rewritten.push(edge.clone()),
            }
        }
    }

    let mut seen_pairs = BTreeSet::new();
    rewritten
        .into_iter()
        .filter(|edge| seen_pairs.insert((edge.from.clone(), edge.to.clone())))
        .collect()
}

fn endpoint_ports(
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
    group_kinds: &BTreeMap<&str, NodeGroupKind>,
    id: &str,
) -> Option<(&'static [&'static str], &'static [&'static str])> {
    if let Some(node) = node_map.get(id) {
        Some(node.kind.ports())
    } else {
        group_kinds.get(id).map(|kind| kind.ports())
    }
}

fn validate_group_membership_and_classify<'a>(
    groups: &'a [NodeGroupConfig],
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
) -> Result<BTreeMap<&'a str, NodeGroupKind>, GraphValidationError> {
    let mut node_to_groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut group_kinds: BTreeMap<&'a str, NodeGroupKind> = BTreeMap::new();

    for group in groups {
        let kind = classify_node_group(group, node_map)?;
        group_kinds.insert(group.id.as_str(), kind);
        for nid in &group.node_ids {
            node_to_groups
                .entry(nid.as_str())
                .or_default()
                .push(group.id.clone());
        }
    }

    for (node_id, group_ids) in &node_to_groups {
        if group_ids.len() > 1 {
            return Err(GraphValidationError::DuplicateGroupMembership {
                node_id: (*node_id).to_string(),
                group_ids: group_ids.clone(),
            });
        }
    }

    Ok(group_kinds)
}

fn validate_group_member_edges(
    groups: &[NodeGroupConfig],
    edges: &[GraphEdgeConfig],
) -> Result<(), GraphValidationError> {
    for group in groups {
        let member_set: BTreeSet<&str> = group.node_ids.iter().map(String::as_str).collect();
        for edge in edges {
            if member_set.contains(edge.from.node_id.as_str()) {
                return Err(GraphValidationError::GroupMemberDirectEdge {
                    group_id: group.id.clone(),
                    node_id: edge.from.node_id.clone(),
                });
            }
            if member_set.contains(edge.to.node_id.as_str()) {
                return Err(GraphValidationError::GroupMemberDirectEdge {
                    group_id: group.id.clone(),
                    node_id: edge.to.node_id.clone(),
                });
            }
        }
    }

    Ok(())
}

fn validate_node_device_ref(
    node: &GraphNodeConfig,
    input_ids: &BTreeSet<&str>,
    output_ids: &BTreeSet<&str>,
) -> Result<(), GraphValidationError> {
    match node.kind {
        GraphNodeKind::Input => {
            if let Some(ref dev_id) = node.device_id
                && !input_ids.contains(dev_id.as_str())
            {
                return Err(GraphValidationError::MissingDeviceReference {
                    node_id: node.id.clone(),
                    device_id: dev_id.clone(),
                });
            }
        }
        GraphNodeKind::Output => {
            if let Some(ref dev_id) = node.device_id
                && !output_ids.contains(dev_id.as_str())
            {
                return Err(GraphValidationError::MissingDeviceReference {
                    node_id: node.id.clone(),
                    device_id: dev_id.clone(),
                });
            }
        }
        GraphNodeKind::VoiceProfile => {
            if let Some(val) = node.params.get("profile_id") {
                let Some(profile_id) = val.as_str() else {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "profile_id".to_string(),
                        reason: "expected string value".to_string(),
                    });
                };
                if !crate::config::is_valid_profile_id(profile_id) {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "profile_id".to_string(),
                        reason: "invalid profile_id".to_string(),
                    });
                }
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn validate_node_params(node: &GraphNodeConfig) -> Result<(), GraphValidationError> {
    for (key, val) in &node.params {
        if let Some(f) = param_as_f64(val)
            && !f.is_finite()
        {
            return Err(GraphValidationError::InvalidParameter {
                node_id: node.id.clone(),
                key: key.clone(),
                reason: "must be finite".to_string(),
            });
        }
    }

    match node.kind {
        GraphNodeKind::GainPan => {
            if let Some(val) = node.params.get("gain_db") {
                let Some(db) = param_as_f64(val) else {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "gain_db".to_string(),
                        reason: "expected numeric value".to_string(),
                    });
                };
                if !(-120.0..=24.0).contains(&db) {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "gain_db".to_string(),
                        reason: "must be within -120.0..=24.0".to_string(),
                    });
                }
            }
            if let Some(val) = node.params.get("pan") {
                let Some(pan) = param_as_f64(val) else {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "pan".to_string(),
                        reason: "expected numeric value".to_string(),
                    });
                };
                if !(-1.0..=1.0).contains(&pan) {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "pan".to_string(),
                        reason: "must be within -1.0..=1.0".to_string(),
                    });
                }
            }
        }
        GraphNodeKind::Delay => {
            if let Some(val) = node.params.get("delay_ms") {
                let Some(ms) = param_as_f64(val) else {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "delay_ms".to_string(),
                        reason: "expected numeric value".to_string(),
                    });
                };
                if !(0.0..=500.0).contains(&ms) {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "delay_ms".to_string(),
                        reason: "must be within 0.0..=500.0".to_string(),
                    });
                }
            }
        }
        GraphNodeKind::BinauralPanner => {
            validate_numeric_range(node, "azimuth_deg", -180.0, 180.0)?;
            validate_numeric_range(node, "elevation_deg", -90.0, 90.0)?;
            validate_numeric_range(node, "distance_m", 0.2, 20.0)?;
            validate_numeric_range(node, "reference_yaw_deg", -180.0, 180.0)?;
            if let Some(val) = node.params.get("binaural_mode") {
                match val {
                    toml::Value::String(s) => {
                        if crate::config::BinauralMode::parse(s).is_none() {
                            return Err(GraphValidationError::InvalidParameter {
                                node_id: node.id.clone(),
                                key: "binaural_mode".to_string(),
                                reason: "unknown binaural_mode (expected \"itd_ild\" or \"hrtf\")"
                                    .to_string(),
                            });
                        }
                    }
                    _ if param_as_f64(val).is_some() => {
                        // Finite numeric value already verified at loop top.
                    }
                    _ => {
                        return Err(GraphValidationError::InvalidParameter {
                            node_id: node.id.clone(),
                            key: "binaural_mode".to_string(),
                            reason: "expected string or numeric value".to_string(),
                        });
                    }
                }
            }
        }
        GraphNodeKind::Reverb => {
            validate_numeric_range(node, "room_size", 0.0, 1.0)?;
            validate_numeric_range(node, "damping", 0.0, 1.0)?;
            validate_numeric_range(node, "pre_delay_ms", 0.0, 200.0)?;
            validate_numeric_range(node, "low_cut_hz", 20.0, 500.0)?;
            validate_numeric_range(node, "stereo_width", 0.0, 1.0)?;
            validate_numeric_range(node, "mix_pct", 0.0, 100.0)?;
        }
        GraphNodeKind::VoiceIsolation => {
            for bool_key in ["ns_enabled", "aec_enabled"] {
                if let Some(val) = node.params.get(bool_key) {
                    match val {
                        toml::Value::Boolean(_) | toml::Value::Integer(0 | 1) => {}
                        _ => {
                            return Err(GraphValidationError::InvalidParameter {
                                node_id: node.id.clone(),
                                key: bool_key.to_string(),
                                reason: "expected boolean or integer 0/1".to_string(),
                            });
                        }
                    }
                }
            }
            if let Some(val) = node.params.get("preset") {
                match val {
                    toml::Value::String(s) => {
                        if crate::config::VoiceIsolationPreset::parse(s).is_none() {
                            return Err(GraphValidationError::InvalidParameter {
                                node_id: node.id.clone(),
                                key: "preset".to_string(),
                                reason: "unknown preset (expected \"off\", \"light\", \"standard\", or \"aggressive\")".to_string(),
                            });
                        }
                    }
                    toml::Value::Integer(0..=3) => {}
                    _ => {
                        return Err(GraphValidationError::InvalidParameter {
                            node_id: node.id.clone(),
                            key: "preset".to_string(),
                            reason: "expected preset string or integer 0..=3".to_string(),
                        });
                    }
                }
            }
            validate_numeric_range(node, "ns_strength", 0.0, 1.0)?;
            validate_numeric_range(node, "aec_strength", 0.0, 1.0)?;
            validate_numeric_range(node, "aec_delay_ms", 0.0, 200.0)?;
            validate_numeric_range(node, "residual_echo_suppression", 0.0, 1.0)?;
            validate_numeric_range(node, "voice_gate_threshold_db", -90.0, -20.0)?;
        }
        GraphNodeKind::VoiceProfile => {
            if let Some(val) = node.params.get("profile_id") {
                let Some(profile_id) = val.as_str() else {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "profile_id".to_string(),
                        reason: "expected string value".to_string(),
                    });
                };
                if !crate::config::is_valid_profile_id(profile_id) {
                    return Err(GraphValidationError::InvalidParameter {
                        node_id: node.id.clone(),
                        key: "profile_id".to_string(),
                        reason: "invalid profile_id".to_string(),
                    });
                }
            }
        }
        _ => {}
    }

    Ok(())
}

fn validate_numeric_range(
    node: &GraphNodeConfig,
    key: &str,
    min: f64,
    max: f64,
) -> Result<(), GraphValidationError> {
    if let Some(val) = node.params.get(key) {
        let Some(v) = param_as_f64(val) else {
            return Err(GraphValidationError::InvalidParameter {
                node_id: node.id.clone(),
                key: key.to_string(),
                reason: "expected numeric value".to_string(),
            });
        };
        if !(min..=max).contains(&v) {
            return Err(GraphValidationError::InvalidParameter {
                node_id: node.id.clone(),
                key: key.to_string(),
                reason: format!("must be within {min:.1}..={max:.1}"),
            });
        }
    }
    Ok(())
}

fn param_as_f64(val: &toml::Value) -> Option<f64> {
    match val {
        toml::Value::Float(f) => Some(*f),
        toml::Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

fn validate_port_ref(
    endpoint_id: &str,
    ports: (&[&str], &[&str]),
    port: &str,
    expected: PortDirection,
) -> Result<(), GraphValidationError> {
    let (in_ports, out_ports) = ports;
    match expected {
        PortDirection::Input => {
            if in_ports.contains(&port) {
                Ok(())
            } else if out_ports.contains(&port) {
                Err(GraphValidationError::InvalidPortDirection {
                    node_id: endpoint_id.to_string(),
                    port: port.to_string(),
                    expected,
                })
            } else {
                Err(GraphValidationError::UnknownPortReference {
                    node_id: endpoint_id.to_string(),
                    port: port.to_string(),
                })
            }
        }
        PortDirection::Output => {
            if out_ports.contains(&port) {
                Ok(())
            } else if in_ports.contains(&port) {
                Err(GraphValidationError::InvalidPortDirection {
                    node_id: endpoint_id.to_string(),
                    port: port.to_string(),
                    expected,
                })
            } else {
                Err(GraphValidationError::UnknownPortReference {
                    node_id: endpoint_id.to_string(),
                    port: port.to_string(),
                })
            }
        }
    }
}
