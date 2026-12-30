//! Tests of the automatic alignment of root ADR 0297.

use std::collections::BTreeSet;

use voxid::config::{AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind};

use super::auto_align::{Layers, ORDER_SEARCH_LIMIT};
use super::edge_lane_tests::{Rng, cards_behind, edge, frames, group, node, view};
use super::geometry::eval_cubic_bezier;
use super::*;

fn aligned(graph: &AudioGraphConfig) -> AudioGraphConfig {
    let mut next = graph.clone();
    apply_auto_align_layout(&mut next);
    next
}

fn y_of(graph: &AudioGraphConfig, id: &str) -> f32 {
    let node = graph.nodes.iter().find(|n| n.id == id);
    let group = graph.node_groups.iter().find(|g| g.id == id);
    node.map(|n| n.position.y)
        .or_else(|| group.map(|g| g.position.y))
        .expect(id)
}

/// Height at which an edge starts and ends.
fn port_heights(graph: &AudioGraphConfig, link: &GraphEdgeConfig) -> (f32, f32) {
    let cache = GraphRenderCache::build(graph, view(1.0, 1.0), None);
    let segments = &cache.routed_edges[&(link.from.clone(), link.to.clone())];
    (segments[0].0.1, segments[segments.len() - 1].3.1)
}

/// `I1`: no two frames overlap at any zoom and text size, and the frames of one column are 32
/// units apart.
fn assert_frames_apart(graph: &AudioGraphConfig, label: &str) {
    for zoom in [0.5, 1.0, 2.0] {
        for text in [1.0, 1.5, 2.0] {
            let frames = frames(graph, view(zoom, text));
            for (index, (a_id, a)) in frames.iter().enumerate() {
                for (b_id, b) in &frames[index + 1..] {
                    assert!(
                        !rects_intersect(*a, *b),
                        "{label}: {a_id} and {b_id} overlap at zoom {zoom}, text {text}"
                    );
                    if zoom == 1.0 && text == 1.0 && a.0 == b.0 {
                        let (upper, lower) = if a.1 < b.1 { (a, b) } else { (b, a) };
                        let gap = lower.1 - (upper.1 + upper.3);
                        assert!(gap >= 32.0, "{label}: {a_id} and {b_id} are {gap} apart");
                    }
                }
            }
        }
    }
}

/// `I5`: the edges that run to the right do not pass behind another card.
fn assert_lines_clear(graph: &AudioGraphConfig, label: &str) {
    let v = view(1.0, 1.0);
    let cache = GraphRenderCache::build(graph, v, None);
    for link in &graph.edges {
        let left = |id: &str| cache.card(id).unwrap().rect.0;
        if left(&link.from.node_id) < left(&link.to.node_id) {
            let segments = &cache.routed_edges[&(link.from.clone(), link.to.clone())];
            assert_eq!(
                cards_behind(graph, v, link, segments),
                Vec::<String>::new(),
                "{label}: {link:?}"
            );
        }
    }
}

/// `I1` to `I5` for the alignment of `graph`.
fn assert_aligned(graph: &AudioGraphConfig, label: &str) -> AudioGraphConfig {
    let next = aligned(graph);
    assert_frames_apart(&next, label);
    assert_lines_clear(&next, label);

    let mut again = next.clone();
    assert!(!apply_auto_align_layout(&mut again), "{label}: moved again");
    assert_eq!(again, next, "{label}");

    let layers = Layers::new(graph);
    let before = layers.crossings(&layers.initial_order());
    let after = Layers::new(&next);
    let after = after.crossings(&after.initial_order());
    assert!(
        after <= before,
        "{label}: {before} crossings became {after}"
    );

    for (from, to) in layers.connected_ports_in_rows(&next) {
        assert!(
            (from - to).abs() <= 16.0,
            "{label}: ports at {from} and {to}"
        );
    }

    // `I7`: only the positions change.
    let without_positions = |graph: &AudioGraphConfig| {
        let mut graph = graph.clone();
        let zero = NodePosition { x: 0.0, y: 0.0 };
        graph.nodes.iter_mut().for_each(|n| n.position = zero);
        graph.node_groups.iter_mut().for_each(|g| g.position = zero);
        graph
    };
    assert_eq!(without_positions(graph), without_positions(&next));
    next
}

