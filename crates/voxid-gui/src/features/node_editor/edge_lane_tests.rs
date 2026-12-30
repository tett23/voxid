//! Tests of the lane routing rules of root ADR 0297.

use std::collections::{BTreeMap, BTreeSet};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    NodeGroupConfig, NodePosition,
};

use super::geometry::{BezierQuad, eval_cubic_bezier};
use super::*;

pub(super) fn node(id: &str, kind: GraphNodeKind, x: f32, y: f32) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: None,
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

pub(super) fn group(id: &str, members: &[&str], x: f32, y: f32) -> NodeGroupConfig {
    NodeGroupConfig {
        id: id.to_string(),
        name: id.to_string(),
        node_ids: members.iter().map(|m| (*m).to_string()).collect(),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
    }
}

pub(super) fn port(node_id: &str, port: &str) -> GraphPortRef {
    GraphPortRef {
        node_id: node_id.to_string(),
        port: port.to_string(),
    }
}

/// An edge written as `node:port`.
pub(super) fn edge(from: &str, to: &str) -> GraphEdgeConfig {
    let parse = |text: &str| {
        let (node_id, name) = text.split_once(':').expect("node:port");
        port(node_id, name)
    };
    GraphEdgeConfig {
        from: parse(from),
        to: parse(to),
        enabled: true,
    }
}

pub(super) fn view(zoom: f32, text_scale: f32) -> GraphView {
    GraphView::new((0.0, 0.0), zoom, text_scale)
}

/// Deterministic numbers for the random graphs (xorshift64).
pub(super) struct Rng(u64);

impl Rng {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub(super) fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % bound as u64) as usize
    }
}

/// Every standalone card and group frame as drawn.
pub(super) fn frames(graph: &AudioGraphConfig, view: GraphView) -> Vec<(String, RectF32)> {
    let cache = GraphRenderCache::build(graph, view, None);
    graph
        .nodes
        .iter()
        .map(|n| &n.id)
        .filter(|id| !is_node_in_any_group(id, &graph.node_groups))
        .chain(graph.node_groups.iter().map(|g| &g.id))
        .filter_map(|id| Some((id.clone(), cache.card(id)?.rect)))
        .collect()
}

/// Whether the drawn line enters the inside of `rect`.
pub(super) fn line_enters(segments: &[BezierQuad], rect: RectF32) -> bool {
    let (x, y, w, h) = rect;
    segments.iter().any(|&(p0, p1, p2, p3)| {
        (0..=200).any(|step| {
            let (px, py) = eval_cubic_bezier(p0, p1, p2, p3, step as f32 / 200.0);
            px > x + 0.01 && px < x + w - 0.01 && py > y + 0.01 && py < y + h - 0.01
        })
    })
}

/// Ids of the cards that the edge runs behind, without its own two ends.
pub(super) fn cards_behind(
    graph: &AudioGraphConfig,
    view: GraphView,
    edge: &GraphEdgeConfig,
    segments: &[BezierQuad],
) -> Vec<String> {
    frames(graph, view)
        .into_iter()
        .filter(|(id, _)| *id != edge.from.node_id && *id != edge.to.node_id)
        .filter(|(_, rect)| line_enters(segments, *rect))
        .map(|(id, _)| id)
        .collect()
}

fn routed(graph: &AudioGraphConfig, view: GraphView, edge: &GraphEdgeConfig) -> Vec<BezierQuad> {
    GraphRenderCache::build(graph, view, None).routed_edges[&(edge.from.clone(), edge.to.clone())]
        .clone()
}

/// The horizontal parts of a line as `(x0, x1, y)`.
fn runs(segments: &[BezierQuad]) -> Vec<(f32, f32, f32)> {
    segments
        .iter()
        .filter(|q| q.0.1 == q.3.1 && q.0.1 == q.1.1 && q.0.1 == q.2.1)
        .map(|q| (q.0.0, q.3.0, q.0.1))
        .collect()
}

