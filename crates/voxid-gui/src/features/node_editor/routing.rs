//! Configured routing reachability used to color the canvas edges (root ADR 0274).

use super::*;
use std::collections::VecDeque;
use voxid::config::{InputDevice, OutputDevice};

struct Endpoint {
    in_ports: &'static [&'static str],
    out_ports: &'static [&'static str],
    source: bool,
    reference_port: Option<&'static str>,
}

fn node_can_pass(
    node: &GraphNodeConfig,
    enabled_inputs: &BTreeSet<&str>,
    enabled_outputs: &BTreeSet<&str>,
) -> bool {
    node.enabled
        && match node.kind {
            GraphNodeKind::Input => node
                .device_id
                .as_deref()
                .is_some_and(|id| enabled_inputs.contains(id)),
            GraphNodeKind::Output => node
                .device_id
                .as_deref()
                .is_some_and(|id| enabled_outputs.contains(id)),
            _ => true,
        }
}

/// Determines which edges are reachable from configured sources, in graph edge order.
pub(crate) fn reachable_graph_edges(
    graph: &AudioGraphConfig,
    inputs: &[InputDevice],
    outputs: &[OutputDevice],
) -> Vec<bool> {
    let mut active = vec![false; graph.edges.len()];
    if graph.edges.is_empty() {
        return active;
    }

    let enabled_inputs = inputs
        .iter()
        .filter(|input| input.enabled && !input.mute)
        .map(|input| input.id.as_str())
        .collect();
    let enabled_outputs = outputs
        .iter()
        .filter(|output| output.enabled && !output.mute)
        .map(|output| output.id.as_str())
        .collect();
    let nodes: BTreeMap<_, _> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    // Group members have no public edges. Only the group exposes their ports.
    let members: BTreeSet<_> = graph
        .node_groups
        .iter()
        .flat_map(|group| group.node_ids.iter().map(String::as_str))
        .collect();
    let mut endpoints = BTreeMap::new();
    for node in &graph.nodes {
        if members.contains(node.id.as_str())
            || !node_can_pass(node, &enabled_inputs, &enabled_outputs)
        {
            continue;
        }
        let (in_ports, out_ports) = node.kind.ports();
        endpoints.insert(
            node.id.as_str(),
            Endpoint {
                in_ports,
                out_ports,
                source: node.kind == GraphNodeKind::Input,
                reference_port: (node.kind == GraphNodeKind::VoiceIsolation).then_some("ref_in"),
            },
        );
    }
    for group in &graph.node_groups {
        let Ok(kind) = classify_node_group(group, &nodes) else {
            continue;
        };
        if matches!(
            kind,
            NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint
        ) && (!group.enabled
            || !group.node_ids.iter().any(|id| {
                nodes
                    .get(id.as_str())
                    .is_some_and(|node| node_can_pass(node, &enabled_inputs, &enabled_outputs))
            }))
        {
            continue;
        }
        // A disabled or bypassed series group still passes its input through.
        let (in_ports, out_ports) = kind.ports();
        endpoints.insert(
            group.id.as_str(),
            Endpoint {
                in_ports,
                out_ports,
                source: kind == NodeGroupKind::InputEndpoint,
                reference_port: None,
            },
        );
    }

    let mut outgoing: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (index, edge) in graph
        .edges
        .iter()
        .enumerate()
        .filter(|(_, edge)| edge.enabled)
    {
        let (Some(from), Some(to)) = (
            endpoints.get(edge.from.node_id.as_str()),
            endpoints.get(edge.to.node_id.as_str()),
        ) else {
            continue;
        };
        if from.out_ports.contains(&edge.from.port.as_str())
            && to.in_ports.contains(&edge.to.port.as_str())
        {
            let propagates =
                !to.out_ports.is_empty() && to.reference_port != Some(edge.to.port.as_str());
            outgoing
                .entry(edge.from.node_id.as_str())
                .or_default()
                .push((index, edge.to.node_id.as_str(), propagates));
        }
    }

    let mut reached: BTreeSet<_> = endpoints
        .iter()
        .filter(|(_, endpoint)| endpoint.source)
        .map(|(&id, _)| id)
        .collect();
    let mut pending: VecDeque<_> = reached.iter().copied().collect();
    while let Some(id) = pending.pop_front() {
        for &(index, to, propagates) in outgoing.get(id).into_iter().flatten() {
            active[index] = true;
            if propagates && reached.insert(to) {
                pending.push_back(to);
            }
        }
    }
    active
}