/// Twelve cards and eleven edges: two microphones that pass two groups, a limiter and a splitter,
/// and three more sources that join at the limiter.
fn studio_graph() -> AudioGraphConfig {
    use GraphNodeKind as Kind;
    let at_origin = |id: &str, kind| node(id, kind, 0.0, 0.0);
    let mut graph = AudioGraphConfig {
        nodes: vec![
            at_origin("mic-1", Kind::Input),
            at_origin("mic-2", Kind::Input),
            at_origin("bgm-1", Kind::Input),
            at_origin("bgm-2", Kind::Input),
            at_origin("bgm-3", Kind::Input),
            at_origin("bgm-4", Kind::Input),
            at_origin("a-gain", Kind::GainPan),
            at_origin("a-comp", Kind::Compressor),
            at_origin("a-gate", Kind::NoiseGate),
            at_origin("a-ns", Kind::NoiseSuppressor),
            at_origin("a-eq", Kind::Equalizer),
            at_origin("b-vc", Kind::VoiceConversion),
            at_origin("b-vp", Kind::VoiceProfile),
            at_origin("o-1", Kind::Output),
            at_origin("o-2", Kind::Output),
            node("app", Kind::Input, 32.0, 256.0),
            node("game", Kind::Input, 32.0, 784.0),
            node("gain", Kind::GainPan, 368.0, 848.0),
            node("limiter", Kind::Limiter, 1040.0, 704.0),
            node("splitter", Kind::Splitter, 1280.0, 32.0),
            node("out-2", Kind::Output, 1520.0, 256.0),
            node("out-3", Kind::Output, 1520.0, 368.0),
        ],
        edges: vec![
            edge("mic:out", "group-1:in"),
            edge("bgm:out", "limiter:in"),
            edge("group-2:out", "limiter:in"),
            edge("group-1:out", "group-2:in"),
            edge("app:out", "gain:in"),
            edge("game:out", "limiter:in"),
            edge("gain:out", "limiter:in"),
            edge("limiter:out", "splitter:in"),
            edge("splitter:out", "out-group:in"),
            edge("splitter:out", "out-2:in"),
            edge("splitter:out", "out-3:in"),
        ],
        node_groups: vec![
            group("mic", &["mic-1", "mic-2"], 32.0, 32.0),
            group("bgm", &["bgm-1", "bgm-2", "bgm-3", "bgm-4"], 32.0, 448.0),
            group("group-2", &["b-vc", "b-vp"], 704.0, 32.0),
            group(
                "group-1",
                &["a-gain", "a-comp", "a-gate", "a-ns", "a-eq"],
                368.0,
                32.0,
            ),
            group("out-group", &["o-1", "o-2"], 1520.0, 32.0),
        ],
    };
    for group in &graph.node_groups {
        layout_group_members(group, &mut graph.nodes);
    }
    graph
}

#[test]
fn adr0297_i2_i4_a1_main_flow_of_the_studio_graph_is_straight() {
    let next = assert_aligned(&studio_graph(), "studio");
    let layers = Layers::new(&next);
    let crossings = layers.crossings(&layers.initial_order());
    let heights: Vec<f32> = [
        edge("mic:out", "group-1:in"),
        edge("group-1:out", "group-2:in"),
        edge("group-2:out", "limiter:in"),
        edge("limiter:out", "splitter:in"),
        edge("splitter:out", "out-group:in"),
    ]
    .iter()
    .flat_map(|link| {
        let (from, to) = port_heights(&next, link);
        [from, to]
    })
    .collect();
    let highest = heights.iter().copied().fold(f32::INFINITY, f32::min);
    let lowest = heights.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    println!("ADR0297_STUDIO_CROSSINGS={crossings}");
    println!("ADR0297_STUDIO_PORT_SPREAD={}", lowest - highest);
    assert_eq!(crossings, 0);
    assert!(lowest - highest <= 8.0, "port heights: {heights:?}");
}

