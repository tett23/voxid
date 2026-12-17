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

/// Logical grouping of single-output nodes for batch enable/bypass control
/// (docs/adr/0061-node-editor-node-grouping-and-arity.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeGroupConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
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
    NoiseGate,
    NoiseSuppressor,
    Equalizer,
    Compressor,
    Limiter,
    Splitter,
    Mixer,
    BinauralPanner,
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
            Self::NoiseGate => "Noise Gate",
            Self::NoiseSuppressor => "Noise Suppressor",
            Self::Equalizer => "Equalizer",
            Self::Compressor => "Compressor",
            Self::Limiter => "Limiter",
            Self::Splitter => "Splitter",
            Self::Mixer => "Mixer",
            Self::BinauralPanner => "Binaural Panner",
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
            Self::GainPan
            | Self::Delay
            | Self::VoiceConversion
            | Self::NoiseGate
            | Self::NoiseSuppressor
            | Self::Equalizer
            | Self::Compressor
            | Self::Limiter
            | Self::BinauralPanner => (&["in"], &["out"]),
        }
    }

    /// Returns all intermediate (non-endpoint) node kinds that users can add.
    #[must_use]
    pub const fn intermediate_kinds() -> &'static [Self] {
        &[
            Self::GainPan,
            Self::Delay,
            Self::VoiceConversion,
            Self::NoiseGate,
            Self::NoiseSuppressor,
            Self::Equalizer,
            Self::Compressor,
            Self::Limiter,
            Self::Splitter,
            Self::Mixer,
            Self::BinauralPanner,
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

fn default_true() -> bool {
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
    EmptyGroupMembers(String),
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
    IncompatibleGroupSubgraphArity {
        group_id: String,
        external_inputs: usize,
        external_outputs: usize,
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
            Self::EmptyGroupMembers(id) => {
                write!(f, "node group `{id}` has no member nodes")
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
                "node `{node_id}` ({}) in group `{group_id}` violates single-output group arity",
                kind.display_name()
            ),
            Self::IncompatibleGroupSubgraphArity {
                group_id,
                external_inputs,
                external_outputs,
            } => write!(
                f,
                "node group `{group_id}` has incompatible subgraph arity ({external_inputs} external inputs, {external_outputs} external output ports; max 1 each)"
            ),
        }
    }
}

impl std::error::Error for GraphValidationError {}

impl AudioGraphConfig {
    /// Parses a standalone [`AudioGraphConfig`] from TOML.
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        toml::from_str(text).map_err(|e| TomlError(e.to_string()))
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
    /// the deterministic topological ordering of node IDs.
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

        let mut seen_edges = BTreeSet::new();
        let mut adj: BTreeMap<&str, Vec<&str>> =
            node_map.keys().map(|&id| (id, Vec::new())).collect();
        let mut indegree: BTreeMap<&str, usize> = node_map.keys().map(|&id| (id, 0)).collect();

        for edge in &self.edges {
            let from_node = node_map.get(edge.from.node_id.as_str()).ok_or_else(|| {
                GraphValidationError::UnknownNodeReference(edge.from.node_id.clone())
            })?;
            let to_node = node_map.get(edge.to.node_id.as_str()).ok_or_else(|| {
                GraphValidationError::UnknownNodeReference(edge.to.node_id.clone())
            })?;

            if edge.from.node_id == edge.to.node_id {
                return Err(GraphValidationError::SelfLoop {
                    node_id: edge.from.node_id.clone(),
                });
            }

            validate_port_ref(from_node, &edge.from.port, PortDirection::Output)?;
            validate_port_ref(to_node, &edge.to.port, PortDirection::Input)?;

            if !seen_edges.insert((&edge.from, &edge.to)) {
                return Err(GraphValidationError::DuplicateEdge {
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                });
            }

            adj.get_mut(edge.from.node_id.as_str())
                .expect("from_node in map")
                .push(edge.to.node_id.as_str());
            *indegree
                .get_mut(edge.to.node_id.as_str())
                .expect("to_node in map") += 1;
        }

        // Deterministic Kahn's topological sort using BTreeSet as min-heap of node IDs.
        let mut ready: BTreeSet<&str> = indegree
            .iter()
            .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
            .collect();
        let mut sorted = Vec::with_capacity(self.nodes.len());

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

        if sorted.len() != self.nodes.len() {
            let involved_nodes = indegree
                .into_iter()
                .filter(|&(_, deg)| deg > 0)
                .map(|(id, _)| id.to_string())
                .collect();
            return Err(GraphValidationError::CycleDetected { involved_nodes });
        }