/// The parts of a line that change the height, as `(x0, x1)`.
fn bends(segments: &[BezierQuad]) -> Vec<(f32, f32)> {
    segments
        .iter()
        .filter(|q| q.0.1 != q.3.1)
        .map(|q| (q.0.0, q.3.0))
        .collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.05
}

/// The line that root ADR 0127 draws for the same cards.
fn detour(graph: &AudioGraphConfig, view: GraphView, edge: &GraphEdgeConfig) -> Vec<BezierQuad> {
    let drawn = routed(graph, view, edge);
    let obstacles: Vec<EdgeObstacleRect> = frames(graph, view)
        .into_iter()
        .map(|(id, rect)| EdgeObstacleRect { id, rect })
        .collect();
    let excluded = [edge.from.node_id.as_str(), edge.to.node_id.as_str()];
    edge_routed_segments(
        drawn[0].0,
        0.0,
        drawn[drawn.len() - 1].3,
        (0.0, 0.0),
        view.scale(),
        &obstacles,
        &excluded,
    )
}

#[test]
fn adr0297_i5_line_uses_the_free_lane_between_two_cards() {
    let link = edge("a:out", "b:in");
    let graph = AudioGraphConfig {
        nodes: vec![
            node("a", GraphNodeKind::GainPan, 32.0, 32.0),
            node("upper", GraphNodeKind::GainPan, 272.0, 32.0),
            node("lower", GraphNodeKind::GainPan, 272.0, 177.0),
            node("b", GraphNodeKind::GainPan, 512.0, 160.0),
        ],
        edges: vec![link.clone()],
        node_groups: Vec::new(),
    };
    for (zoom, text) in [(1.0, 1.0), (0.5, 1.0), (2.0, 1.0), (1.0, 2.0)] {
        let v = view(zoom, text);
        let segments = routed(&graph, v, &link);
        assert_eq!(
            cards_behind(&graph, v, &link, &segments),
            Vec::<String>::new()
        );
        let upper = frames(&graph, v)[1].1;
        let lane = upper.1 + upper.3 + 16.0 * v.scale();
        assert!(
            runs(&segments).iter().any(|run| near(run.2, lane)),
            "zoom {zoom}, text {text}: no part at {lane}: {segments:?}"
        );
    }
}

#[test]
fn adr0297_i5_line_prefers_the_outgoing_height_then_the_incoming_height() {
    let link = edge("a:out", "b:in");
    let mut graph = AudioGraphConfig {
        nodes: vec![
            node("a", GraphNodeKind::GainPan, 32.0, 32.0),
            node("mid", GraphNodeKind::GainPan, 272.0, 304.0),
            node("b", GraphNodeKind::GainPan, 512.0, 304.0),
        ],
        edges: vec![link.clone()],
        node_groups: Vec::new(),
    };
    let v = view(1.0, 1.0);

    // The outgoing height (92.5) is free: bend right before the target.
    assert_eq!(bends(&routed(&graph, v, &link)), vec![(448.0, 512.0)]);

    // Only the incoming height (364.5) is free: bend right after the source.
    graph.nodes[1].position.y = 32.0;
    assert_eq!(bends(&routed(&graph, v, &link)), vec![(208.0, 272.0)]);
}

#[test]
fn adr0297_i5_bend_moves_past_a_wide_card_in_the_source_column() {
    let link = edge("a:out", "b:in");
    let graph = AudioGraphConfig {
        nodes: vec![
            node("a", GraphNodeKind::GainPan, 32.0, 32.0),
            node("mid", GraphNodeKind::GainPan, 400.0, 32.0),
            node("b", GraphNodeKind::GainPan, 700.0, 300.0),
        ],
        edges: vec![link.clone()],
        node_groups: vec![group("wide", &[], 32.0, 150.0)],
    };
    let v = view(1.0, 1.0);
    let segments = routed(&graph, v, &link);
    assert_eq!(
        cards_behind(&graph, v, &link, &segments),
        Vec::<String>::new()
    );
    let bends = bends(&segments);
    assert_eq!(bends.len(), 1, "{segments:?}");
    assert!(
        bends[0].0 >= 292.0 && bends[0].0 <= 300.0,
        "the bend starts at the right end of `wide`: {bends:?}"
    );
}