#[test]
fn adr0297_i1_i3_empty_and_single_node_graphs() {
    let mut empty = AudioGraphConfig::default();
    assert!(!apply_auto_align_layout(&mut empty));

    for (kind, x) in [
        (GraphNodeKind::Input, 32.0),
        (GraphNodeKind::GainPan, 272.0),
        (GraphNodeKind::Output, 272.0),
    ] {
        let graph = AudioGraphConfig {
            nodes: vec![node("only", kind, 500.0, 700.0)],
            ..AudioGraphConfig::default()
        };
        let next = assert_aligned(&graph, "single");
        assert_eq!(next.nodes[0].position, NodePosition { x, y: 32.0 });
    }
}

#[test]
fn adr0297_i1_i2_cards_without_edges_go_to_the_bottom() {
    let graph = AudioGraphConfig {
        nodes: vec![
            node("alone", GraphNodeKind::GainPan, 0.0, 0.0),
            node("in", GraphNodeKind::Input, 0.0, 100.0),
            node("gain", GraphNodeKind::GainPan, 0.0, 200.0),
            node("late", GraphNodeKind::Limiter, 0.0, 300.0),
            node("out", GraphNodeKind::Output, 0.0, 100.0),
        ],
        edges: vec![
            edge("in:out", "gain:in"),
            edge("in:out", "late:in"),
            edge("gain:out", "out:in"),
            edge("late:out", "out:in"),
        ],
        node_groups: Vec::new(),
    };
    let next = assert_aligned(&graph, "alone");
    assert!(y_of(&next, "gain") < y_of(&next, "late"));
    assert!(y_of(&next, "late") < y_of(&next, "alone"));
}

#[test]
fn adr0297_i1_i3_edges_in_a_ring_finish_without_overlap() {
    let graph = AudioGraphConfig {
        nodes: vec![
            node("in", GraphNodeKind::Input, 0.0, 0.0),
            node("a", GraphNodeKind::GainPan, 0.0, 0.0),
            node("b", GraphNodeKind::GainPan, 0.0, 0.0),
            node("c", GraphNodeKind::GainPan, 0.0, 0.0),
            node("out", GraphNodeKind::Output, 0.0, 0.0),
        ],
        edges: vec![
            edge("in:out", "a:in"),
            edge("a:out", "b:in"),
            edge("b:out", "c:in"),
            edge("c:out", "a:in"),
            edge("c:out", "out:in"),
            edge("b:out", "b:in"),
        ],
        node_groups: Vec::new(),
    };
    let next = aligned(&graph);
    assert_frames_apart(&next, "ring");
    assert!(!apply_auto_align_layout(&mut next.clone()));
}

#[test]
fn adr0297_i3_i4_disabled_edges_do_not_change_the_alignment() {
    let enabled = studio_graph();
    let mut disabled = enabled.clone();
    for link in disabled.edges.iter_mut().step_by(2) {
        link.enabled = false;
    }
    assert_eq!(aligned(&enabled).nodes, aligned(&disabled).nodes);
    assert_eq!(
        aligned(&enabled).node_groups,
        aligned(&disabled).node_groups
    );
}

