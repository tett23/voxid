//! Configured routing state used to color the canvas edges (ADR 0269).

use super::*;
use voxid::config::{InputDevice, OutputDevice};

fn node_is_stopped(
    node: &GraphNodeConfig,
    inputs: &[InputDevice],
    outputs: &[OutputDevice],
) -> bool {
    if !node.enabled {
        return true;
    }
    let device_id = node.device_id.as_deref();
    match node.kind {
        GraphNodeKind::Input => inputs
            .iter()
            .find(|input| Some(input.id.as_str()) == device_id)
            .is_some_and(|input| !input.enabled || input.mute),
        GraphNodeKind::Output => outputs
            .iter()
            .find(|output| Some(output.id.as_str()) == device_id)
            .is_some_and(|output| !output.enabled || output.mute),
        _ => false,
    }
}

pub(crate) fn stopped_edge_endpoints(
    graph: &AudioGraphConfig,
    inputs: &[InputDevice],
    outputs: &[OutputDevice],
) -> BTreeSet<String> {
    let nodes: BTreeMap<_, _> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut stopped: BTreeSet<_> = graph
        .nodes
        .iter()
        .filter(|node| node_is_stopped(node, inputs, outputs))
        .map(|node| node.id.clone())
        .collect();
    for group in &graph.node_groups {
        match classify_node_group(group, &nodes) {
            Ok(NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint) => {
                if !group.enabled {
                    stopped.extend(group.node_ids.iter().cloned());
                }
                if !group.enabled || group.node_ids.iter().all(|id| stopped.contains(id)) {
                    stopped.insert(group.id.clone());
                }
            }
            Ok(NodeGroupKind::Series) => {
                // Disabled members in a series group pass the input through.
                for id in &group.node_ids {
                    stopped.remove(id);
                }
            }
            _ => {}
        }
    }
    stopped
}

pub(crate) fn graph_edge_color(
    edge: &GraphEdgeConfig,
    stopped: &BTreeSet<String>,
    selected: bool,
) -> u32 {
    if !edge.enabled || stopped.contains(&edge.from.node_id) || stopped.contains(&edge.to.node_id) {
        TEXT_MUTED
    } else if selected {
        ACCENT_AMBER
    } else {
        ACCENT_BLUE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, kind: GraphNodeKind, enabled: bool) -> GraphNodeConfig {
        GraphNodeConfig {
            id: id.into(),
            kind,
            label: None,
            device_id: Some(id.into()),
            enabled,
            bypass: false,
            position: NodePosition { x: 0.0, y: 0.0 },
            params: BTreeMap::new(),
        }
    }

    fn group(id: &str, members: &[&str], enabled: bool) -> NodeGroupConfig {
        NodeGroupConfig {
            id: id.into(),
            name: id.into(),
            node_ids: members.iter().map(ToString::to_string).collect(),
            enabled,
            bypass: false,
            position: NodePosition { x: 0.0, y: 0.0 },
        }
    }

    fn edge(from: &str, to: &str) -> GraphEdgeConfig {
        GraphEdgeConfig {
            from: GraphPortRef {
                node_id: from.into(),
                port: "out".into(),
            },
            to: GraphPortRef {
                node_id: to.into(),
                port: "in".into(),
            },
            enabled: true,
        }
    }

    #[test]
    fn adr0269_i5_a3_direct_stops_are_gray_even_if_selected() {
        let graph = AudioGraphConfig {
            nodes: vec![
                node("muted", GraphNodeKind::Input, true),
                node("live", GraphNodeKind::Input, true),
                node("mix", GraphNodeKind::Mixer, true),
                node("off", GraphNodeKind::GainPan, false),
                node("sink", GraphNodeKind::Output, true),
                node("disabled-sink", GraphNodeKind::Output, true),
            ],
            ..AudioGraphConfig::default()
        };
        let mut muted = InputDevice::new("muted", "Muted");
        muted.mute = true;
        let mut disabled_sink = OutputDevice::new("disabled-sink", "Disabled");
        disabled_sink.enabled = false;
        let stopped = stopped_edge_endpoints(&graph, &[muted], &[disabled_sink]);
        let mut disabled_edge = edge("mix", "sink");
        disabled_edge.enabled = false;
        for stopped_edge in [
            edge("muted", "mix"),
            edge("mix", "off"),
            edge("off", "sink"),
            edge("mix", "disabled-sink"),
            disabled_edge,
        ] {
            assert_eq!(graph_edge_color(&stopped_edge, &stopped, false), TEXT_MUTED);
            assert_eq!(graph_edge_color(&stopped_edge, &stopped, true), TEXT_MUTED);
        }
        for active_edge in [edge("live", "mix"), edge("mix", "sink")] {
            assert_eq!(graph_edge_color(&active_edge, &stopped, false), ACCENT_BLUE);
            assert_eq!(graph_edge_color(&active_edge, &stopped, true), ACCENT_AMBER);
        }
    }

    #[test]
    fn adr0269_i5_i6_a3_endpoint_group_requires_a_member_and_series_bypass_stays_live() {
        let graph = AudioGraphConfig {
            nodes: vec![
                node("first", GraphNodeKind::Input, true),
                node("second", GraphNodeKind::Input, false),
                node("processor", GraphNodeKind::GainPan, false),
                node("speaker", GraphNodeKind::Output, true),
            ],
            node_groups: vec![
                group("source", &["first", "second"], true),
                group("series", &["processor"], false),
                group("sink", &["speaker"], false),
            ],
            ..AudioGraphConfig::default()
        };
        let source_edge = edge("source", "series");
        let sink_edge = edge("series", "sink");
        let mut first = InputDevice::new("first", "First");
        let stopped = stopped_edge_endpoints(&graph, std::slice::from_ref(&first), &[]);
        assert_eq!(graph_edge_color(&source_edge, &stopped, false), ACCENT_BLUE);
        assert_eq!(graph_edge_color(&sink_edge, &stopped, false), TEXT_MUTED);
        assert!(!stopped.contains("processor"));
        first.mute = true;
        let stopped = stopped_edge_endpoints(&graph, &[first], &[]);
        assert_eq!(graph_edge_color(&source_edge, &stopped, false), TEXT_MUTED);
    }
}
