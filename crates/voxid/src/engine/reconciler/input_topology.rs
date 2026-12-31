//! Change that adds, removes, or selects anew inputs with a device, split so that the inputs can be
//! swapped while the other streams run (root ADR 0279).

use std::collections::BTreeSet;

use super::{EngineReconciler, ReconcilePlan, requires_stream_rebuild};
use crate::config::{
    AudioGraphConfig, DuckingTarget, InputDevice, InputSourceKind, SidechainDuckingConfig,
    VoxidConfig,
};
use crate::engine::EngineError;
use crate::engine::compiled_graph::MAX_DUCKING_RULES;

/// First the inputs are swapped, which leads to `intermediate`, and then `rest` is applied.
#[derive(Debug, Clone, PartialEq)]
pub struct InputTopologyPlan {
    pub(crate) intermediate: VoxidConfig,
    /// Never needs a restart of the streams.
    pub(crate) rest: ReconcilePlan,
    /// Old number for each new number. `None` for what is added or selected anew.
    pub(crate) inputs: Vec<Option<usize>>,
    pub(crate) nodes: Vec<Option<usize>>,
    pub(crate) node_groups: Vec<Option<usize>>,
    pub(crate) ducking_rules: Vec<Option<usize>>,
    /// New number of the input with the same `id` for each old number, also of one that is selected
    /// anew. For the recording.
    pub(crate) recording: Vec<Option<usize>>,
}

impl InputTopologyPlan {
    /// Configuration after the inputs are swapped and before the rest is applied.
    #[must_use]
    pub const fn intermediate(&self) -> &VoxidConfig {
        &self.intermediate
    }

    #[must_use]
    pub const fn rest(&self) -> &ReconcilePlan {
        &self.rest
    }

    /// Old number for each new number of an input. `None` for one that is added or selected anew.
    #[must_use]
    pub fn inputs(&self) -> &[Option<usize>] {
        &self.inputs
    }

    /// Splits the change from `committed` to `desired`, both normalized and with the same ON and OFF
    /// for a device and its nodes. `None` when no input with a device comes, goes, or is selected
    /// anew, or when the rest needs a restart of the streams.
    pub(super) fn new(
        committed: &VoxidConfig,
        desired: &VoxidConfig,
        crossfade_ms: Option<f32>,
    ) -> Result<Option<Self>, EngineError> {
        let find = |config: &VoxidConfig, id: &str| {
            let input = config.inputs.iter().find(|input| input.id == id);
            input.cloned()
        };
        let stays = |input: &InputDevice, other: &VoxidConfig| {
            find(other, &input.id).is_some_and(|other| has_same_source(input, &other))
        };
        let gone = committed.inputs.iter().filter(|i| !stays(i, desired));
        let come = desired.inputs.iter().filter(|i| !stays(i, committed));
        let changed: Vec<&InputDevice> = gone.clone().chain(come.clone()).collect();
        if changed.is_empty() || !changed.iter().all(|i| has_device(i.source_kind)) {
            return Ok(None);
        }
        let gone: BTreeSet<&str> = gone.map(|i| i.id.as_str()).collect();
        let come: BTreeSet<&str> = come.map(|i| i.id.as_str()).collect();
        let intermediate = intermediate_config(committed, desired, &gone, &come);
        if intermediate.validate().is_err() || requires_stream_rebuild(&intermediate, desired) {
            return Ok(None);
        }
        let rest = EngineReconciler::diff_with_crossfade(&intermediate, desired, crossfade_ms)?;

        let index_in = |config: &VoxidConfig, id: &str| {
            let mut inputs = config.inputs.iter();
            inputs.position(|input| input.id == id)
        };
        let inputs = intermediate.inputs.iter();
        let inputs = inputs
            .map(|i| index_in(committed, &i.id).filter(|_| !come.contains(i.id.as_str())))
            .collect();
        let recording = committed.inputs.iter();
        let recording = recording.map(|i| index_in(&intermediate, &i.id)).collect();
        let (old_nodes, new_nodes) = (node_ids(committed)?, node_ids(&intermediate)?);
        let fresh_nodes = input_nodes(&intermediate, &come);
        let nodes = new_nodes.iter().map(|id| {
            let old = old_nodes.iter().position(|old| old == id);
            old.filter(|_| !fresh_nodes.contains(id.as_str()))
        });
        let group_ids = |config: &VoxidConfig| -> Vec<String> {
            let groups = config.graph.iter().flat_map(|graph| &graph.node_groups);
            groups.map(|group| group.id.clone()).collect()
        };
        let old_groups = group_ids(committed);
        let node_groups = group_ids(&intermediate)
            .iter()
            .map(|id| old_groups.iter().position(|old| old == id))
            .collect();
        let ducking_rules = intermediate.ducking.iter().take(MAX_DUCKING_RULES);
        let ducking_rules = ducking_rules
            .map(|rule| {
                let mut old = committed.ducking.iter().take(MAX_DUCKING_RULES);
                old.position(|old| old.id == rule.id)
                    .filter(|_| !points_to(rule, &come))
            })
            .collect();
        Ok(Some(Self {
            nodes: nodes.collect(),
            rest,
            inputs,
            node_groups,
            ducking_rules,
            recording,
            intermediate,
        }))
    }
}