#[test]
fn adr0297_i1_i4_only_the_topmost_target_of_a_splitter_shares_its_row() {
    let graph = AudioGraphConfig {
        nodes: vec![
            node("in", GraphNodeKind::Input, 0.0, 0.0),
            node("split", GraphNodeKind::Splitter, 0.0, 0.0),
            node("a", GraphNodeKind::Limiter, 0.0, 0.0),
            node("b", GraphNodeKind::GainPan, 0.0, 200.0),
            node("c", GraphNodeKind::GainPan, 0.0, 400.0),
        ],
        edges: vec![
            edge("in:out", "split:in"),
            edge("split:out", "a:in"),
            edge("split:out_a", "b:in"),
            edge("split:out_b", "c:in"),
        ],
        node_groups: Vec::new(),
    };
    let next = assert_aligned(&graph, "splitter");
    let distance = |index: usize| {
        let (from, to) = port_heights(&next, &graph.edges[index]);
        (from - to).abs()
    };
    assert!(distance(0) <= 16.0);
    assert!(distance(1) <= 16.0);
    assert!(distance(2) > 16.0);
    assert!(distance(3) > 16.0);
}

#[test]
fn adr0297_i2_i3_the_upper_of_two_equal_flows_stays_above() {
    for (first, second) in [(10.0, 400.0), (400.0, 10.0)] {
        let graph = AudioGraphConfig {
            nodes: vec![
                node("in-a", GraphNodeKind::Input, 0.0, first),
                node("mid-a", GraphNodeKind::GainPan, 0.0, first),
                node("in-b", GraphNodeKind::Input, 0.0, second),
                node("mid-b", GraphNodeKind::GainPan, 0.0, second),
                node("out", GraphNodeKind::Output, 0.0, 0.0),
            ],
            edges: vec![
                edge("in-a:out", "mid-a:in"),
                edge("in-b:out", "mid-b:in"),
                edge("mid-a:out", "out:in"),
                edge("mid-b:out", "out:in"),
            ],
            node_groups: Vec::new(),
        };
        let next = assert_aligned(&graph, "two flows");
        for part in ["in", "mid"] {
            let (a, b) = (format!("{part}-a"), format!("{part}-b"));
            assert_eq!(y_of(&next, &a) < y_of(&next, &b), first < second);
        }
    }
}

#[test]
fn adr0297_i1_an_empty_group_takes_the_room_of_its_frame() {
    let graph = AudioGraphConfig {
        nodes: vec![
            node("in", GraphNodeKind::Input, 0.0, 0.0),
            node("low", GraphNodeKind::GainPan, 0.0, 300.0),
        ],
        edges: vec![edge("in:out", "empty:in"), edge("in:out", "low:in")],
        node_groups: vec![group("empty", &[], 0.0, 0.0)],
    };
    let next = assert_aligned(&graph, "empty group");
    let room = y_of(&next, "low") - y_of(&next, "empty");
    assert!(room >= GROUP_EMPTY_HEIGHT + 32.0, "room {room}");
}

#[test]
fn adr0297_i2_i5_three_forks_and_joins_keep_the_lines_clear() {
    let mut nodes = vec![node("in", GraphNodeKind::Input, 0.0, 0.0)];
    let mut edges = Vec::new();
    let mut source = "in:out".to_string();
    for stage in 0..3 {
        let (split, mix) = (format!("split-{stage}"), format!("mix-{stage}"));
        nodes.push(node(&split, GraphNodeKind::Splitter, 0.0, 0.0));
        nodes.push(node(&mix, GraphNodeKind::Mixer, 0.0, 0.0));
        edges.push(edge(&source, &format!("{split}:in")));
        for (row, (out, into)) in [("out", "in"), ("out_a", "in_a")].iter().enumerate() {
            let gain = format!("gain-{stage}-{row}");
            // The lower branch starts above the upper one.
            nodes.push(node(
                &gain,
                GraphNodeKind::GainPan,
                0.0,
                -100.0 * row as f32,
            ));
            edges.push(edge(&format!("{split}:{out}"), &format!("{gain}:in")));
            edges.push(edge(&format!("{gain}:out"), &format!("{mix}:{into}")));
        }
        edges.push(edge(&format!("{split}:out_b"), &format!("{mix}:in_b")));
        source = format!("{mix}:out");
    }
    nodes.push(node("out", GraphNodeKind::Output, 0.0, 0.0));
    edges.push(edge(&source, "out:in"));
    let graph = AudioGraphConfig {
        nodes,
        edges,
        node_groups: Vec::new(),
    };
    assert_aligned(&graph, "forks");
}