#[test]
fn adr0297_i5_lines_of_different_ports_keep_apart_and_one_port_may_share() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            node("split", GraphNodeKind::Splitter, 32.0, 60.0),
            node("wall", GraphNodeKind::Splitter, 272.0, 90.0),
            node("mix", GraphNodeKind::Mixer, 512.0, 60.0),
        ],
        edges: vec![edge("split:out", "mix:in"), edge("split:out_a", "mix:in_a")],
        node_groups: Vec::new(),
    };
    let v = view(1.0, 1.0);
    let lane_of = |graph: &AudioGraphConfig, index: usize| {
        runs(&routed(graph, v, &graph.edges[index]))
            .iter()
            .map(|run| run.2)
            .fold(f32::INFINITY, f32::min)
    };
    assert!(near(lane_of(&graph, 0), 74.0));
    assert!(near(lane_of(&graph, 1), 66.0));

    graph.edges[1] = edge("split:out", "mix:in_a");
    assert!(near(lane_of(&graph, 0), 74.0));
    assert!(near(lane_of(&graph, 1), 74.0));
}

#[test]
fn adr0297_i6_i8_narrow_gap_and_backward_edges_keep_the_detour() {
    let link = edge("a:out", "b:in");
    let graph_at = |x: f32| AudioGraphConfig {
        nodes: vec![
            node("a", GraphNodeKind::GainPan, 320.0, 32.0),
            node("b", GraphNodeKind::GainPan, x, 200.0),
        ],
        edges: vec![link.clone()],
        node_groups: Vec::new(),
    };
    for zoom in [0.5, 1.0, 2.0] {
        let v = view(zoom, 1.0);
        for x in [0.0, 320.0, 496.0, 527.0] {
            let graph = graph_at(x);
            assert_eq!(
                routed(&graph, v, &link),
                detour(&graph, v, &link),
                "x {x}, zoom {zoom}"
            );
        }
        // 32 units of room are enough, and the bend is as wide as the room.
        let bends = bends(&routed(&graph_at(528.0), v, &link));
        assert_eq!(
            bends,
            vec![(496.0 * v.scale(), 528.0 * v.scale())],
            "zoom {zoom}"
        );
    }
    let empty = GraphRenderCache::build(&AudioGraphConfig::default(), view(1.0, 1.0), None);
    assert!(empty.routed_edges.is_empty());
}

#[test]
fn adr0297_i6_hit_test_finds_every_point_of_a_long_line() {
    let link = edge("a:out", "b:in");
    let graph = AudioGraphConfig {
        nodes: vec![
            node("a", GraphNodeKind::GainPan, 32.0, 32.0),
            node("b", GraphNodeKind::GainPan, 2400.0, 304.0),
        ],
        edges: vec![link.clone()],
        node_groups: Vec::new(),
    };
    let cache = GraphRenderCache::build(&graph, view(1.0, 1.0), None);
    for &(p0, p1, p2, p3) in &cache.routed_edges[&(link.from.clone(), link.to.clone())] {
        for step in 0..=500 {
            let (x, y) = eval_cubic_bezier(p0, p1, p2, p3, step as f32 / 500.0);
            let hit = hit_test_edge_with_cache((x, y + 3.0), &graph.edges, &cache);
            assert!(hit.is_some(), "missed the line at ({x}, {y})");
        }
    }
}