/// Whether an input of this kind gets its sound from a device that the driver opens.
const fn has_device(kind: InputSourceKind) -> bool {
    matches!(
        kind,
        InputSourceKind::PhysicalDevice
            | InputSourceKind::SystemAudio
            | InputSourceKind::Application
    )
}

fn has_same_source(a: &InputDevice, b: &InputDevice) -> bool {
    a.source_kind == b.source_kind
        && a.driver_device == b.driver_device
        && a.app_selector == b.app_selector
        && a.mute_system_output == b.mute_system_output
}

fn points_to(rule: &SidechainDuckingConfig, inputs: &BTreeSet<&str>) -> bool {
    inputs.contains(rule.trigger_source_id.as_str())
        || matches!(&rule.target_id, DuckingTarget::Input(id) if inputs.contains(id.as_str()))
}

/// Graph nodes in the order of their numbers in the audio graph.
fn node_ids(config: &VoxidConfig) -> Result<Vec<String>, EngineError> {
    config.graph.as_ref().map_or_else(
        || Ok(Vec::new()),
        |graph| {
            graph
                .sorted_node_ids(&config.inputs, &config.outputs)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))
        },
    )
}

/// Nodes of `inputs` in the graph of `config`.
fn input_nodes<'a>(config: &'a VoxidConfig, inputs: &BTreeSet<&str>) -> BTreeSet<&'a str> {
    let nodes = config.graph.iter().flat_map(|graph| &graph.nodes);
    nodes
        .filter(|node| {
            node.kind == crate::config::GraphNodeKind::Input
                && node
                    .device_id
                    .as_deref()
                    .is_some_and(|id| inputs.contains(id))
        })
        .map(|node| node.id.as_str())
        .collect()
}

/// `committed` without the inputs in `gone` and with those in `come`, each with what points to it. An
/// input that is selected anew is in both.
fn intermediate_config(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
    gone: &BTreeSet<&str>,
    come: &BTreeSet<&str>,
) -> VoxidConfig {
    let mut next = committed.clone();
    let added = desired.inputs.iter();
    next.inputs.retain(|i| !gone.contains(i.id.as_str()));
    next.inputs
        .extend(added.filter(|i| come.contains(i.id.as_str())).cloned());
    let has_input = |id: &str| next.inputs.iter().any(|input| input.id == id);

    next.sends.retain(|s| !gone.contains(s.input_id.as_str()));
    let sends = desired.sends.iter();
    next.sends.extend(
        sends
            .filter(|send| {
                come.contains(send.input_id.as_str())
                    && committed.outputs.iter().any(|o| o.id == send.output_id)
            })
            .cloned(),
    );

    next.ducking.retain(|rule| !points_to(rule, gone));
    let rules = desired.ducking.iter().filter(|rule| {
        let has_target = match &rule.target_id {
            DuckingTarget::Input(id) => has_input(id),
            DuckingTarget::OutputBus(id) => committed.outputs.iter().any(|o| o.id == *id),
        };
        points_to(rule, come) && has_input(&rule.trigger_source_id) && has_target
    });
    let rules: Vec<_> = rules
        .filter(|rule| next.ducking.iter().all(|kept| kept.id != rule.id))
        .cloned()
        .collect();
    next.ducking.extend(rules);

    for group in &mut next.groups {
        let wanted = desired
            .groups
            .iter()
            .find(|wanted| wanted.id == group.id && wanted.kind == group.kind);
        let joins =
            |id: &str| wanted.is_some_and(|wanted| wanted.member_ids.iter().any(|m| m == id));
        group
            .member_ids
            .retain(|id| !gone.contains(id.as_str()) || (come.contains(id.as_str()) && joins(id)));
        for id in wanted.iter().flat_map(|wanted| &wanted.member_ids) {
            if come.contains(id.as_str()) && !group.member_ids.contains(id) {
                group.member_ids.push(id.clone());
            }
        }
    }
    if let Some(graph) = &mut next.graph {
        let old_nodes = input_nodes(committed, gone);
        remove_nodes(graph, &old_nodes, desired.graph.as_ref());
        if let Some(wanted) = &desired.graph {
            add_nodes(graph, wanted, &input_nodes(desired, come));
        }
    }
    // It may name an input that is gone, and the audio does not depend on it.
    next.recording.clone_from(&desired.recording);
    next.normalized()
}