#[test]
fn adr0297_i5_an_edge_over_three_columns_keeps_one_height() {
    let long = edge("side:out", "out:in");
    let graph = AudioGraphConfig {
        nodes: vec![
            node("in", GraphNodeKind::Input, 0.0, 0.0),
            node("side", GraphNodeKind::Input, 0.0, 100.0),
            node("a", GraphNodeKind::GainPan, 0.0, 0.0),
            node("b", GraphNodeKind::Limiter, 0.0, 0.0),
            node("c", GraphNodeKind::Splitter, 0.0, 0.0),
            node("out", GraphNodeKind::Output, 0.0, 0.0),
        ],
        edges: vec![
            edge("in:out", "a:in"),
            edge("a:out", "b:in"),
            edge("b:out", "c:in"),
            edge("c:out", "out:in"),
            long.clone(),
        ],
        node_groups: Vec::new(),
    };
    let next = assert_aligned(&graph, "long edge");
    let lanes = Layers::new(&next).lane_heights();
    assert_eq!(lanes.len(), 3);
    assert!(lanes.iter().all(|y| *y == lanes[0]), "{lanes:?}");

    let cache = GraphRenderCache::build(&next, view(1.0, 1.0), None);
    let segments = &cache.routed_edges[&(long.from.clone(), long.to.clone())];
    let left = cache.card("a").unwrap().rect.0;
    let c = cache.card("c").unwrap().rect;
    let heights: BTreeSet<i32> = segments
        .iter()
        .flat_map(|&(p0, p1, p2, p3)| {
            (0..=100).map(move |step| eval_cubic_bezier(p0, p1, p2, p3, step as f32 / 100.0))
        })
        .filter(|(x, _)| *x > left && *x < c.0 + c.2)
        .map(|(_, y)| (y * 4.0).round() as i32)
        .collect();
    assert_eq!(heights.len(), 1, "{heights:?}");
}

#[test]
fn adr0297_i1_i2_i3_order_search_stops_above_256_items() {
    assert_eq!(ORDER_SEARCH_LIMIT, 256);
    for (count, crossings) in [(256, 0), (257, 1)] {
        let mut nodes = vec![
            node("in-a", GraphNodeKind::Input, 0.0, 0.0),
            node("in-b", GraphNodeKind::Input, 0.0, 200.0),
            node("mid-a", GraphNodeKind::GainPan, 0.0, 200.0),
            node("mid-b", GraphNodeKind::GainPan, 0.0, 0.0),
        ];
        nodes.extend((4..count).map(|i| {
            let id = format!("spare-{i:03}");
            node(&id, GraphNodeKind::GainPan, 0.0, 300.0 + i as f32)
        }));
        let graph = AudioGraphConfig {
            nodes,
            edges: vec![edge("in-a:out", "mid-a:in"), edge("in-b:out", "mid-b:in")],
            node_groups: Vec::new(),
        };
        let layers = Layers::new(&graph);
        assert_eq!(layers.item_count(), count);
        assert_eq!(layers.crossings(&layers.initial_order()), 1);
        assert_eq!(layers.crossings(&layers.settled_order()), crossings);

        let next = aligned(&graph);
        assert!(!apply_auto_align_layout(&mut next.clone()), "{count}");
        let mut column: Vec<&GraphNodeConfig> = next
            .nodes
            .iter()
            .filter(|n| n.kind == GraphNodeKind::GainPan)
            .collect();
        column.sort_by(|a, b| a.position.y.total_cmp(&b.position.y));
        for pair in column.windows(2) {
            let gap = pair[1].position.y - pair[0].position.y;
            assert!(gap >= node_card_height(pair[0]) + 32.0, "{count}: {gap}");
        }
    }
}