        validate_node_groups(&self.node_groups, &node_map, &self.edges)?;

        Ok(sorted)
    }
}

fn validate_node_groups(
    groups: &[NodeGroupConfig],
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
    edges: &[GraphEdgeConfig],
) -> Result<(), GraphValidationError> {
    let mut seen_group_ids: BTreeSet<&str> = BTreeSet::new();
    let mut node_to_groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();

    for group in groups {
        if group.id.is_empty() {
            return Err(GraphValidationError::EmptyGroupId);
        }
        if !seen_group_ids.insert(group.id.as_str()) {
            return Err(GraphValidationError::DuplicateGroupId(group.id.clone()));
        }
        if group.node_ids.is_empty() {
            return Err(GraphValidationError::EmptyGroupMembers(group.id.clone()));
        }

        for nid in &group.node_ids {
            let node = node_map.get(nid.as_str()).ok_or_else(|| {
                GraphValidationError::UnknownGroupNodeReference {
                    group_id: group.id.clone(),
                    node_id: nid.clone(),
                }
            })?;
            let (ins, outs) = node.kind.ports();
            if ins.len() > 1 || outs.len() != 1 {
                return Err(GraphValidationError::IncompatibleGroupNodeArity {
                    group_id: group.id.clone(),
                    node_id: nid.clone(),
                    kind: node.kind,
                });
            }
            node_to_groups
                .entry(nid.as_str())
                .or_default()
                .push(group.id.clone());
        }
    }

    for (node_id, group_ids) in node_to_groups {
        if group_ids.len() > 1 {
            return Err(GraphValidationError::DuplicateGroupMembership {
                node_id: node_id.to_string(),
                group_ids,
            });
        }
    }

    for group in groups {
        let member_set: BTreeSet<&str> = group.node_ids.iter().map(String::as_str).collect();
        let input_node_count = group
            .node_ids
            .iter()
            .filter(|nid| node_map[nid.as_str()].kind == GraphNodeKind::Input)
            .count();
        let ext_in_edges = edges
            .iter()
            .filter(|e| {
                !member_set.contains(e.from.node_id.as_str())
                    && member_set.contains(e.to.node_id.as_str())
            })
            .count();
        let external_inputs = ext_in_edges + input_node_count;

        let ext_out_ports: BTreeSet<(&str, &str)> = edges
            .iter()
            .filter(|e| {
                member_set.contains(e.from.node_id.as_str())
                    && !member_set.contains(e.to.node_id.as_str())
            })
            .map(|e| (e.from.node_id.as_str(), e.from.port.as_str()))
            .collect();
        let external_outputs = ext_out_ports.len();

        if external_inputs > 1 || external_outputs > 1 {
            return Err(GraphValidationError::IncompatibleGroupSubgraphArity {
                group_id: group.id.clone(),
                external_inputs,
                external_outputs,
            });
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
        _ => {}
    }
    Ok(())
}

fn validate_node_params(node: &GraphNodeConfig) -> Result<(), GraphValidationError> {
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
            validate_binaural_range(node, "azimuth_deg", -180.0, 180.0)?;
            validate_binaural_range(node, "elevation_deg", -90.0, 90.0)?;
            validate_binaural_range(node, "distance_m", 0.2, 20.0)?;
            validate_binaural_range(node, "reference_yaw_deg", -180.0, 180.0)?;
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
        _ => {}
    }

    Ok(())
}

fn validate_binaural_range(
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
    node: &GraphNodeConfig,
    port: &str,
    expected: PortDirection,
) -> Result<(), GraphValidationError> {
    let (in_ports, out_ports) = node.kind.ports();
    match expected {
        PortDirection::Input => {
            if in_ports.contains(&port) {
                Ok(())
            } else if out_ports.contains(&port) {
                Err(GraphValidationError::InvalidPortDirection {
                    node_id: node.id.clone(),
                    port: port.to_string(),
                    expected,
                })
            } else {
                Err(GraphValidationError::UnknownPortReference {
                    node_id: node.id.clone(),
                    port: port.to_string(),
                })
            }
        }
        PortDirection::Output => {
            if out_ports.contains(&port) {
                Ok(())
            } else if in_ports.contains(&port) {
                Err(GraphValidationError::InvalidPortDirection {
                    node_id: node.id.clone(),
                    port: port.to_string(),
                    expected,
                })
            } else {
                Err(GraphValidationError::UnknownPortReference {
                    node_id: node.id.clone(),
                    port: port.to_string(),
                })
            }
        }
    }
}