/// Also removes a group that loses all its nodes, unless `wanted` has it without nodes.
fn remove_nodes(
    graph: &mut AudioGraphConfig,
    ids: &BTreeSet<&str>,
    wanted: Option<&AudioGraphConfig>,
) {
    graph.nodes.retain(|node| !ids.contains(node.id.as_str()));
    graph.edges.retain(|edge| {
        !ids.contains(edge.from.node_id.as_str()) && !ids.contains(edge.to.node_id.as_str())
    });
    for group in &mut graph.node_groups {
        group.node_ids.retain(|id| !ids.contains(id.as_str()));
    }
    let stays_empty = |id: &str| {
        let groups = wanted.iter().flat_map(|graph| &graph.node_groups);
        groups
            .into_iter()
            .any(|group| group.id == id && group.node_ids.is_empty())
    };
    let empty: BTreeSet<String> = graph
        .node_groups
        .iter()
        .filter(|group| group.node_ids.is_empty() && !stays_empty(&group.id))
        .map(|group| group.id.clone())
        .collect();
    graph.node_groups.retain(|group| !empty.contains(&group.id));
    graph
        .edges
        .retain(|edge| !empty.contains(&edge.from.node_id) && !empty.contains(&edge.to.node_id));
}

/// Adds the nodes `ids` of `wanted`, with the lines whose other end is there already.
fn add_nodes(graph: &mut AudioGraphConfig, wanted: &AudioGraphConfig, ids: &BTreeSet<&str>) {
    let is_free = |id: &str, graph: &AudioGraphConfig| {
        graph.nodes.iter().all(|node| node.id != id)
            && graph.node_groups.iter().all(|group| group.id != id)
    };
    let mut added: BTreeSet<&str> = BTreeSet::new();
    for node in &wanted.nodes {
        if ids.contains(node.id.as_str()) && is_free(&node.id, graph) {
            graph.nodes.push(node.clone());
            added.insert(&node.id);
        }
    }
    for group in &wanted.node_groups {
        let joins = group.node_ids.iter().any(|id| added.contains(id.as_str()));
        if !joins {
            continue;
        }
        let has = |id: &str| graph.nodes.iter().any(|node| node.id == id);
        let members: Vec<String> = group
            .node_ids
            .iter()
            .filter(|id| has(id))
            .cloned()
            .collect();
        if let Some(kept) = graph
            .node_groups
            .iter_mut()
            .find(|kept| kept.id == group.id)
        {
            // The other members stay as they are; their changes belong to the rest.
            kept.node_ids = members
                .into_iter()
                .filter(|id| added.contains(id.as_str()) || kept.node_ids.contains(id))
                .collect();
        } else if members.len() == group.node_ids.len() && is_free(&group.id, graph) {
            graph.node_groups.push(group.clone());
            added.insert(&group.id);
        }
    }
    let has_end = |id: &str| {
        graph.nodes.iter().any(|node| node.id == id)
            || graph.node_groups.iter().any(|group| group.id == id)
    };
    let edges: Vec<_> = wanted
        .edges
        .iter()
        .filter(|edge| {
            let (from, to) = (edge.from.node_id.as_str(), edge.to.node_id.as_str());
            (added.contains(from) || added.contains(to)) && has_end(from) && has_end(to)
        })
        .cloned()
        .collect();
    graph.edges.extend(edges);
}

#[cfg(test)]
#[path = "input_topology_tests.rs"]
mod tests;