/// A graph with `count` cards and about as many edges, which all lead to a later card.
fn random_graph(rng: &mut Rng, count: usize, edge_count: usize) -> AudioGraphConfig {
    let kinds = GraphNodeKind::intermediate_kinds();
    let mut graph = AudioGraphConfig::default();
    let mut ports = Vec::new();
    let (inputs, outputs) = ((count / 4).max(1), (count / 5).max(1));
    for index in 0..count {
        let id = format!("card-{index:03}");
        let kind = if index < inputs {
            GraphNodeKind::Input
        } else if index >= count - outputs {
            GraphNodeKind::Output
        } else {
            kinds[rng.below(kinds.len())]
        };
        let (x, y) = (rng.below(1500) as f32, rng.below(1200) as f32);
        let (ins, outs) = kind.ports();
        if ins.len() <= 1 && outs.len() <= 1 && rng.below(4) == 0 {
            let members: Vec<String> = (0..=rng.below(4)).map(|m| format!("{id}-{m}")).collect();
            graph
                .nodes
                .extend(members.iter().map(|m| node(m, kind, 0.0, 0.0)));
            let members: Vec<&str> = members.iter().map(String::as_str).collect();
            graph.node_groups.push(group(&id, &members, x, y));
            ports.push((id, ins, outs));
        } else if !ins.is_empty() && !outs.is_empty() && rng.below(12) == 0 {
            graph.node_groups.push(group(&id, &[], x, y));
            ports.push((id, &["in"][..], &["out"][..]));
        } else {
            graph.nodes.push(node(&id, kind, x, y));
            ports.push((id, ins, outs));
        }
    }
    for group in &graph.node_groups {
        layout_group_members(group, &mut graph.nodes);
    }
    let mut seen = BTreeSet::new();
    for _ in 0..edge_count * 20 {
        if graph.edges.len() == edge_count {
            break;
        }
        let from = rng.below(count - outputs);
        let to = inputs.max(from + 1) + rng.below(count - inputs.max(from + 1));
        let (from, to) = (&ports[from], &ports[to]);
        let link = edge(
            &format!("{}:{}", from.0, from.2[rng.below(from.2.len())]),
            &format!("{}:{}", to.0, to.1[rng.below(to.1.len())]),
        );
        if seen.insert((link.from.clone(), link.to.clone())) {
            graph.edges.push(link);
        }
    }
    graph
}

#[test]
fn adr0297_i1_i2_i3_i4_i5_a2_random_graphs() {
    let mut rng = Rng::new(297);
    let (mut before, mut after) = (0, 0);
    for index in 0..200 {
        let count = [8, 14, 30][index % 3];
        let graph = random_graph(&mut rng, count, count);
        let next = assert_aligned(&graph, &format!("graph {index} with {count} cards"));
        let layers = Layers::new(&graph);
        before += layers.crossings(&layers.initial_order());
        let layers = Layers::new(&next);
        after += layers.crossings(&layers.initial_order());
    }
    println!("ADR0297_RANDOM_CROSSINGS={before}->{after}");
    assert!(after * 2 < before, "{before} crossings became {after}");
}

/// Prints the times that `docs/budgets.md` limits. Only a release build gives values to compare.
#[test]
fn adr0297_a3_time_of_alignment_and_routing() {
    let median = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    };
    let rounds = if cfg!(debug_assertions) { 1 } else { 21 };
    for (count, edges, routes) in [(50, 60, true), (300, 330, false)] {
        let graph = random_graph(&mut Rng::new(50), count, edges);
        assert_eq!(graph.edges.len(), edges);
        let times = (0..rounds)
            .map(|_| {
                let mut next = graph.clone();
                let start = std::time::Instant::now();
                assert!(apply_auto_align_layout(&mut next));
                if routes {
                    std::hint::black_box(GraphRenderCache::build(&next, view(1.0, 1.0), None));
                }
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        let items = Layers::new(&graph).item_count();
        println!("ADR0297_ITEMS_{count}={items}");
        println!("ADR0297_ALIGN_{count}_MS={:.3}", median(times));
    }
}