/// Cards on a loose grid, as a person would place them, with a few of them moved sideways.
fn hand_placed(seed: u64) -> AudioGraphConfig {
    let mut rng = Rng::new(seed);
    let kinds = [
        GraphNodeKind::GainPan,
        GraphNodeKind::Limiter,
        GraphNodeKind::Splitter,
        GraphNodeKind::Mixer,
    ];
    let mut nodes = Vec::new();
    let mut node_groups = Vec::new();
    let mut ends: Vec<(String, usize, GraphNodeKind)> = Vec::new();
    for column in 0..4 {
        let mut y = 32.0 + rng.below(6) as f32 * 16.0;
        for row in 0..3 {
            let x = 32.0 + column as f32 * 336.0 + rng.below(8) as f32 * 16.0;
            let id = format!("c{column}{row}");
            let kind = kinds[rng.below(kinds.len())];
            if rng.below(4) == 0 {
                let member = format!("{id}-m");
                nodes.push(node(
                    &member,
                    GraphNodeKind::GainPan,
                    x + GROUP_PAD_X,
                    y + GROUP_PAD_TOP,
                ));
                node_groups.push(group(&id, &[&member], x, y));
                ends.push((id, column, GraphNodeKind::GainPan));
            } else {
                nodes.push(node(&id, kind, x, y));
                ends.push((id, column, kind));
            }
            y += 176.0 + rng.below(5) as f32 * 16.0;
        }
    }
    let mut seen = BTreeSet::new();
    let mut edges = Vec::new();
    for _ in 0..14 {
        let (from, to) = (&ends[rng.below(12)], &ends[rng.below(12)]);
        let outs = from.2.ports().1;
        let ins = to.2.ports().0;
        let link = edge(
            &format!("{}:{}", from.0, outs[rng.below(outs.len())]),
            &format!("{}:{}", to.0, ins[rng.below(ins.len())]),
        );
        if from.0 != to.0 && seen.insert((link.from.clone(), link.to.clone())) {
            edges.push(link);
        }
    }
    AudioGraphConfig {
        nodes,
        edges,
        node_groups,
    }
}

#[test]
fn adr0297_i6_i8_hand_placed_lines_join_the_ports_and_avoid_cards() {
    let mut lanes = 0;
    let mut detours = 0;
    for seed in 1..=60 {
        let graph = hand_placed(seed);
        let v = view([0.5, 1.0, 2.0][seed as usize % 3], 1.0);
        let cache = GraphRenderCache::build(&graph, v, None);

        // The order of the lists in the file does not matter.
        let mut shuffled = graph.clone();
        shuffled.nodes.reverse();
        shuffled.edges.reverse();
        shuffled.node_groups.reverse();
        let again = GraphRenderCache::build(&shuffled, v, None);
        assert_eq!(cache.routed_edges, again.routed_edges, "seed {seed}");

        let kind_ports = |id: &str| {
            graph
                .nodes
                .iter()
                .find(|n| n.id == id)
                .map_or((&["in"][..], &["out"][..]), |n| n.kind.ports())
        };
        for link in &graph.edges {
            let segments = &cache.routed_edges[&(link.from.clone(), link.to.clone())];
            let row = |ports: &[&str], name: &str| ports.iter().position(|p| *p == name).unwrap();
            let start = cache
                .card(&link.from.node_id)
                .unwrap()
                .port(
                    PortChipDirection::Output,
                    row(kind_ports(&link.from.node_id).1, &link.from.port),
                    &link.from.port,
                )
                .0;
            let end = cache
                .card(&link.to.node_id)
                .unwrap()
                .port(
                    PortChipDirection::Input,
                    row(kind_ports(&link.to.node_id).0, &link.to.port),
                    &link.to.port,
                )
                .0;
            assert_eq!(segments[0].0, start, "seed {seed}");
            assert_eq!(segments[segments.len() - 1].3, end, "seed {seed}");
            for pair in segments.windows(2) {
                assert_eq!(pair[0].3, pair[1].0, "seed {seed}");
            }
            let from = cache.card(&link.from.node_id).unwrap().rect;
            let to = cache.card(&link.to.node_id).unwrap().rect;
            if to.0 - (from.0 + from.2) < 32.0 * v.scale() {
                assert_eq!(*segments, detour(&graph, v, link), "seed {seed}");
            } else if *segments == detour(&graph, v, link) {
                detours += 1;
            } else {
                lanes += 1;
                assert_eq!(
                    cards_behind(&graph, v, link, segments),
                    Vec::<String>::new(),
                    "seed {seed}, {link:?}"
                );
            }
        }
    }
    assert!(
        lanes * 10 >= (lanes + detours) * 9,
        "{lanes} lanes and {detours} detours"
    );
}