pub(crate) fn graph_edge_color(active: bool, selected: bool) -> u32 {
    if !active {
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
    fn root_adr0274_i1_i3_a1_off_mic_propagates_through_bypassed_groups() {
        let mut graph = AudioGraphConfig {
            nodes: vec![
                node("mic", GraphNodeKind::Input, true),
                node("processor", GraphNodeKind::GainPan, false),
                node("second-processor", GraphNodeKind::GainPan, true),
                node("limiter", GraphNodeKind::Limiter, true),
            ],
            node_groups: vec![
                group("group-1", &["processor"], false),
                group("group-2", &["second-processor"], true),
            ],
            edges: vec![
                edge("mic", "group-1"),
                edge("group-1", "group-2"),
                edge("group-2", "limiter"),
            ],
        };
        graph.node_groups[1].bypass = true;
        let mut mic = InputDevice::new("mic", "Microphone");
        for group_members in [vec!["second-processor".to_string()], vec![]] {
            graph.node_groups[1].node_ids = group_members;
            for (enabled, color) in [
                (true, ACCENT_BLUE),
                (false, TEXT_MUTED),
                (true, ACCENT_BLUE),
            ] {
                mic.enabled = enabled;
                let colors: Vec<_> = reachable_graph_edges(&graph, std::slice::from_ref(&mic), &[])
                    .into_iter()
                    .map(|active| graph_edge_color(active, false))
                    .collect();
                assert_eq!(colors, [color; 3]);
            }
        }
        assert_eq!(reachable_graph_edges(&graph, &[], &[]), [false; 3]);
    }

    #[test]
    fn root_adr0274_i1_i2_i5_a2_live_mixer_input_keeps_only_its_path_active() {
        let mut graph = AudioGraphConfig {
            nodes: vec![
                node("mic", GraphNodeKind::Input, true),
                node("bgm", GraphNodeKind::Input, true),
                node("mix", GraphNodeKind::Mixer, true),
                node("sink", GraphNodeKind::Output, true),
            ],
            edges: vec![edge("mic", "mix"), edge("bgm", "mix"), edge("mix", "sink")],
            ..AudioGraphConfig::default()
        };
        graph.edges[0].to.port = "in_a".into();
        graph.edges[1].to.port = "in_b".into();
        let mut mic = InputDevice::new("mic", "Microphone");
        mic.mute = true;
        let mut bgm = InputDevice::new("bgm", "BGM");
        bgm.source_kind = voxid::config::InputSourceKind::BgmDeck;
        let inputs = [mic, bgm];
        let outputs = [OutputDevice::new("sink", "Sink")];
        let active = reachable_graph_edges(&graph, &inputs, &outputs);
        assert_eq!(active, [false, true, true]);
        assert_eq!(graph_edge_color(active[0], true), TEXT_MUTED);
        assert_eq!(graph_edge_color(active[2], true), ACCENT_AMBER);
        assert_eq!(graph_edge_color(active[2], false), ACCENT_BLUE);

        graph.edges[1].enabled = false;
        assert_eq!(reachable_graph_edges(&graph, &inputs, &outputs), [false; 3]);
        graph.edges[1].enabled = true;
        graph.nodes[2].enabled = false;
        assert_eq!(reachable_graph_edges(&graph, &inputs, &outputs), [false; 3]);
    }

    #[test]
    fn root_adr0274_i1_i4_voice_isolation_reference_does_not_activate_its_output() {
        let mut graph = AudioGraphConfig {
            nodes: vec![
                node("mic", GraphNodeKind::Input, true),
                node("reference", GraphNodeKind::Input, true),
                node("voice", GraphNodeKind::VoiceIsolation, true),
                node("sink", GraphNodeKind::Output, true),
            ],
            edges: vec![
                edge("mic", "voice"),
                edge("reference", "voice"),
                edge("voice", "sink"),
            ],
            ..AudioGraphConfig::default()
        };
        graph.edges[1].to.port = "ref_in".into();
        let mut mic = InputDevice::new("mic", "Microphone");
        mic.enabled = false;
        let reference = InputDevice::new("reference", "Reference");
        let outputs = [OutputDevice::new("sink", "Sink")];
        assert_eq!(
            reachable_graph_edges(&graph, &[mic.clone(), reference.clone()], &outputs),
            [false, true, false]
        );
        mic.enabled = true;
        assert_eq!(
            reachable_graph_edges(&graph, &[mic, reference], &outputs),
            [true; 3]
        );
    }

    #[test]
    fn root_adr0274_i1_port_validity_and_missing_sources_do_not_activate_paths() {
        let graph = AudioGraphConfig {
            nodes: vec![
                node("mic", GraphNodeKind::Input, true),
                node("missing-input", GraphNodeKind::Input, true),
                node("processor", GraphNodeKind::GainPan, true),
                node("limiter", GraphNodeKind::Limiter, true),
            ],
            edges: vec![
                GraphEdgeConfig {
                    from: GraphPortRef {
                        node_id: "mic".into(),
                        port: "in".into(),
                    },
                    ..edge("mic", "processor")
                },
                edge("missing-input", "processor"),
                edge("processor", "limiter"),
                edge("limiter", "processor"),
            ],
            ..AudioGraphConfig::default()
        };
        assert_eq!(
            reachable_graph_edges(&graph, &[InputDevice::new("mic", "Microphone")], &[]),
            [false; 4]
        );
        assert!(reachable_graph_edges(&AudioGraphConfig::default(), &[], &[]).is_empty());
    }

    #[test]
    fn adr0269_i5_a3_direct_stops_are_gray_even_if_selected() {
        let mut disabled_edge = edge("mix", "sink");
        disabled_edge.enabled = false;
        let graph = AudioGraphConfig {
            nodes: vec![
                node("muted", GraphNodeKind::Input, true),
                node("live", GraphNodeKind::Input, true),
                node("mix", GraphNodeKind::Mixer, true),
                node("off", GraphNodeKind::GainPan, false),
                node("sink", GraphNodeKind::Output, true),
                node("disabled-sink", GraphNodeKind::Output, true),
            ],
            edges: vec![
                edge("muted", "mix"),
                edge("mix", "off"),
                edge("off", "sink"),
                edge("mix", "disabled-sink"),
                disabled_edge,
                edge("live", "mix"),
                edge("mix", "sink"),
            ],
            ..AudioGraphConfig::default()
        };
        let mut muted = InputDevice::new("muted", "Muted");
        muted.mute = true;
        let mut disabled_sink = OutputDevice::new("disabled-sink", "Disabled");
        disabled_sink.enabled = false;
        let active = reachable_graph_edges(
            &graph,
            &[muted, InputDevice::new("live", "Live")],
            &[OutputDevice::new("sink", "Sink"), disabled_sink],
        );
        assert_eq!(active, [false, false, false, false, false, true, true]);
        for stopped in &active[..5] {
            assert_eq!(graph_edge_color(*stopped, false), TEXT_MUTED);
            assert_eq!(graph_edge_color(*stopped, true), TEXT_MUTED);
        }
    }

    #[test]
    fn adr0269_i5_i6_a3_endpoint_group_requires_a_member_and_series_bypass_stays_live() {
        let mut graph = AudioGraphConfig {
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
            edges: vec![edge("source", "series"), edge("series", "sink")],
        };
        let mut inputs = [
            InputDevice::new("first", "First"),
            InputDevice::new("second", "Second"),
        ];
        let outputs = [OutputDevice::new("speaker", "Speaker")];
        assert_eq!(
            reachable_graph_edges(&graph, &inputs, &outputs),
            [true, false]
        );
        graph.node_groups[2].enabled = true;
        assert_eq!(
            reachable_graph_edges(&graph, &inputs, &outputs),
            [true, true]
        );
        inputs[0].mute = true;
        assert_eq!(
            reachable_graph_edges(&graph, &inputs, &outputs),
            [false, false]
        );
        graph.nodes[1].enabled = true;
        assert_eq!(
            reachable_graph_edges(&graph, &inputs, &outputs),
            [true, true]
        );
        graph.node_groups[0].enabled = false;
        assert_eq!(
            reachable_graph_edges(&graph, &inputs, &outputs),
            [false, false]
        );
    }
}
