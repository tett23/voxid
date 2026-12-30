use super::geometry::{EDGE_AVOID_MARGIN_PX, edge_bezier_geometry, eval_cubic_bezier};
use super::layout::{
    EndpointFrameBorder, FrameDropState, find_drop_target_group_id, find_drop_target_group_id_at,
    group_chrome_metrics, group_frame_rect_px, node_context_menu_item_count,
};
use super::*;
use std::collections::BTreeMap;

use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Styled,
    Window, div, point, px,
};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    NodeGroupConfig, NodePosition,
};

use crate::bridge::GuiEngineBridge;
use crate::ui::accessibility::{blend_srgb_over, meets_wcag_aa_non_text};
use crate::ui::icons::ICON_SIZE_XS_PX;
use crate::ui::overlay::ContextMenuFrame;
use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_WINDOW, BORDER_SUBTLE,
    WCAG_TARGET_MIN_PX,
};

fn node_ports_y(zoom: f32) -> (f32, f32) {
    let y = (NODE_HEADER_HEIGHT + 12.0) * zoom;
    (y, y)
}

fn test_node(id: &str, x: f32, y: f32) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind: GraphNodeKind::GainPan,
        label: None,
        device_id: None,
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

#[test]
fn snap_node_position_aligns_to_existing_nodes_and_grid() {
    let graph = AudioGraphConfig {
        nodes: vec![test_node("a", 105.0, 203.0), test_node("b", 300.0, 400.0)],
        edges: Vec::new(),
        node_groups: Vec::new(),
    };

    // Near node "a" X and Y -> snaps to (105.0, 203.0) with guides
    let (snapped, gx, gy) =
        snap_endpoint_position(NodePosition { x: 112.0, y: 196.0 }, Some("b"), &graph);
    assert_eq!(snapped.x, 105.0);
    assert_eq!(snapped.y, 203.0);
    assert_eq!(gx, Some(105.0));
    assert_eq!(gy, Some(203.0));

    // Far from other nodes -> snaps to 16px grid without guides
    let (grid_snapped, gx2, gy2) =
        snap_endpoint_position(NodePosition { x: 53.0, y: 74.0 }, Some("b"), &graph);
    assert_eq!(grid_snapped.x, 48.0);
    assert_eq!(grid_snapped.y, 80.0);
    assert_eq!(gx2, None);
    assert_eq!(gy2, None);
}

fn test_node_with_kind(id: &str, kind: GraphNodeKind, x: f32, y: f32) -> GraphNodeConfig {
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

fn test_edge(from_id: &str, from_port: &str, to_id: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_id.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_id.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

#[test]
fn adr0065_i1_auto_align_preserves_one_grid_vertical_gap() {
    let empty = AudioGraphConfig::default();
    assert!(compute_auto_align_positions(&empty).is_empty());

    let gain = test_node_with_kind("gain", GraphNodeKind::GainPan, 0.0, 10.0);
    let comp = test_node_with_kind("comp", GraphNodeKind::Compressor, 0.0, 20.0);
    let vc = test_node_with_kind("vc", GraphNodeKind::VoiceConversion, 0.0, 30.0);
    let split = test_node_with_kind("split", GraphNodeKind::Splitter, 0.0, 40.0);
    let mix = test_node_with_kind("mix", GraphNodeKind::Mixer, 0.0, 50.0);

    assert_eq!(node_card_height(&gain), 76.0);
    assert_eq!(node_card_height(&comp), 96.0);
    assert_eq!(node_card_height(&vc), 96.0);
    assert_eq!(node_card_height(&split), 132.0);
    assert_eq!(node_card_height(&mix), 132.0);

    let graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("in", GraphNodeKind::Input, 0.0, 0.0),
            gain,
            comp,
            vc,
            split,
            mix,
            test_node_with_kind("out", GraphNodeKind::Output, 500.0, 0.0),
        ],
        edges: vec![
            test_edge("in", "out", "gain", "in"),
            test_edge("gain", "out", "out", "in"),
            test_edge("in", "out", "comp", "in"),
            test_edge("comp", "out", "out", "in"),
            test_edge("in", "out", "vc", "in"),
            test_edge("vc", "out", "out", "in"),
            test_edge("in", "out", "split", "in"),
            test_edge("split", "out1", "out", "in"),
            test_edge("in", "out", "mix", "in1"),
            test_edge("mix", "out", "out", "in"),
        ],
        node_groups: Vec::new(),
    };

    let aligned = compute_auto_align_positions(&graph);
    let mut col1: Vec<(&GraphNodeConfig, f32)> = graph
        .nodes
        .iter()
        .filter(|n| !matches!(n.kind, GraphNodeKind::Input | GraphNodeKind::Output))
        .map(|n| (n, aligned[&n.id].y))
        .collect();
    col1.sort_by(|a, b| a.1.total_cmp(&b.1));

    for pair in col1.windows(2) {
        let (u_node, y_u) = pair[0];
        let (_v_node, y_v) = pair[1];
        let gap = y_v - (y_u + node_card_height(u_node));
        assert!(
            gap >= AUTO_ALIGN_MIN_VERTICAL_GAP_PX,
            "gap after {} too small: {gap}",
            u_node.id
        );
        assert!(gap >= NODE_GRID_SNAP_PX);
    }
}

#[test]
fn adr0065_i2_auto_align_coordinates_are_grid_snapped() {
    let single = AudioGraphConfig {
        nodes: vec![test_node_with_kind(
            "g1",
            GraphNodeKind::GainPan,
            13.0,
            17.0,
        )],
        edges: Vec::new(),
        node_groups: Vec::new(),
    };
    let single_aligned = compute_auto_align_positions(&single);
    assert_eq!(single_aligned["g1"], NodePosition { x: 272.0, y: 32.0 });

    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("in", GraphNodeKind::Input, 5.0, 9.0),
            test_node_with_kind("gain", GraphNodeKind::GainPan, 11.0, 15.0),
            test_node_with_kind("comp", GraphNodeKind::Compressor, 13.0, 25.0),
            test_node_with_kind("split", GraphNodeKind::Splitter, 17.0, 35.0),
            test_node_with_kind("out", GraphNodeKind::Output, 503.0, 19.0),
        ],
        edges: vec![
            test_edge("in", "out", "gain", "in"),
            test_edge("gain", "out", "out", "in"),
            test_edge("in", "out", "comp", "in"),
            test_edge("comp", "out", "out", "in"),
            test_edge("in", "out", "split", "in"),
            test_edge("split", "out1", "out", "in"),
        ],
        node_groups: Vec::new(),
    };

    let aligned = compute_auto_align_positions(&graph);
    for (id, pos) in &aligned {
        assert_eq!(pos.x % NODE_GRID_SNAP_PX, 0.0, "x not snapped for {id}");
        assert_eq!(pos.y % NODE_GRID_SNAP_PX, 0.0, "y not snapped for {id}");
    }

    for node in &mut graph.nodes {
        node.position = aligned[&node.id];
    }
    for node in &graph.nodes {
        let (snapped, _, _) = snap_endpoint_position(node.position, Some(&node.id), &graph);
        assert_eq!(
            snapped, node.position,
            "snap_endpoint_position changed aligned coordinate for {}",
            node.id
        );
    }
}

#[test]
fn adr0065_i3_auto_align_keeps_horizontal_layer_pitch() {
    let serial = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("in", GraphNodeKind::Input, 0.0, 0.0),
            test_node_with_kind("a", GraphNodeKind::GainPan, 0.0, 0.0),
            test_node_with_kind("b", GraphNodeKind::Compressor, 0.0, 0.0),
            test_node_with_kind("out", GraphNodeKind::Output, 0.0, 0.0),
        ],
        edges: vec![
            test_edge("in", "out", "a", "in"),
            test_edge("a", "out", "b", "in"),
            test_edge("b", "out", "out", "in"),
        ],
        node_groups: Vec::new(),
    };

    let aligned = compute_auto_align_positions(&serial);
    assert_eq!(aligned["in"].x, AUTO_ALIGN_START_X);
    assert_eq!(aligned["a"].x - aligned["in"].x, 240.0);
    assert_eq!(aligned["b"].x - aligned["a"].x, 240.0);
    assert_eq!(aligned["out"].x - aligned["b"].x, 240.0);
}

#[test]
fn adr0120_i1_i2_auto_align_groups_prevent_overlap_and_align_members() {
    let mut empty = AudioGraphConfig::default();
    assert!(!apply_auto_align_layout(&mut empty));
    assert!(compute_auto_align_positions(&empty).is_empty());

    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("in", GraphNodeKind::Input, 500.0, 200.0),
            test_node_with_kind("g1", GraphNodeKind::GainPan, 900.0, 600.0),
            test_node_with_kind("g2", GraphNodeKind::Equalizer, 50.0, 700.0),
            test_node_with_kind("comp", GraphNodeKind::Compressor, 120.0, 150.0),
            test_node_with_kind("out", GraphNodeKind::Output, 10.0, 10.0),
        ],
        edges: vec![
            test_edge("in", "out", "grp-1", "in"),
            test_edge("grp-1", "out", "out", "in"),
            test_edge("in", "out", "comp", "in"),
            test_edge("comp", "out", "out", "in"),
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["g1".to_string(), "g2".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 100.0 },
        }],
    };

    let computed = compute_auto_align_positions(&graph);
    assert!(apply_auto_align_layout(&mut graph));

    for node in &graph.nodes {
        assert_eq!(computed.get(&node.id), Some(&node.position));
    }
    for group in &graph.node_groups {
        assert_eq!(computed.get(&group.id), Some(&group.position));
    }

    let mut endpoint_bounds: Vec<(String, (f32, f32, f32, f32))> = Vec::new();
    for node in &graph.nodes {
        if !is_node_in_any_group(&node.id, &graph.node_groups) {
            endpoint_bounds.push((
                node.id.clone(),
                endpoint_bounds_world(&graph, &node.id).expect("standalone node bounds"),
            ));
        }
    }
    for group in &graph.node_groups {
        endpoint_bounds.push((
            group.id.clone(),
            endpoint_bounds_world(&graph, &group.id).expect("group bounds"),
        ));
    }
    for i in 0..endpoint_bounds.len() {
        for j in (i + 1)..endpoint_bounds.len() {
            assert!(
                !rects_intersect(endpoint_bounds[i].1, endpoint_bounds[j].1),
                "endpoints {} and {} intersect: {:?} vs {:?}",
                endpoint_bounds[i].0,
                endpoint_bounds[j].0,
                endpoint_bounds[i].1,
                endpoint_bounds[j].1
            );
        }
    }

    let group = &graph.node_groups[0];
    let (gx, gy, gw, gh) = compute_group_bounds(group, &graph.nodes).expect("group bounds");
    assert_eq!(group.position.x, 272.0);
    for nid in &group.node_ids {
        let member = graph.nodes.iter().find(|n| &n.id == nid).expect("member");
        let nh = node_card_height_for_group_state(member, true);
        assert!(
            member.position.x >= gx
                && member.position.y >= gy
                && member.position.x + NODE_WIDTH <= gx + gw
                && member.position.y + nh <= gy + gh,
            "member {nid} outside group bounds: {:?} not in {:?}",
            (member.position.x, member.position.y, NODE_WIDTH, nh),
            (gx, gy, gw, gh)
        );
    }
}

#[test]
fn adr0120_i3_i4_auto_align_expands_column_pitch_for_wide_groups_and_snaps() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("in", GraphNodeKind::Input, 0.0, 0.0),
            test_node_with_kind("g1", GraphNodeKind::GainPan, 0.0, 0.0),
            test_node_with_kind("g2", GraphNodeKind::GainPan, 0.0, 0.0),
            test_node_with_kind("comp", GraphNodeKind::Compressor, 0.0, 120.0),
            test_node_with_kind("out", GraphNodeKind::Output, 0.0, 0.0),
        ],
        edges: vec![
            test_edge("in", "out", "grp-1", "in"),
            test_edge("grp-1", "out", "out", "in"),
            test_edge("in", "out", "comp", "in"),
            test_edge("comp", "out", "out", "in"),
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["g1".to_string(), "g2".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 0.0, y: 40.0 },
        }],
    };

    assert!(apply_auto_align_layout(&mut graph));

    let in_pos = graph.nodes.iter().find(|n| n.id == "in").unwrap().position;
    let comp_pos = graph
        .nodes
        .iter()
        .find(|n| n.id == "comp")
        .unwrap()
        .position;
    let out_pos = graph.nodes.iter().find(|n| n.id == "out").unwrap().position;
    let grp = &graph.node_groups[0];
    let (_, grp_y, grp_w, grp_h) = compute_group_bounds(grp, &graph.nodes).unwrap();

    assert_eq!(in_pos.x, AUTO_ALIGN_START_X);
    assert_eq!(grp.position.x, 272.0);
    assert_eq!(comp_pos.x, 272.0);
    assert_eq!(grp_w, GROUP_MIN_WIDTH);
    assert_eq!(out_pos.x - grp.position.x, 336.0);
    assert_eq!(out_pos.x, 608.0);

    for node in &graph.nodes {
        if !is_node_in_any_group(&node.id, &graph.node_groups) {
            assert_eq!(node.position.x % NODE_GRID_SNAP_PX, 0.0);
            assert_eq!(node.position.y % NODE_GRID_SNAP_PX, 0.0);
        }
    }
    for group in &graph.node_groups {
        assert_eq!(group.position.x % NODE_GRID_SNAP_PX, 0.0);
        assert_eq!(group.position.y % NODE_GRID_SNAP_PX, 0.0);
    }

    let vertical_gap = comp_pos.y - (grp_y + grp_h);
    assert!(
        vertical_gap >= AUTO_ALIGN_MIN_VERTICAL_GAP_PX,
        "vertical gap {vertical_gap} < {AUTO_ALIGN_MIN_VERTICAL_GAP_PX}"
    );

    let snapshot = graph.clone();
    assert!(!apply_auto_align_layout(&mut graph));
    assert_eq!(graph, snapshot);
}

#[test]
fn hit_test_edge_detects_click_near_cubic_bezier() {
    let mut node_positions = BTreeMap::new();
    node_positions.insert("in-1".to_string(), (0.0, 0.0, 0, 1));
    node_positions.insert("out-1".to_string(), (400.0, 100.0, 1, 0));

    let edge = GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "in-1".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "out-1".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    };

    let (p0, p1, p2, p3) = edge_bezier_geometry((0.0, 0.0), (400.0, 100.0), 1.0);
    let mid = eval_cubic_bezier(p0, p1, p2, p3, 0.5);

    let hit = hit_test_edge(
        (mid.0, mid.1 + 3.0),
        std::slice::from_ref(&edge),
        &node_positions,
        1.0,
    );
    assert!(hit.is_some());

    let miss = hit_test_edge((mid.0, mid.1 + 60.0), &[edge], &node_positions, 1.0);
    assert!(miss.is_none());
}

#[test]
fn adr0127_i1_i2_edge_routed_segments_keeps_single_bezier_without_obstacles() {
    let from = (32.0, 32.0);
    let from_w = NODE_WIDTH;
    let to = (500.0, 32.0);
    let zoom = 1.0;
    let default_quad = edge_bezier_geometry_with_width(from, from_w, to, node_ports_y(zoom), zoom);

    let empty_res = edge_routed_segments(from, from_w, to, node_ports_y(zoom), zoom, &[], &[]);
    assert_eq!(empty_res, vec![default_quad]);

    let far_obstacle = EdgeObstacleRect {
        id: "far-node".to_string(),
        rect: (260.0, 260.0, 176.0, 96.0),
    };
    let far_res = edge_routed_segments(
        from,
        from_w,
        to,
        node_ports_y(zoom),
        zoom,
        &[far_obstacle],
        &[],
    );
    assert_eq!(far_res, vec![default_quad]);
    assert_eq!(far_res[0].0, default_quad.0);
    assert_eq!(far_res[0].3, default_quad.3);
}

#[test]
fn adr0127_i3_edge_routed_segments_excludes_endpoints_and_group_members() {
    let from = (32.0, 32.0);
    let from_w = 260.0;
    let to = (560.0, 32.0);
    let zoom = 1.0;
    let default_quad = edge_bezier_geometry_with_width(from, from_w, to, node_ports_y(zoom), zoom);

    let obstacles = vec![
        EdgeObstacleRect {
            id: "grp-from".to_string(),
            rect: (32.0, 32.0, 260.0, 180.0),
        },
        EdgeObstacleRect {
            id: "member-1".to_string(),
            rect: (240.0, 48.0, 176.0, 80.0),
        },
        EdgeObstacleRect {
            id: "node-to".to_string(),
            rect: (560.0, 32.0, 176.0, 80.0),
        },
    ];
    let res = edge_routed_segments(
        from,
        from_w,
        to,
        node_ports_y(zoom),
        zoom,
        &obstacles,
        &["grp-from", "member-1", "node-to"],
    );
    assert_eq!(res, vec![default_quad]);
}

#[test]
fn adr0127_i4_edge_routed_segments_avoids_intermediate_obstacle_and_breaks_ties() {
    let from = (32.0, 160.0);
    let from_w = NODE_WIDTH;
    let to = (700.0, 160.0);
    let zoom = 1.0;
    let default_quad = edge_bezier_geometry_with_width(from, from_w, to, node_ports_y(zoom), zoom);
    let port_y = default_quad.0.1; // 160 + 40 = 200.0

    // Obstacle centered slightly below port_y -> above_y is shorter
    let obs_rect_above = (300.0, 170.0, 220.0, 120.0); // min_y=170 -> above_y=154 (dist 92), max_y=290 -> below_y=306 (dist 212)
    let res_above = edge_routed_segments(
        from,
        from_w,
        to,
        node_ports_y(zoom),
        zoom,
        &[EdgeObstacleRect {
            id: "grp-1".to_string(),
            rect: obs_rect_above,
        }],
        &[],
    );
    assert!((2..=3).contains(&res_above.len()));
    assert_eq!(res_above[0].0, default_quad.0);
    assert_eq!(res_above.last().unwrap().3, default_quad.3);
    for w in res_above.windows(2) {
        assert_eq!(w[0].3, w[1].0);
    }
    let expected_above_y = obs_rect_above.1 - EDGE_AVOID_MARGIN_PX;
    assert!((res_above[0].3.1 - expected_above_y).abs() < 1e-3);
    for &(p0, p1, p2, p3) in &res_above {
        for step in 0..=24 {
            let pt = eval_cubic_bezier(p0, p1, p2, p3, step as f32 / 24.0);
            let inside = pt.0 > obs_rect_above.0
                && pt.0 < obs_rect_above.0 + obs_rect_above.2
                && pt.1 > obs_rect_above.1
                && pt.1 < obs_rect_above.1 + obs_rect_above.3;
            assert!(
                !inside,
                "sample point {pt:?} inside obstacle {obs_rect_above:?}"
            );
        }
    }

    // Tie-break with above_y >= 4.0 -> prefers above_y
    // port_y = 160 + 30 + 12 = 202.0, obs height = 120.0, centered at 202 -> min_y = 142.0, max_y = 262.0
    // above_y = 126.0, below_y = 278.0 (both 76px from 202.0)
    let obs_tie_above = EdgeObstacleRect {
        id: "tie-above".to_string(),
        rect: (300.0, port_y - 60.0, 220.0, 120.0),
    };
    let res_tie_above = edge_routed_segments(
        from,
        from_w,
        to,
        node_ports_y(zoom),
        zoom,
        &[obs_tie_above],
        &[],
    );
    assert!((res_tie_above[0].3.1 - (port_y - 60.0 - EDGE_AVOID_MARGIN_PX)).abs() < 1e-3);

    // Tie-break with above_y < 4.0 -> prefers below_y
    let from_top = (32.0, 20.0);
    let to_top = (700.0, 20.0);
    let top_port_y = from_top.1 + NODE_HEADER_HEIGHT + 12.0; // 62.0
    // obs min_y = 18.0 -> above_y = 2.0 (< 4.0), max_y = 106.0 -> below_y = 122.0 (both 60px from 62.0)
    let obs_tie_below = EdgeObstacleRect {
        id: "tie-below".to_string(),
        rect: (300.0, top_port_y - 44.0, 220.0, 88.0),
    };
    let res_tie_below = edge_routed_segments(
        from_top,
        from_w,
        to_top,
        node_ports_y(zoom),
        zoom,
        &[obs_tie_below],
        &[],
    );
    assert!((res_tie_below[0].3.1 - (top_port_y + 44.0 + EDGE_AVOID_MARGIN_PX)).abs() < 1e-3);
}

#[test]
fn adr0127_i5_hit_test_edge_with_obstacles_matches_detour_curve() {
    let mut rects = BTreeMap::new();
    rects.insert("in-1".to_string(), (32.0, 160.0, NODE_WIDTH));
    rects.insert("out-1".to_string(), (700.0, 160.0, NODE_WIDTH));
    let obs_rect = (300.0, 170.0, 220.0, 120.0);
    let obstacles = vec![EdgeObstacleRect {
        id: "grp-1".to_string(),
        rect: obs_rect,
    }];
    let edge = test_edge("in-1", "out", "out-1", "in");
    let segments = edge_routed_segments(
        (32.0, 160.0),
        NODE_WIDTH,
        (700.0, 160.0),
        node_ports_y(1.0),
        1.0,
        &obstacles,
        &["in-1", "out-1"],
    );
    assert_eq!(segments.len(), 3);
    let detour_mid = eval_cubic_bezier(
        segments[1].0,
        segments[1].1,
        segments[1].2,
        segments[1].3,
        0.5,
    );

    let mut excluded = BTreeMap::new();
    excluded.insert(
        ("in-1".to_string(), "out-1".to_string()),
        vec!["in-1".to_string(), "out-1".to_string()],
    );
    let hit = hit_test_edge_with_obstacles(
        detour_mid,
        std::slice::from_ref(&edge),
        &rects,
        &obstacles,
        &excluded,
        1.0,
    );
    assert!(hit.is_some(), "detour midpoint should hit");
    let (_, hit_mid) = hit.unwrap();
    assert!((hit_mid.0 - detour_mid.0).abs() < 1e-3);
    assert!((hit_mid.1 - detour_mid.1).abs() < 1e-3);

    // Center of the avoided obstacle should miss
    let obs_center = (obs_rect.0 + obs_rect.2 * 0.5, obs_rect.1 + obs_rect.3 * 0.5);
    let miss = hit_test_edge_with_obstacles(
        obs_center,
        std::slice::from_ref(&edge),
        &rects,
        &obstacles,
        &excluded,
        1.0,
    );
    assert!(miss.is_none(), "obstacle center should miss");
}

#[test]
fn adr0127_i6_i7_auto_align_avoids_skip_layer_piercing_and_is_idempotent() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("steinberg", GraphNodeKind::Input, 32.0, 32.0),
            test_node_with_kind("sys-audio", GraphNodeKind::Input, 32.0, 160.0),
            test_node_with_kind("g1", GraphNodeKind::GainPan, 272.0, 32.0),
            test_node_with_kind("g2", GraphNodeKind::Equalizer, 272.0, 160.0),
            test_node_with_kind("splitter-1", GraphNodeKind::Splitter, 608.0, 32.0),
        ],
        edges: vec![
            test_edge("steinberg", "out", "grp-1", "in"),
            test_edge("grp-1", "out", "splitter-1", "in"),
            test_edge("sys-audio", "out", "splitter-1", "in"),
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["g1".to_string(), "g2".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 272.0, y: 32.0 },
        }],
    };

    assert!(apply_auto_align_layout(&mut graph));

    let sys = graph.nodes.iter().find(|n| n.id == "sys-audio").unwrap();
    let steinberg = graph.nodes.iter().find(|n| n.id == "steinberg").unwrap();
    let grp = &graph.node_groups[0];

    // Root ADR 0297 replaced the band and the order of the first column: the edge that skips a
    // column now has a lane of its own, and cards that do not cross keep their order.
    let cache = GraphRenderCache::build(&graph, GraphView::new((0.0, 0.0), 1.0, 1.0), None);
    let group_rect = cache.card("grp-1").unwrap().rect;
    for edge in &graph.edges[1..] {
        let segments = &cache.routed_edges[&(edge.from.clone(), edge.to.clone())];
        assert!(
            edge.from.node_id == "grp-1"
                || !super::edge_lane_tests::line_enters(segments, group_rect),
            "{edge:?} runs behind Group 1 {group_rect:?}"
        );
    }
    assert!(steinberg.position.y < sys.position.y);

    // ADR 0120 grid snap and non-overlap
    for node in &graph.nodes {
        if !is_node_in_any_group(&node.id, &graph.node_groups) {
            assert_eq!(node.position.x % NODE_GRID_SNAP_PX, 0.0);
            assert_eq!(node.position.y % NODE_GRID_SNAP_PX, 0.0);
        }
    }
    assert_eq!(grp.position.x % NODE_GRID_SNAP_PX, 0.0);
    assert_eq!(grp.position.y % NODE_GRID_SNAP_PX, 0.0);
    let col0_gap = sys.position.y - (steinberg.position.y + node_card_height(steinberg));
    assert!(
        col0_gap >= AUTO_ALIGN_MIN_VERTICAL_GAP_PX,
        "col0 gap {col0_gap} < {AUTO_ALIGN_MIN_VERTICAL_GAP_PX}"
    );

    // Idempotency
    let snapshot = graph.clone();
    assert!(!apply_auto_align_layout(&mut graph));
    assert_eq!(graph, snapshot);
}

#[test]
fn adr0066_i1_param_range_and_clamp_boundaries() {
    let cases = [
        (GraphNodeKind::GainPan, "gain_db", -120.0, 24.0),
        (GraphNodeKind::GainPan, "pan", -1.0, 1.0),
        (GraphNodeKind::Delay, "delay_ms", 0.0, 500.0),
        (GraphNodeKind::Compressor, "threshold_db", -60.0, 0.0),
        (GraphNodeKind::Compressor, "ratio", 1.0, 20.0),
        (GraphNodeKind::Compressor, "attack_ms", 0.1, 200.0),
        (GraphNodeKind::Compressor, "release_ms", 5.0, 1000.0),
        (GraphNodeKind::Compressor, "makeup_db", -12.0, 24.0),
        (GraphNodeKind::Limiter, "ceiling_db", -24.0, 0.0),
        (GraphNodeKind::Limiter, "release_ms", 5.0, 500.0),
        (GraphNodeKind::NoiseGate, "threshold_db", -90.0, 0.0),
        (GraphNodeKind::NoiseGate, "attack_ms", 0.1, 100.0),
        (GraphNodeKind::NoiseGate, "release_ms", 5.0, 1000.0),
        (GraphNodeKind::Equalizer, "low_gain_db", -18.0, 18.0),
        (GraphNodeKind::Equalizer, "mid_gain_db", -18.0, 18.0),
        (GraphNodeKind::Equalizer, "high_gain_db", -18.0, 18.0),
        (GraphNodeKind::NoiseSuppressor, "strength", 0.0, 1.0),
        (GraphNodeKind::NoiseSuppressor, "threshold_db", -90.0, 0.0),
        (
            GraphNodeKind::VoiceConversion,
            "pitch_semitones",
            -12.0,
            12.0,
        ),
        (
            GraphNodeKind::VoiceConversion,
            "formant_shift_st",
            -12.0,
            12.0,
        ),
        (
            GraphNodeKind::VoiceConversion,
            "stereo_width_pct",
            0.0,
            200.0,
        ),
        (GraphNodeKind::VoiceConversion, "mix_pct", 0.0, 100.0),
        (GraphNodeKind::BinauralPanner, "azimuth_deg", -180.0, 180.0),
        (GraphNodeKind::BinauralPanner, "elevation_deg", -90.0, 90.0),
        (GraphNodeKind::BinauralPanner, "distance_m", 0.2, 20.0),
        (
            GraphNodeKind::BinauralPanner,
            "reference_yaw_deg",
            -180.0,
            180.0,
        ),
    ];

    for (kind, key, exp_min, exp_max) in cases {
        let (min, max) = dsp_node_param_range(kind, key);
        assert!(
            min.is_finite() && max.is_finite() && min < max,
            "{kind:?}.{key}"
        );
        assert!((min - exp_min).abs() < 1e-9, "{kind:?}.{key} min");
        assert!((max - exp_max).abs() < 1e-9, "{kind:?}.{key} max");

        for raw in [
            min - 100.0,
            max + 100.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            let clamped = clamp_dsp_node_param(kind, key, raw);
            assert!(
                clamped.is_finite() && clamped >= min && clamped <= max,
                "{kind:?}.{key} raw={raw} -> {clamped}"
            );
        }
    }

    assert_eq!(
        dsp_node_param_range(GraphNodeKind::Compressor, "unknown"),
        (0.0, 1.0)
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::Compressor, "unknown", 42.5),
        42.5
    );
}

#[test]
fn adr0066_i2_ratio_roundtrip_and_step_snapping() {
    assert_eq!(param_value_to_ratio(f64::NAN, 0.0, 1.0), 0.0);
    assert_eq!(param_value_to_ratio(0.5, 1.0, 1.0), 0.0);
    assert_eq!(param_value_to_ratio(0.5, 2.0, 1.0), 0.0);
    assert_eq!(param_value_to_ratio(-5.0, 0.0, 10.0), 0.0);
    assert_eq!(param_value_to_ratio(15.0, 0.0, 10.0), 1.0);

    assert_eq!(ratio_to_param_value(0.5, f64::NAN, 1.0, 0.1), 0.0);
    assert_eq!(ratio_to_param_value(f64::NAN, -10.0, 10.0, 0.1), -10.0);
    assert_eq!(ratio_to_param_value(0.5, 5.0, 5.0, 0.1), 5.0);
    assert_eq!(ratio_to_param_value(-0.5, -10.0, 10.0, 0.1), -10.0);
    assert_eq!(ratio_to_param_value(1.5, -10.0, 10.0, 0.1), 10.0);

    for (min, max) in [(-60.0, 0.0), (-12.0, 12.0), (0.1, 200.0), (0.2, 20.0)] {
        for r in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let v = ratio_to_param_value(r, min, max, 0.0);
            let rt = ratio_to_param_value(param_value_to_ratio(v, min, max), min, max, 0.0);
            assert!((v - rt).abs() < 1e-9, "roundtrip {v} vs {rt}");
        }
    }

    // Step snapping
    let snapped = ratio_to_param_value(0.333, -60.0, 0.0, 1.0);
    assert!((snapped - (-40.0)).abs() < 1e-9, "got {snapped}");

    for step in [0.01, 0.1, 0.5, 1.0] {
        let v = ratio_to_param_value(0.5, -10.0, 10.0, step);
        assert!(
            v.is_finite() && !v.is_sign_negative(),
            "expected +0.0, got {v}"
        );
        assert!((v - 0.0).abs() < 1e-9);
    }
}

#[test]
fn adr0066_i3_slider_target_height_meets_wcag_minimum() {
    const {
        assert!(DSP_SLIDER_HEIGHT_PX >= WCAG_TARGET_MIN_PX);
        assert!(DSP_SLIDER_HEIGHT_PX >= 24.0);
        assert!(DSP_SLIDER_TRACK_HEIGHT_PX <= DSP_SLIDER_HEIGHT_PX);
        assert!(DSP_SLIDER_THUMB_HEIGHT_PX <= DSP_SLIDER_HEIGHT_PX);
    }
}

fn adr0093_test_app_config() -> voxid::config::VoxidConfig {
    let mut cfg = voxid::config::VoxidConfig::default();
    cfg.inputs
        .push(voxid::config::InputDevice::new("in-1", "Mic 1"));
    cfg.outputs
        .push(voxid::config::OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-in", GraphNodeKind::Input, 40.0, 40.0),
            test_node_with_kind("n-gain", GraphNodeKind::GainPan, 260.0, 40.0),
            test_node_with_kind("n-out", GraphNodeKind::Output, 480.0, 40.0),
        ],
        edges: vec![test_edge("n-in", "out", "n-gain", "in")],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn adr0093_temp_dir(label: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0093-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0093_i1_canvas_empty_click_threshold_boundaries() {
    assert!(is_canvas_empty_click((100.0, 200.0), (100.0, 200.0)));
    assert!(is_canvas_empty_click((100.0, 200.0), (104.0, 200.0)));
    assert!(!is_canvas_empty_click((100.0, 200.0), (104.1, 200.0)));
    assert!(!is_canvas_empty_click((100.0, 200.0), (103.0, 204.0)));
    assert!(!is_canvas_empty_click((f32::NAN, 200.0), (100.0, 200.0)));
    assert!(!is_canvas_empty_click((100.0, 200.0), (100.0, f32::NAN)));
}

#[gpui::test]
fn adr0093_i2_clear_graph_selection_resets_all_targets(cx: &mut gpui::TestAppContext) {
    let dir = adr0093_temp_dir("i2-clear");
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &adr0093_test_app_config()).unwrap();
    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            type Select = fn(&mut NodeEditorState);
            let selects: [Select; 2] = [|e| e.select_node("n-gain"), |e| e.select_group("grp-1")];
            for select in selects {
                select(this.node_editor_mut_for_test());
                this.node_editor_mut_for_test().start_wire(GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                });
                this.ui
                    .open_context_menu(crate::app::ContextMenuState::Edge {
                        from: GraphPortRef {
                            node_id: "n-in".to_string(),
                            port: "out".to_string(),
                        },
                        to: GraphPortRef {
                            node_id: "n-gain".to_string(),
                            port: "in".to_string(),
                        },
                        x: 30.0,
                        y: 40.0,
                    });

                this.clear_graph_selection();

                assert_eq!(*this.node_editor().selection(), GraphSelection::None);
                assert!(this.node_editor().selected_nodes().is_empty());
                assert!(this.node_editor().selected_group().is_none());
                assert!(this.node_editor().pending_wire().is_none());
                assert!(this.active_node_context_menu().is_none());
                assert!(this.active_edge_context_menu().is_none());
            }

            this.node_editor_mut_for_test().select_edge(
                GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "in".to_string(),
                },
            );
            this.open_node_context_menu("n-gain".to_string(), 10.0, 20.0);
            this.clear_graph_selection();
            assert!(!this.node_editor().is_inspecting());
            assert!(this.active_node_context_menu().is_none());
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0093_i3_empty_click_deselects_while_pan_drag_preserves_selection(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0093_temp_dir("i3-click-pan");
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &adr0093_test_app_config()).unwrap();
    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.node_editor_mut_for_test().select_node("n-gain");
            this.node_editor_mut_for_test().start_wire(GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            });
            this.node_editor_mut_for_test()
                .start_canvas_press((100.0, 100.0));
            this.node_editor_mut_for_test()
                .drag_canvas_to((120.0, 120.0));

            let drag_ev = gpui::MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(120.0), px(120.0)),
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            };
            this.handle_node_canvas_mouse_up(&drag_ev, cx);

            assert_eq!(this.node_editor().inspected_node(), Some("n-gain"));
            assert!(this.node_editor().selected_nodes().contains("n-gain"));
            assert!(this.node_editor().pending_wire().is_some());
            assert!(!this.node_editor().has_canvas_press_for_test());

            this.node_editor_mut_for_test()
                .start_canvas_press((100.0, 100.0));
            let click_ev = gpui::MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(103.0), px(102.0)),
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            };
            this.handle_node_canvas_mouse_up(&click_ev, cx);

            assert!(!this.node_editor().is_inspecting());
            assert!(this.node_editor().selected_nodes().is_empty());
            assert!(this.node_editor().pending_wire().is_none());
            assert!(!this.node_editor().has_canvas_press_for_test());
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0093_i4_marquee_empty_hit_clears_selection_without_shift(cx: &mut gpui::TestAppContext) {
    let dir = adr0093_temp_dir("i4-marquee");
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &adr0093_test_app_config()).unwrap();
    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            // Case 1: Empty marquee hit without Shift -> clears everything.
            this.node_editor_mut_for_test().select_node("n-gain");
            this.node_editor_mut_for_test().start_wire(GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            });
            this.node_editor_mut_for_test()
                .start_marquee((900.0, 900.0));
            this.node_editor_mut_for_test()
                .drag_marquee_to((950.0, 950.0));
            let ev_no_shift = gpui::MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(950.0), px(950.0)),
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            };
            this.handle_node_canvas_mouse_up(&ev_no_shift, cx);
            assert!(!this.node_editor().is_inspecting());
            assert!(this.node_editor().selected_nodes().is_empty());
            assert!(this.node_editor().pending_wire().is_none());

            // Case 2: Empty marquee hit WITH Shift -> preserves existing selection.
            this.node_editor_mut_for_test().select_node("n-gain");
            this.node_editor_mut_for_test().start_wire(GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            });
            this.node_editor_mut_for_test()
                .start_marquee((900.0, 900.0));
            this.node_editor_mut_for_test()
                .drag_marquee_to((950.0, 950.0));
            let ev_shift = gpui::MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(950.0), px(950.0)),
                modifiers: gpui::Modifiers {
                    shift: true,
                    ..Default::default()
                },
                click_count: 1,
            };
            this.handle_node_canvas_mouse_up(&ev_shift, cx);
            assert_eq!(this.node_editor().inspected_node(), Some("n-gain"));
            assert!(this.node_editor().selected_nodes().contains("n-gain"));
            assert!(this.node_editor().pending_wire().is_some());

            // Case 3: Marquee hits node "n-in" -> preserves selection.
            this.node_editor_mut_for_test().start_marquee((20.0, 20.0));
            this.node_editor_mut_for_test()
                .drag_marquee_to((220.0, 220.0));
            this.handle_node_canvas_mouse_up(&ev_no_shift, cx);
            assert!(this.node_editor().selected_nodes().contains("n-in"));
            assert!(this.node_editor().is_inspecting());
            assert!(this.node_editor().pending_wire().is_some());
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0092_i1_grouped_node_hides_ports() {
    let groups = vec![NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string(), "n-comp".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    }];
    assert!(is_node_in_any_group("n-gain", &groups));
    assert!(is_node_in_any_group("n-comp", &groups));
    assert!(!is_node_in_any_group("n-in", &groups));
    assert!(!is_node_in_any_group("n-out", &groups));
    assert!(!is_node_in_any_group("n-gain", &[]));
}

#[test]
fn adr0092_i2_ungrouped_node_restores_ports() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-gain", GraphNodeKind::GainPan, 120.0, 140.0),
            test_node_with_kind("n-comp", GraphNodeKind::Compressor, 120.0, 220.0),
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-gain".to_string(), "n-comp".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 100.0 },
        }],
    };

    assert!(is_node_in_any_group("n-gain", &graph.node_groups));
    assert!(is_node_in_any_group("n-comp", &graph.node_groups));

    // Simulate Remove from Group for n-gain
    graph.node_groups[0].node_ids.retain(|id| id != "n-gain");
    assert!(!is_node_in_any_group("n-gain", &graph.node_groups));
    assert!(is_node_in_any_group("n-comp", &graph.node_groups));

    // Simulate Ungroup
    graph.node_groups.clear();
    assert!(!is_node_in_any_group("n-comp", &graph.node_groups));
}

#[test]
fn adr0092_i4_card_height_omits_ports_when_grouped() {
    let gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 0.0, 0.0);
    let comp = test_node_with_kind("n-comp", GraphNodeKind::Compressor, 0.0, 0.0);

    assert_eq!(
        node_card_height_for_group_state(&gain, false),
        node_card_height(&gain)
    );
    assert_eq!(
        node_card_height_for_group_state(&comp, false),
        node_card_height(&comp)
    );

    let expected_ports_h = NODE_PORTS_PADDING_Y + WCAG_TARGET_MIN_PX;
    assert_eq!(
        node_card_height_for_group_state(&gain, true),
        node_card_height(&gain) - expected_ports_h
    );
    assert_eq!(
        node_card_height_for_group_state(&comp, true),
        node_card_height(&comp) - expected_ports_h
    );

    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string(), "n-comp".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let mut nodes = vec![gain.clone(), comp.clone()];
    layout_group_members(&group, &mut nodes);
    let bounds = compute_group_bounds(&group, &nodes).unwrap();
    let expected_h = GROUP_PAD_TOP
        + node_card_height_for_group_state(&gain, true)
        + GROUP_STACK_GAP_Y
        + node_card_height_for_group_state(&comp, true)
        + GROUP_PAD_BOTTOM;
    assert!((bounds.3 - expected_h).abs() < 0.01);
}

#[test]
fn adr0098_i1_group_drag_moves_group_and_all_members() {
    let dir = std::env::temp_dir().join(format!("voxid-adr0098-i1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");

    let mut cfg = voxid::config::VoxidConfig::default();
    cfg.inputs
        .push(voxid::config::InputDevice::new("in-1", "Mic 1"));
    cfg.outputs
        .push(voxid::config::OutputDevice::new("out-1", "Stream"));
    let mut gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 278.0, 186.0);
    gain.id = "n-gain".to_string();
    let mut comp = test_node_with_kind("n-comp", GraphNodeKind::Compressor, 278.0, 260.0);
    comp.id = "n-comp".to_string();
    let other = test_node_with_kind("n-other", GraphNodeKind::Delay, 400.0, 200.0);
    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string(), "n-comp".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 260.0, y: 120.0 },
    };
    let other_group = NodeGroupConfig {
        id: "grp-2".to_string(),
        name: "Group 2".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 640.0, y: 300.0 },
    };
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![gain, comp, other],
        edges: Vec::new(),
        node_groups: vec![group, other_group],
    });
    let cfg = cfg.normalized();
    voxid::fs::save_config(&cfg_path, &cfg).unwrap();

    let graph = cfg.graph.as_ref().unwrap();

    // 1. Negative coordinates clamp to >= 0.0
    let (clamped, _, _) =
        snap_endpoint_position(NodePosition { x: -50.0, y: -30.0 }, Some("grp-1"), graph);
    assert_eq!(clamped, NodePosition { x: 0.0, y: 0.0 });

    // 2. Grid snap (16px) when far from alignment guides
    let (grid_snapped, gx, gy) =
        snap_endpoint_position(NodePosition { x: 323.0, y: 181.0 }, Some("grp-1"), graph);
    assert_eq!(grid_snapped, NodePosition { x: 320.0, y: 176.0 });
    assert!(gx.is_none() && gy.is_none());

    // 3. Alignment snap to another node (within 10px) and another group
    let (aligned_node, gx_n, gy_n) =
        snap_endpoint_position(NodePosition { x: 405.0, y: 204.0 }, Some("grp-1"), graph);
    assert_eq!(aligned_node, NodePosition { x: 400.0, y: 200.0 });
    assert_eq!(gx_n, Some(400.0));
    assert_eq!(gy_n, Some(200.0));

    let (aligned_grp, gx_g, gy_g) =
        snap_endpoint_position(NodePosition { x: 635.0, y: 295.0 }, Some("grp-1"), graph);
    assert_eq!(aligned_grp, NodePosition { x: 640.0, y: 300.0 });
    assert_eq!(gx_g, Some(640.0));
    assert_eq!(gy_g, Some(300.0));

    // 4. move_node_group updates group.position and moves all member nodes without stopping audio
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, dir.clone()).unwrap();
    bridge
        .move_node_group("grp-1", NodePosition { x: 320.0, y: 176.0 })
        .unwrap();
    let updated = bridge.config().graph.as_ref().unwrap();
    let moved_grp = updated
        .node_groups
        .iter()
        .find(|g| g.id == "grp-1")
        .unwrap();
    assert_eq!(moved_grp.position, NodePosition { x: 320.0, y: 176.0 });

    let n_gain = updated.nodes.iter().find(|n| n.id == "n-gain").unwrap();
    let n_comp = updated.nodes.iter().find(|n| n.id == "n-comp").unwrap();
    assert!((n_gain.position.x - (320.0 + GROUP_PAD_X)).abs() < 0.01);
    assert!((n_gain.position.y - (176.0 + GROUP_PAD_TOP)).abs() < 0.01);
    assert!((n_comp.position.x - (320.0 + GROUP_PAD_X)).abs() < 0.01);
    assert!(n_comp.position.y > n_gain.position.y);

    let _ = std::fs::remove_dir_all(&dir);
}

fn adr0105_temp_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("voxid-adr0105-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn adr0105_base_config(
    nodes: Vec<GraphNodeConfig>,
    edges: Vec<GraphEdgeConfig>,
    node_groups: Vec<NodeGroupConfig>,
) -> voxid::config::VoxidConfig {
    let mut cfg = voxid::config::VoxidConfig::default();
    cfg.inputs
        .push(voxid::config::InputDevice::new("in-1", "Mic 1"));
    cfg.outputs
        .push(voxid::config::OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes,
        edges,
        node_groups,
    });
    cfg.normalized()
}

fn adr0105_mouse_up() -> gpui::MouseUpEvent {
    gpui::MouseUpEvent {
        button: MouseButton::Left,
        position: point(px(0.0), px(0.0)),
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    }
}

#[gpui::test]
fn adr0105_i1_a1_drag_grouped_node_outside_detaches_and_keeps_empty_group(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0105_temp_dir("i1");
    let cfg_path = dir.join("config.toml");
    let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_gain], Vec::new(), vec![group]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain".to_string()),
                (118.0, 166.0),
                None,
            );
            let target_pos = NodePosition { x: 800.0, y: 400.0 };
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node("n-gain", target_pos)
                .unwrap();

            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);

            let graph = this.current_graph_snapshot().unwrap();
            let grp = graph
                .node_groups
                .iter()
                .find(|g| g.id == "grp-1")
                .expect("empty group must be retained");
            assert!(grp.node_ids.is_empty());
            let gain = graph.nodes.iter().find(|n| n.id == "n-gain").unwrap();
            assert_eq!(gain.position, target_pos);
            assert!(this.last_error.is_none());
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0105_i2_a1_drag_grouped_node_inside_reorders_by_y(cx: &mut gpui::TestAppContext) {
    let dir = adr0105_temp_dir("i2");
    let cfg_path = dir.join("config.toml");
    let mut n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let mut n_comp = test_node_with_kind("n-comp", GraphNodeKind::Compressor, 118.0, 260.0);
    let mut group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string(), "n-comp".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let mut nodes = vec![n_gain.clone(), n_comp.clone()];
    layout_group_members(&group, &mut nodes);
    n_gain = nodes[0].clone();
    n_comp = nodes[1].clone();
    group.node_ids = vec![n_gain.id.clone(), n_comp.id.clone()];

    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(
            vec![n_gain.clone(), n_comp.clone()],
            Vec::new(),
            vec![group],
        ),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain".to_string()),
                (n_gain.position.x, n_gain.position.y),
                None,
            );
            // Move n-gain below n-comp while still intersecting original group bounds
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node(
                    "n-gain",
                    NodePosition {
                        x: n_gain.position.x,
                        y: n_comp.position.y + 40.0,
                    },
                )
                .unwrap();

            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);

            let graph = this.current_graph_snapshot().unwrap();
            let grp = graph.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(
                grp.node_ids,
                vec!["n-comp".to_string(), "n-gain".to_string()]
            );
            let updated_comp = graph.nodes.iter().find(|n| n.id == "n-comp").unwrap();
            let updated_gain = graph.nodes.iter().find(|n| n.id == "n-gain").unwrap();
            assert!(updated_comp.position.y < updated_gain.position.y);
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0105_i3_a1_drag_grouped_node_into_other_group_moves_membership(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0105_temp_dir("i3");
    let cfg_path = dir.join("config.toml");
    let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let n_eq = test_node_with_kind("n-eq", GraphNodeKind::Equalizer, 618.0, 166.0);
    let grp_a = NodeGroupConfig {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let grp_b = NodeGroupConfig {
        id: "grp-b".to_string(),
        name: "Group B".to_string(),
        node_ids: vec!["n-eq".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 600.0, y: 100.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_gain, n_eq], Vec::new(), vec![grp_a, grp_b]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain".to_string()),
                (118.0, 166.0),
                None,
            );
            // Move n-gain outside grp-a and intersecting grp-b above n-eq
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node("n-gain", NodePosition { x: 610.0, y: 120.0 })
                .unwrap();

            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);

            let graph = this.current_graph_snapshot().unwrap();
            let a = graph.node_groups.iter().find(|g| g.id == "grp-a").unwrap();
            let b = graph.node_groups.iter().find(|g| g.id == "grp-b").unwrap();
            assert!(a.node_ids.is_empty());
            assert_eq!(b.node_ids, vec!["n-gain".to_string(), "n-eq".to_string()]);
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0105_i4_a1_drop_ungrouped_node_intersects_empty_and_nonempty_groups(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0105_temp_dir("i4");
    let cfg_path = dir.join("config.toml");
    let n_gain_empty = test_node_with_kind("n-gain-empty", GraphNodeKind::GainPan, 20.0, 20.0);
    let n_gain_nonempty =
        test_node_with_kind("n-gain-nonempty", GraphNodeKind::GainPan, 20.0, 200.0);
    let n_eq = test_node_with_kind("n-eq", GraphNodeKind::Equalizer, 618.0, 466.0);
    let n_split = test_node_with_kind("n-split", GraphNodeKind::Splitter, 20.0, 400.0);
    let n_in = test_node_with_kind("n-in", GraphNodeKind::Input, 20.0, 520.0);

    let grp_empty = NodeGroupConfig {
        id: "grp-empty".to_string(),
        name: "Empty".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 400.0, y: 100.0 },
    };
    let grp_nonempty = NodeGroupConfig {
        id: "grp-nonempty".to_string(),
        name: "NonEmpty".to_string(),
        node_ids: vec!["n-eq".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 600.0, y: 400.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(
            vec![n_gain_empty, n_gain_nonempty, n_eq, n_split, n_in],
            Vec::new(),
            vec![grp_empty, grp_nonempty],
        ),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            // 1. Edge-intersect empty group (node center is outside grp-empty x=400, but rect right edge x=410 >= 400)
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain-empty".to_string()),
                (20.0, 20.0),
                None,
            );
            let edge_x = 400.0 - NODE_WIDTH + 10.0;
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node(
                    "n-gain-empty",
                    NodePosition {
                        x: edge_x,
                        y: 110.0,
                    },
                )
                .unwrap();
            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);

            // 2. Intersect nonempty group above n-eq
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain-nonempty".to_string()),
                (20.0, 200.0),
                None,
            );
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node("n-gain-nonempty", NodePosition { x: 610.0, y: 410.0 })
                .unwrap();
            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);

            // 3. Incompatible nodes (Splitter, Input) must not be inserted
            for (nid, target_pos) in [
                ("n-split", NodePosition { x: 410.0, y: 110.0 }),
                ("n-in", NodePosition { x: 610.0, y: 420.0 }),
            ] {
                this.drag_start_config_snapshot = Some(this.desired_config.clone());
                this.node_editor_mut_for_test().start_endpoint_drag(
                    EndpointDragTarget::Node(nid.to_string()),
                    (20.0, 400.0),
                    None,
                );
                this.bridge
                    .as_mut()
                    .unwrap()
                    .move_graph_node(nid, target_pos)
                    .unwrap();
                this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
            }

            let graph = this.current_graph_snapshot().unwrap();
            let ge = graph
                .node_groups
                .iter()
                .find(|g| g.id == "grp-empty")
                .unwrap();
            let gn = graph
                .node_groups
                .iter()
                .find(|g| g.id == "grp-nonempty")
                .unwrap();
            assert_eq!(ge.node_ids, vec!["n-gain-empty".to_string()]);
            assert_eq!(
                gn.node_ids,
                vec!["n-gain-nonempty".to_string(), "n-eq".to_string()]
            );
            assert!(!is_node_in_any_group("n-split", &graph.node_groups));
            assert!(!is_node_in_any_group("n-in", &graph.node_groups));
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0105_i5_a1_undo_restores_group_membership_in_one_step(cx: &mut gpui::TestAppContext) {
    let dir = adr0105_temp_dir("i5");
    let cfg_path = dir.join("config.toml");
    let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let grp_a = NodeGroupConfig {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let grp_b = NodeGroupConfig {
        id: "grp-b".to_string(),
        name: "Group B".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 600.0, y: 100.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_gain], Vec::new(), vec![grp_a, grp_b]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            // 1. Detach from grp-a, then Undo in 1 step
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain".to_string()),
                (118.0, 166.0),
                None,
            );
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node("n-gain", NodePosition { x: 900.0, y: 500.0 })
                .unwrap();
            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
            assert!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-a")
                    .unwrap()
                    .node_ids
                    .is_empty()
            );

            assert!(this.undo_config());
            let restored_detach = this.current_graph_snapshot().unwrap();
            assert_eq!(
                restored_detach
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-a")
                    .unwrap()
                    .node_ids,
                vec!["n-gain".to_string()]
            );
            assert_eq!(
                restored_detach
                    .nodes
                    .iter()
                    .find(|n| n.id == "n-gain")
                    .unwrap()
                    .position,
                NodePosition { x: 118.0, y: 166.0 }
            );

            // 2. Move from grp-a to grp-b, then Undo in 1 step
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain".to_string()),
                (118.0, 166.0),
                None,
            );
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node("n-gain", NodePosition { x: 610.0, y: 120.0 })
                .unwrap();
            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
            assert_eq!(
                this.current_graph_snapshot()
                    .unwrap()
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-b")
                    .unwrap()
                    .node_ids,
                vec!["n-gain".to_string()]
            );

            assert!(this.undo_config());
            let restored_move = this.current_graph_snapshot().unwrap();
            assert_eq!(
                restored_move
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-a")
                    .unwrap()
                    .node_ids,
                vec!["n-gain".to_string()]
            );
            assert!(
                restored_move
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-b")
                    .unwrap()
                    .node_ids
                    .is_empty()
            );
            assert_eq!(
                restored_move
                    .nodes
                    .iter()
                    .find(|n| n.id == "n-gain")
                    .unwrap()
                    .position,
                NodePosition { x: 118.0, y: 166.0 }
            );
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0105_i6_a1_find_drop_target_group_id_highlights_compatible_target() {
    let grp_a = NodeGroupConfig {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        node_ids: vec!["n-grouped".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let grp_b = NodeGroupConfig {
        id: "grp-b".to_string(),
        name: "Group B".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 600.0, y: 100.0 },
    };
    let prev = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-grouped", GraphNodeKind::GainPan, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::Compressor, 20.0, 20.0),
            test_node_with_kind("n-split", GraphNodeKind::Splitter, 610.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![grp_a.clone(), grp_b.clone()],
    };

    // 1. Grouped node still inside prev bounds -> None
    assert_eq!(
        find_drop_target_group_id(&prev, Some(&prev), "n-grouped"),
        None
    );

    // 2. Grouped node dragged outside grp-a and intersecting grp-b -> Some("grp-b")
    let mut curr_moved = prev.clone();
    curr_moved.nodes[0].position = NodePosition { x: 610.0, y: 120.0 };
    assert_eq!(
        find_drop_target_group_id(&curr_moved, Some(&prev), "n-grouped"),
        Some("grp-b".to_string())
    );
    assert_eq!(
        endpoint_frame_border(
            group_frame_drop_state(
                Some(&DropTargetEvaluation::Compatible(grp_b.id.clone())),
                &grp_b.id,
            ),
            false,
            grp_b.enabled,
        )
        .color,
        ACCENT_GREEN
    );

    // 3. Ungrouped compatible node intersecting grp-b -> Some("grp-b")
    curr_moved.nodes[1].position = NodePosition { x: 610.0, y: 120.0 };
    assert_eq!(
        find_drop_target_group_id(&curr_moved, Some(&prev), "n-free"),
        Some("grp-b".to_string())
    );

    // 4. Incompatible node (Splitter) intersecting grp-b -> None
    assert_eq!(
        find_drop_target_group_id(&curr_moved, Some(&prev), "n-split"),
        None
    );

    // 5. Multiple intersecting groups: picks closest center, tie-breaks by array order
    let grp_1 = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let grp_2 = NodeGroupConfig {
        id: "grp-2".to_string(),
        name: "Group 2".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 200.0, y: 100.0 },
    };
    let mut multi = AudioGraphConfig {
        nodes: vec![test_node_with_kind(
            "n-free",
            GraphNodeKind::GainPan,
            330.0 - NODE_WIDTH * 0.5,
            110.0,
        )],
        edges: Vec::new(),
        node_groups: vec![grp_1, grp_2],
    };
    assert_eq!(
        find_drop_target_group_id(&multi, None, "n-free"),
        Some("grp-2".to_string())
    );
    // Equal distance to grp-1 (center x=230) and grp-2 (center x=330) when node center x=280
    multi.nodes[0].position.x = 280.0 - NODE_WIDTH * 0.5;
    assert_eq!(
        find_drop_target_group_id(&multi, None, "n-free"),
        Some("grp-1".to_string())
    );
}

#[gpui::test]
fn adr0114_i1_a1_node_click_clears_selected_group(cx: &mut gpui::TestAppContext) {
    let dir = adr0105_temp_dir("adr0114-i1");
    let cfg_path = dir.join("config.toml");
    let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_gain], Vec::new(), vec![group]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            this.node_editor_mut_for_test().select_group("grp-1");
            this.select_graph_node_on_left_click("n-gain", false);
            assert!(this.node_editor().selected_group().is_none());
            assert!(this.node_editor().selected_nodes().contains("n-gain"));
            assert_eq!(this.node_editor().inspected_node(), Some("n-gain"));

            // Shift+left click adds node and clears group selection
            this.node_editor_mut_for_test().select_group("grp-1");
            this.select_graph_node_on_left_click("n-gain", true);
            assert!(this.node_editor().selected_group().is_none());
            assert!(this.node_editor().selected_nodes().contains("n-gain"));
            assert_eq!(this.node_editor().inspected_node(), Some("n-gain"));

            // Shift+left click removing the sole selected node clears the selection
            this.select_graph_node_on_left_click("n-gain", true);
            assert!(this.node_editor().selected_nodes().is_empty());
            assert!(!this.node_editor().is_inspecting());

            // Right click clears group selection
            this.node_editor_mut_for_test().select_group("grp-1");
            this.select_graph_node_on_right_click("n-gain");
            assert!(this.node_editor().selected_group().is_none());
            assert_eq!(this.node_editor().inspected_node(), Some("n-gain"));
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0114_i2_a1_marquee_select_node_inside_group_does_not_select_group(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0105_temp_dir("adr0114-i2");
    let cfg_path = dir.join("config.toml");
    let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_gain], Vec::new(), vec![group]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| c.graph_zoom = 1.0);
            this.layout_mut_for_test()
                .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = (0.0, 0.0));
            // Marquee covering the node inside the single-member group
            this.node_editor_mut_for_test()
                .start_marquee((110.0, 160.0));
            this.node_editor_mut_for_test()
                .drag_marquee_to((350.0, 260.0));
            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
            assert!(this.node_editor().selected_nodes().contains("n-gain"));
            assert!(this.node_editor().selected_group().is_none());
            assert_eq!(this.node_editor().inspected_node(), Some("n-gain"));

            // Marquee covering only the group header/padding without touching the node
            this.node_editor_mut_for_test()
                .start_marquee((105.0, 105.0));
            this.node_editor_mut_for_test()
                .drag_marquee_to((200.0, 120.0));
            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
            assert!(this.node_editor().selected_nodes().is_empty());
            assert_eq!(this.node_editor().selected_group(), Some("grp-1"));
            assert!(!this.node_editor().is_inspecting());
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0114_i3_a1_group_click_clears_selected_nodes(cx: &mut gpui::TestAppContext) {
    let dir = adr0105_temp_dir("adr0114-i3");
    let cfg_path = dir.join("config.toml");
    let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_gain], Vec::new(), vec![group]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            this.node_editor_mut_for_test().select_node("n-gain");

            this.select_graph_group_on_left_click("grp-1");

            assert_eq!(this.node_editor().selected_group(), Some("grp-1"));
            assert!(this.node_editor().selected_nodes().is_empty());
            assert!(!this.node_editor().is_inspecting());
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0114_i4_a1_drag_single_member_node_to_adjacent_group_moves_it(cx: &mut gpui::TestAppContext) {
    let dir = adr0105_temp_dir("adr0114-i4");
    let cfg_path = dir.join("config.toml");
    let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
    let grp1 = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    // Adjacent group slightly overlapping grp-1's right edge (grp-1 spans x=100..360)
    let grp2 = NodeGroupConfig {
        id: "grp-2".to_string(),
        name: "Group 2".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 340.0, y: 100.0 },
    };
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_gain], Vec::new(), vec![grp1, grp2]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            let prev = this.current_graph_snapshot().unwrap();
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-gain".to_string()),
                (118.0, 166.0),
                None,
            );
            // Node left=355 still overlaps grp-1 (right=360), while center=355+112=467 is inside grp-2 (340..600)
            let target_pos = NodePosition { x: 355.0, y: 166.0 };
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node("n-gain", target_pos)
                .unwrap();
            let curr = this.current_graph_snapshot().unwrap();
            assert_eq!(
                find_drop_target_group_id(&curr, Some(&prev), "n-gain"),
                Some("grp-2".to_string())
            );

            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);

            let graph = this.current_graph_snapshot().unwrap();
            let g1 = graph.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            let g2 = graph.node_groups.iter().find(|g| g.id == "grp-2").unwrap();
            assert!(g1.node_ids.is_empty());
            assert_eq!(g2.node_ids, vec!["n-gain".to_string()]);
            assert!(this.last_error.is_none());
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0114_i5_a1_drop_connected_node_into_single_member_group_avoids_self_loop(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0105_temp_dir("adr0114-i5");
    let cfg_path = dir.join("config.toml");

    // Case 1: n-free -> grp-1:in, plus external n-in -> n-free:in
    let n_in = test_node_with_kind("n-in", GraphNodeKind::Input, 20.0, 20.0);
    let n_free = test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0);
    let n_member = test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0);
    let grp1 = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-member".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let edges = vec![
        GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-free".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        },
        GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-free".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "grp-1".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        },
    ];
    voxid::fs::save_config(
        &cfg_path,
        &adr0105_base_config(vec![n_in, n_free, n_member], edges, vec![grp1]),
    )
    .unwrap();

    let window = cx.add_window(|_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.drag_start_config_snapshot = Some(this.desired_config.clone());
            this.node_editor_mut_for_test().start_endpoint_drag(
                EndpointDragTarget::Node("n-free".to_string()),
                (118.0, 250.0),
                None,
            );
            this.bridge
                .as_mut()
                .unwrap()
                .move_graph_node("n-free", NodePosition { x: 118.0, y: 180.0 })
                .unwrap();

            this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);

            assert!(
                this.last_error.is_none(),
                "unexpected error: {:?}",
                this.last_error
            );
            let graph = this.current_graph_snapshot().unwrap();
            let g1 = graph.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert!(g1.node_ids.contains(&"n-free".to_string()));
            assert!(
                !graph
                    .edges
                    .iter()
                    .any(|e| e.from.node_id == "grp-1" && e.to.node_id == "grp-1"),
                "self-loop edge must not exist"
            );
            assert!(
                !graph
                    .edges
                    .iter()
                    .any(|e| e.from.node_id == "n-free" && e.to.node_id == "grp-1"),
                "absorbed edge n-free -> grp-1 must be removed"
            );
            assert!(
                graph
                    .edges
                    .iter()
                    .any(|e| e.from.node_id == "n-in" && e.to.node_id == "grp-1"),
                "external input must rewire to grp-1:in"
            );
        })
        .unwrap();

    // Case 2: conflicting external inputs (a -> grp-1:in and b -> n-free:in) roll back with reason
    let mut conflict_graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("a", GraphNodeKind::Input, 10.0, 10.0),
            test_node_with_kind("b", GraphNodeKind::Input, 10.0, 90.0),
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 180.0),
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "a".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "grp-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "b".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-free".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-member".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 100.0 },
        }],
    };
    let err = insert_node_into_group(&mut conflict_graph, "grp-1", "n-free").unwrap_err();
    assert!(
        err.contains("external input"),
        "unexpected conflict error: {err}"
    );

    // Case 3: grp-1:out -> n-free:in avoids self-loop and absorbs edge
    let mut out_connected_graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0),
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
            test_node_with_kind("n-out", GraphNodeKind::Output, 450.0, 166.0),
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "grp-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-free".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-free".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-member".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 100.0 },
        }],
    };
    insert_node_into_group(&mut out_connected_graph, "grp-1", "n-free").unwrap();
    assert!(
        !out_connected_graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "grp-1" && e.to.node_id == "grp-1"),
        "self-loop edge must not exist"
    );
    assert!(
        out_connected_graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "grp-1" && e.to.node_id == "n-out")
    );

    // Case 4: shared external input source (a -> grp-1:in and a -> n-free:in) deduplicates to 1 edge
    let mut dedup_graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("a", GraphNodeKind::Input, 10.0, 10.0),
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0),
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "a".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "grp-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "a".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-free".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-member".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 100.0 },
        }],
    };
    insert_node_into_group(&mut dedup_graph, "grp-1", "n-free").unwrap();
    assert_eq!(dedup_graph.edges.len(), 1);
    assert_eq!(dedup_graph.edges[0].from.node_id, "a");
    assert_eq!(dedup_graph.edges[0].to.node_id, "grp-1");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0114_i6_a1_drag_single_member_group_keeps_prev_frame_bounds() {
    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: vec!["n-gain".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let prev = AudioGraphConfig {
        nodes: vec![test_node_with_kind(
            "n-gain",
            GraphNodeKind::GainPan,
            118.0,
            166.0,
        )],
        edges: Vec::new(),
        node_groups: vec![group.clone()],
    };
    let mut editor = NodeEditorState::new();
    let view = GraphView::new((0.0, 0.0), 0.5, 1.0);
    let expected = editor
        .render_cache(&prev, view)
        .card(&group.id)
        .unwrap()
        .rect;
    editor.start_endpoint_drag(
        EndpointDragTarget::Node("n-gain".into()),
        (0.0, 0.0),
        Some(&prev),
    );
    assert!(editor.drag_endpoint_to((190.0, 67.0), view, Some(&prev)));
    let curr = editor.preview_graph().unwrap();
    assert_ne!(curr.nodes[0].position, prev.nodes[0].position);
    assert_eq!(
        editor
            .render_cache(curr, view)
            .card(&group.id)
            .unwrap()
            .rect,
        expected
    );
    let (_, curr) = editor.finish_endpoint_drag();
    assert_ne!(
        editor
            .render_cache(&curr.unwrap(), view)
            .card(&group.id)
            .unwrap()
            .rect,
        expected
    );
}

#[test]
fn adr0239_i2_a1_window_to_world_inverts_canvas_transform() {
    let view = GraphView::new((20.0, 10.0), 0.5, 1.0);
    let (wx, wy) = view.window_to_world((300.0, 200.0), (100.0, 50.0));
    assert!((wx - 380.0).abs() < 1e-4, "wx={wx}");
    assert!((wy - 290.0).abs() < 1e-4, "wy={wy}");

    for zoom in [0.5_f32, 1.0, 1.5] {
        for text_scale in [1.0_f32, 2.0] {
            let origin = (140.0, 44.0);
            let pan = (-35.0, 18.0);
            let world = (420.0, 310.0);
            let window = (
                (world.0 + pan.0) * zoom * text_scale + origin.0,
                (world.1 + pan.1) * zoom * text_scale + origin.1,
            );
            let recovered = GraphView::new(pan, zoom, text_scale).window_to_world(window, origin);
            assert!(
                (recovered.0 - world.0).abs() < 1e-4 && (recovered.1 - world.1).abs() < 1e-4,
                "zoom={zoom} text={text_scale} recovered={recovered:?} expected={world:?}"
            );
        }
    }
}

#[test]
fn adr0239_i9_a1_pointer_edge_contact_selects_drop_target_group() {
    let grp_a = NodeGroupConfig {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        node_ids: vec!["n-grouped".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let grp_b = NodeGroupConfig {
        id: "grp-b".to_string(),
        name: "Group B".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 600.0, y: 100.0 },
    };
    let graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-grouped", GraphNodeKind::GainPan, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::Compressor, 20.0, 500.0),
            test_node_with_kind("n-split", GraphNodeKind::Splitter, 20.0, 620.0),
        ],
        edges: Vec::new(),
        node_groups: vec![grp_a.clone(), grp_b.clone()],
    };
    let (gx, gy, gw, gh) = compute_group_bounds(&grp_b, &graph.nodes).unwrap();
    for (zoom, text_scale) in [(0.5_f32, 1.0_f32), (0.5, 2.0), (0.93, 2.0), (2.0, 2.0)] {
        let scale = GraphView::new((0.0, 0.0), zoom, text_scale).scale();
        let target = |prev: Option<&AudioGraphConfig>, node_id: &str, pointer: (f32, f32)| {
            find_drop_target_group_id_at(&graph, prev, node_id, Some(pointer), scale)
        };
        let at = format!("zoom={zoom} text={text_scale}");
        let mid_y = gy + gh * 0.5;

        // The node rect is far away at (20, 500), but the pointer is 3 px right of grp-b.
        assert_eq!(
            target(None, "n-free", (gx + gw + 3.0 / scale, mid_y)),
            Some("grp-b".to_string()),
            "{at}"
        );
        // 5 px is outside the 4 px tolerance.
        assert_eq!(
            target(None, "n-free", (gx + gw + 5.0 / scale, mid_y)),
            None,
            "{at}"
        );
        // Grouped node whose center stays in grp-a, while pointer contacts grp-b -> Some("grp-b")
        assert_eq!(
            target(Some(&graph), "n-grouped", (gx - 3.0 / scale, gy + 20.0)),
            Some("grp-b".to_string()),
            "{at}"
        );
        // Incompatible node -> None even when pointer is inside grp-b
        assert_eq!(
            target(None, "n-split", (gx + gw * 0.5, mid_y)),
            None,
            "{at}"
        );
    }
}

#[gpui::test]
fn adr0239_i9_a1_mouse_up_drops_into_pointer_contacted_group(cx: &mut gpui::TestAppContext) {
    for text_scale in [1.0_f32, 2.0] {
        let dir = adr0105_temp_dir("adr0239-i9-drop");
        let cfg_path = dir.join("config.toml");
        let n_gain = test_node_with_kind("n-gain", GraphNodeKind::GainPan, 118.0, 166.0);
        let n_free = test_node_with_kind("n-free", GraphNodeKind::Compressor, 20.0, 20.0);
        let grp_1 = NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-gain".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 100.0 },
        };
        let grp_2 = NodeGroupConfig {
            id: "grp-2".to_string(),
            name: "Group 2".to_string(),
            node_ids: Vec::new(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 600.0, y: 100.0 },
        };
        voxid::fs::save_config(
            &cfg_path,
            &adr0105_base_config(vec![n_gain, n_free], Vec::new(), vec![grp_1, grp_2]),
        )
        .unwrap();

        let window = cx.add_window(|_, cx| {
            crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
                cx,
                cfg_path.clone(),
                dir.clone(),
            )
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.node_editor().canvas_origin().set((200.0, 40.0));
                this.node_editor()
                    .canvas_size()
                    .set((1200.0 * text_scale, 800.0 * text_scale));
                this.layout_mut_for_test()
                    .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = (0.0, 0.0));
                this.layout_mut_for_test()
                    .edit_for_test(|c| c.graph_zoom = 1.0);
                this.layout_mut_for_test()
                    .edit_for_test(|c| c.ui_text_scale = text_scale);

                // 1. Ungrouped node rect stays outside grp-2, pointer touches grp-2 left edge (-2px)
                this.drag_start_config_snapshot = Some(this.desired_config.clone());
                this.node_editor_mut_for_test().start_endpoint_drag(
                    EndpointDragTarget::Node("n-free".to_string()),
                    (220.0, 60.0),
                    None,
                );
                let ev_insert = gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(
                        px(200.0 + 600.0 * text_scale - 2.0),
                        px(40.0 + 120.0 * text_scale),
                    ),
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                };
                this.handle_node_canvas_mouse_up(&ev_insert, cx);

                let g_after_insert = this.current_graph_snapshot().unwrap();
                let g2 = g_after_insert
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-2")
                    .unwrap();
                assert!(g2.node_ids.contains(&"n-free".to_string()));

                // 2. Grouped node n-gain stays in grp-1 rect, pointer touches inside grp-2
                this.drag_start_config_snapshot = Some(this.desired_config.clone());
                this.node_editor_mut_for_test().start_endpoint_drag(
                    EndpointDragTarget::Node("n-gain".to_string()),
                    (318.0, 206.0),
                    None,
                );
                let ev_move = gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(
                        px(200.0 + 640.0 * text_scale),
                        px(40.0 + 140.0 * text_scale),
                    ),
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                };
                this.handle_node_canvas_mouse_up(&ev_move, cx);

                let g_after_move = this.current_graph_snapshot().unwrap();
                let g1 = g_after_move
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-1")
                    .unwrap();
                let g2 = g_after_move
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-2")
                    .unwrap();
                assert!(g1.node_ids.is_empty());
                assert!(g2.node_ids.contains(&"n-gain".to_string()));
                assert!(this.last_error.is_none());
            })
            .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn adr0116_i3_a1_pointer_overlapping_groups_prefers_nearest_center() {
    let grp_1 = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let grp_2 = NodeGroupConfig {
        id: "grp-2".to_string(),
        name: "Group 2".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 200.0, y: 100.0 },
    };
    let graph = AudioGraphConfig {
        nodes: vec![test_node_with_kind(
            "n-free",
            GraphNodeKind::GainPan,
            20.0,
            20.0,
        )],
        edges: Vec::new(),
        node_groups: vec![grp_1, grp_2],
    };
    // grp-1 center x=230, grp-2 center x=330; pointer at x=300 is closer to grp-2
    assert_eq!(
        find_drop_target_group_id_at(&graph, None, "n-free", Some((300.0, 150.0)), 1.0),
        Some("grp-2".to_string())
    );
    // Equidistant pointer at x=280 tie-breaks to array order (grp-1)
    assert_eq!(
        find_drop_target_group_id_at(&graph, None, "n-free", Some((280.0, 150.0)), 1.0),
        Some("grp-1".to_string())
    );
}

#[test]
fn adr0116_i4_a1_none_pointer_falls_back_to_rect_intersection() {
    let grp_a = NodeGroupConfig {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        node_ids: vec!["n-grouped".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let grp_b = NodeGroupConfig {
        id: "grp-b".to_string(),
        name: "Group B".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 600.0, y: 100.0 },
    };
    let prev = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-grouped", GraphNodeKind::GainPan, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::Compressor, 610.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![grp_a, grp_b],
    };
    assert_eq!(
        find_drop_target_group_id_at(&prev, Some(&prev), "n-free", None, 0.5),
        find_drop_target_group_id(&prev, Some(&prev), "n-free")
    );
    assert_eq!(
        find_drop_target_group_id_at(&prev, Some(&prev), "n-grouped", None, 0.5),
        find_drop_target_group_id(&prev, Some(&prev), "n-grouped")
    );
}

#[test]
fn adr0116_i5_i6_a1_zoom_out_scales_interior_layout_and_preserves_wcag_at_1x() {
    let layout_half = EndpointZoomLayout::from_zoom(0.5);
    assert!((layout_half.scale - 0.5).abs() < 1e-6);
    assert!((layout_half.header_pad_x - 4.0).abs() < 1e-6);
    assert!((layout_half.header_pad_y - 2.0).abs() < 1e-6);
    assert!((layout_half.title_font_size - 7.0).abs() < 1e-6);
    assert!((layout_half.badge_font_size - 6.0).abs() < 1e-6);
    // Root ADR 0199 supersedes the <24 px shrink rule: port chips and buttons retain >= 24.0 px hit targets.
    assert!(layout_half.port_chip_min_w >= WCAG_TARGET_MIN_PX);
    assert!(layout_half.port_chip_min_h >= WCAG_TARGET_MIN_PX);
    assert!((layout_half.port_chip_icon_size - ICON_SIZE_XS_PX * 0.5).abs() < 1e-6);

    let toggle_half = crate::ui::accessibility::scaled_button_metrics(
        crate::ui::accessibility::InteractiveButtonKind::SmallToggle,
        0.5,
    );
    assert!(toggle_half.min_width_px >= WCAG_TARGET_MIN_PX);
    assert!(toggle_half.min_height_px >= WCAG_TARGET_MIN_PX);
    assert!((toggle_half.font_size_px - 7.0).abs() < 1e-6);

    let pill_half = crate::ui::accessibility::scaled_button_metrics(
        crate::ui::accessibility::InteractiveButtonKind::PillButton,
        0.5,
    );
    assert!(pill_half.min_width_px >= WCAG_TARGET_MIN_PX);
    assert!(pill_half.min_height_px >= WCAG_TARGET_MIN_PX);

    for zoom in [1.0_f32, 1.5] {
        let layout = EndpointZoomLayout::from_zoom(zoom);
        assert!((layout.scale - 1.0).abs() < 1e-6);
        assert!(layout.port_chip_min_w >= WCAG_TARGET_MIN_PX);
        assert!(layout.port_chip_min_h >= WCAG_TARGET_MIN_PX);
        let toggle = crate::ui::accessibility::scaled_button_metrics(
            crate::ui::accessibility::InteractiveButtonKind::SmallToggle,
            layout.scale,
        );
        let pill = crate::ui::accessibility::scaled_button_metrics(
            crate::ui::accessibility::InteractiveButtonKind::PillButton,
            layout.scale,
        );
        assert!(toggle.min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(toggle.min_height_px >= WCAG_TARGET_MIN_PX);
        assert!(pill.min_width_px >= WCAG_TARGET_MIN_PX);
        assert!(pill.min_height_px >= WCAG_TARGET_MIN_PX);
    }
}

fn adr0119_test_app_config() -> voxid::config::VoxidConfig {
    let mut cfg = voxid::config::VoxidConfig::default();
    cfg.inputs
        .push(voxid::config::InputDevice::new("in-1", "Mic 1"));
    cfg.outputs
        .push(voxid::config::OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-in", GraphNodeKind::Input, 40.0, 40.0),
            test_node_with_kind("n-gain", GraphNodeKind::GainPan, 260.0, 40.0),
            test_node_with_kind("n-out", GraphNodeKind::Output, 520.0, 40.0),
        ],
        edges: vec![test_edge("n-in", "out", "grp-1", "in")],
        node_groups: vec![voxid::graph::NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-gain".to_string()],
            enabled: true,
            bypass: false,
            position: voxid::config::NodePosition { x: 240.0, y: 20.0 },
        }],
    });
    cfg.normalized()
}

fn adr0119_temp_dir(label: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0119-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn adr0119_group_frame_safe_pos(vcx: &mut gpui::VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let bounds = vcx
        .debug_bounds("node-group-frame-grp-1")
        .expect("missing debug_bounds for `node-group-frame-grp-1`");
    point(bounds.origin.x + px(8.0), bounds.origin.y + px(32.0))
}

fn adr0119_right_click_group(vcx: &mut gpui::VisualTestContext) {
    let pos = adr0119_group_frame_safe_pos(vcx);
    vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
    vcx.simulate_mouse_down(pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.simulate_mouse_up(pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.run_until_parked();
}

fn adr0119_left_click_selector(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let pos = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"))
        .center();
    vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
    vcx.simulate_click(pos, gpui::Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0119_i1_group_right_click_opens_clamped_menu_and_clears_others(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0119_temp_dir("i1-right-click");
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &adr0119_test_app_config()).unwrap();
    let window = cx.open_window(gpui::size(px(1280.0), px(1000.0)), |_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            this.open_node_context_menu("n-in".to_string(), 10.0, 20.0);
            this.ui
                .open_context_menu(crate::app::ContextMenuState::Edge {
                    from: GraphPortRef {
                        node_id: "n-in".to_string(),
                        port: "out".to_string(),
                    },
                    to: GraphPortRef {
                        node_id: "n-gain".to_string(),
                        port: "in".to_string(),
                    },
                    x: 30.0,
                    y: 40.0,
                });
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let frame_bounds = vcx
        .debug_bounds("node-group-frame-grp-1")
        .expect("node-group-frame-grp-1 bounds");
    let (ox, oy, cw, ch) = window
        .read_with(&vcx, |this, _| {
            let (ox, oy) = this.node_editor().canvas_origin().get();
            let (cw, ch) = this.node_editor().canvas_size().get();
            (ox, oy, cw, ch)
        })
        .unwrap();
    // Click near bottom-right of the group frame and force a tight canvas bound if needed
    window
        .update(&mut vcx, |this, _, _| {
            this.node_editor().canvas_size().set((
                (f32::from(frame_bounds.origin.x) - ox + 40.0).max(200.0),
                (f32::from(frame_bounds.origin.y) - oy + 40.0).max(200.0),
            ));
        })
        .unwrap();
    let tight_bounds = window
        .read_with(&vcx, |this, _| this.node_editor().canvas_size().get())
        .unwrap();
    let click_pos = adr0119_group_frame_safe_pos(&mut vcx);
    vcx.simulate_mouse_move(click_pos, None, gpui::Modifiers::default());
    vcx.simulate_mouse_down(click_pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.simulate_mouse_up(click_pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            let (gid, mx, my) = this
                .active_group_context_menu()
                .expect("group_context_menu should be Some");
            assert_eq!(gid, "grp-1");
            let (expected_x, expected_y) = clamp_context_menu_position(
                f32::from(click_pos.x) - ox,
                f32::from(click_pos.y) - oy,
                tight_bounds.0.max(cw.min(0.0)),
                tight_bounds.1.max(ch.min(0.0)),
                196.0_f32.min(tight_bounds.0),
                GROUP_CONTEXT_MENU_HEIGHT,
            );
            assert!((mx - expected_x).abs() < 1e-3);
            assert!((my - expected_y).abs() < 1e-3);
            assert!(this.active_node_context_menu().is_none());
            assert!(this.active_edge_context_menu().is_none());
            assert_eq!(this.node_editor().selected_group(), Some("grp-1"));
        })
        .unwrap();

    assert!(vcx.debug_bounds("group-context-menu").is_some());
    assert!(vcx.debug_bounds("ctx-group-edit").is_some());
    assert!(vcx.debug_bounds("ctx-group-bypass").is_some());
    assert!(vcx.debug_bounds("ctx-group-ungroup").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0119_i2_group_context_menu_actions_update_state_and_close(cx: &mut gpui::TestAppContext) {
    let dir = adr0119_temp_dir("i2-actions");
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &adr0119_test_app_config()).unwrap();
    let window = cx.open_window(gpui::size(px(1280.0), px(1000.0)), |_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. Bypass Group
    adr0119_right_click_group(&mut vcx);
    adr0119_left_click_selector(&mut vcx, "ctx-group-bypass");
    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().expect("graph");
            let grp = graph
                .node_groups
                .iter()
                .find(|g| g.id == "grp-1")
                .expect("grp-1");
            assert!(grp.enabled);
            assert!(grp.bypass);
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    // 2. Edit Group (opens inline-graph-param-panel, never expands unrelated right pane - ADR 0201)
    adr0119_right_click_group(&mut vcx);
    adr0119_left_click_selector(&mut vcx, "ctx-group-edit");
    window
        .update(&mut vcx, |this, _, cx| {
            assert_eq!(this.node_editor().selected_group(), Some("grp-1"));
            assert!(this.state.right_pane_collapsed);
            assert!(this.active_group_context_menu().is_none());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("inline-graph-param-panel").is_some());

    // 3. Ungroup
    adr0119_right_click_group(&mut vcx);
    adr0119_left_click_selector(&mut vcx, "ctx-group-ungroup");
    window
        .read_with(&vcx, |this, _| {
            let graph = this.current_graph_snapshot().expect("graph");
            assert!(!graph.node_groups.iter().any(|g| g.id == "grp-1"));
            assert!(this.node_editor().selected_group().is_none());
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0119_i3_group_context_menu_clears_on_clicks_and_escape(cx: &mut gpui::TestAppContext) {
    let dir = adr0119_temp_dir("i3-clears");
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &adr0119_test_app_config()).unwrap();
    let window = cx.open_window(gpui::size(px(1280.0), px(1000.0)), |_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // clear_graph_selection
    adr0119_right_click_group(&mut vcx);
    window
        .update(&mut vcx, |this, _, _| {
            assert!(this.active_group_context_menu().is_some());
            this.clear_graph_selection();
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    // escape key
    adr0119_right_click_group(&mut vcx);
    window
        .update(&mut vcx, |this, window, cx| {
            this.root_focus.focus(window, cx);
        })
        .unwrap();
    vcx.run_until_parked();
    vcx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("escape").unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    // group frame left click (at top-right of group frame, outside the menu)
    adr0119_right_click_group(&mut vcx);
    let grp_bounds = vcx
        .debug_bounds("node-group-frame-grp-1")
        .expect("node-group-frame-grp-1 bounds");
    let grp_pos = point(
        grp_bounds.origin.x + grp_bounds.size.width - px(8.0),
        grp_bounds.origin.y + px(8.0),
    );
    vcx.simulate_mouse_move(grp_pos, None, gpui::Modifiers::default());
    vcx.simulate_click(grp_pos, gpui::Modifiers::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    // node left click & right click
    adr0119_right_click_group(&mut vcx);
    adr0119_left_click_selector(&mut vcx, "graph-node-n-in");
    window
        .read_with(&vcx, |this, _| {
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    adr0119_right_click_group(&mut vcx);
    let n_in_bounds = vcx
        .debug_bounds("graph-node-n-in")
        .expect("graph-node-n-in bounds");
    let n_in_pos = point(
        n_in_bounds.origin.x + px(8.0),
        n_in_bounds.origin.y + px(32.0),
    );
    vcx.simulate_mouse_move(n_in_pos, None, gpui::Modifiers::default());
    vcx.simulate_mouse_down(n_in_pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.simulate_mouse_up(n_in_pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(this.active_group_context_menu().is_none());
            assert!(this.active_node_context_menu().is_some());
        })
        .unwrap();

    // canvas left click & right click (empty spot at bottom-right of canvas)
    let canvas_bounds = vcx
        .debug_bounds("node-editor-canvas")
        .expect("node-editor-canvas bounds");
    let empty_pos = point(
        canvas_bounds.origin.x + canvas_bounds.size.width - px(20.0),
        canvas_bounds.origin.y + canvas_bounds.size.height - px(20.0),
    );

    adr0119_right_click_group(&mut vcx);
    vcx.simulate_mouse_move(empty_pos, None, gpui::Modifiers::default());
    vcx.simulate_click(empty_pos, gpui::Modifiers::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    adr0119_right_click_group(&mut vcx);
    vcx.simulate_mouse_move(empty_pos, None, gpui::Modifiers::default());
    vcx.simulate_mouse_down(empty_pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.simulate_mouse_up(empty_pos, MouseButton::Right, gpui::Modifiers::default());
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(this.active_group_context_menu().is_none());
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

fn adr0130_port(node_id: &str, port: &str) -> GraphPortRef {
    GraphPortRef {
        node_id: node_id.to_string(),
        port: port.to_string(),
    }
}

fn adr0130_edge(from_node: &str, from_port: &str, to_node: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: adr0130_port(from_node, from_port),
        to: adr0130_port(to_node, to_port),
        enabled: true,
    }
}

fn adr0130_group(id: &str, node_ids: Vec<&str>) -> NodeGroupConfig {
    NodeGroupConfig {
        id: id.to_string(),
        name: "Group 1".to_string(),
        node_ids: node_ids.into_iter().map(str::to_string).collect(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    }
}

#[test]
fn adr0130_i1_a1_drop_unwired_node_into_group_with_multiple_external_inputs() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("a", GraphNodeKind::Input, 10.0, 10.0),
            test_node_with_kind("b", GraphNodeKind::Input, 10.0, 90.0),
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0),
        ],
        edges: vec![
            adr0130_edge("a", "out", "grp-1", "in"),
            adr0130_edge("b", "out", "grp-1", "in"),
        ],
        node_groups: vec![adr0130_group("grp-1", vec!["n-member"])],
    };

    insert_node_into_group(&mut graph, "grp-1", "n-free").unwrap();
    let group = graph.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
    assert_eq!(group.node_ids, vec!["n-member", "n-free"]);
    assert_eq!(graph.edges.len(), 2);
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "a" && e.to.node_id == "grp-1" && e.to.port == "in")
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "b" && e.to.node_id == "grp-1" && e.to.port == "in")
    );
}

#[test]
fn adr0130_i2_a1_matching_and_conflicting_fan_in_sources_on_group_drop() {
    // Matching fan-in sources {a, b} -> deduplicated to 2 edges
    let mut matching_graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("a", GraphNodeKind::Input, 10.0, 10.0),
            test_node_with_kind("b", GraphNodeKind::Input, 10.0, 90.0),
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0),
        ],
        edges: vec![
            adr0130_edge("a", "out", "grp-1", "in"),
            adr0130_edge("b", "out", "grp-1", "in"),
            adr0130_edge("a", "out", "n-free", "in"),
            adr0130_edge("b", "out", "n-free", "in"),
        ],
        node_groups: vec![adr0130_group("grp-1", vec!["n-member"])],
    };
    insert_node_into_group(&mut matching_graph, "grp-1", "n-free").unwrap();
    assert_eq!(matching_graph.edges.len(), 2);
    assert!(
        matching_graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "a" && e.to.node_id == "grp-1" && e.to.port == "in")
    );
    assert!(
        matching_graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "b" && e.to.node_id == "grp-1" && e.to.port == "in")
    );

    // Subset fan-in source {a} -> conflict error
    let mut subset_graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("a", GraphNodeKind::Input, 10.0, 10.0),
            test_node_with_kind("b", GraphNodeKind::Input, 10.0, 90.0),
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0),
        ],
        edges: vec![
            adr0130_edge("a", "out", "grp-1", "in"),
            adr0130_edge("b", "out", "grp-1", "in"),
            adr0130_edge("a", "out", "n-free", "in"),
        ],
        node_groups: vec![adr0130_group("grp-1", vec!["n-member"])],
    };
    let err_subset = insert_node_into_group(&mut subset_graph, "grp-1", "n-free").unwrap_err();
    assert_eq!(
        err_subset,
        "group `grp-1` cannot absorb conflicting external input edges"
    );

    // Disjoint fan-in source {c} -> conflict error
    let mut disjoint_graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("a", GraphNodeKind::Input, 10.0, 10.0),
            test_node_with_kind("b", GraphNodeKind::Input, 10.0, 90.0),
            test_node_with_kind("c", GraphNodeKind::Input, 10.0, 170.0),
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0),
        ],
        edges: vec![
            adr0130_edge("a", "out", "grp-1", "in"),
            adr0130_edge("b", "out", "grp-1", "in"),
            adr0130_edge("c", "out", "n-free", "in"),
        ],
        node_groups: vec![adr0130_group("grp-1", vec!["n-member"])],
    };
    let err_disjoint = insert_node_into_group(&mut disjoint_graph, "grp-1", "n-free").unwrap_err();
    assert_eq!(
        err_disjoint,
        "group `grp-1` cannot absorb conflicting external input edges"
    );
}

#[test]
fn adr0130_i3_a1_rejects_external_inputs_to_multiple_group_members() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("a", GraphNodeKind::Input, 10.0, 10.0),
            test_node_with_kind("b", GraphNodeKind::Input, 10.0, 90.0),
            test_node_with_kind("n1", GraphNodeKind::Compressor, 118.0, 166.0),
            test_node_with_kind("n2", GraphNodeKind::GainPan, 118.0, 250.0),
        ],
        edges: vec![
            adr0130_edge("a", "out", "n1", "in"),
            adr0130_edge("b", "out", "n2", "in"),
        ],
        node_groups: vec![adr0130_group("grp-1", vec!["n1", "n2"])],
    };

    let err = rewire_group_edges(&mut graph, "grp-1").unwrap_err();
    assert_eq!(
        err,
        "group `grp-1` cannot absorb conflicting external input edges"
    );
}

#[test]
fn adr0130_i4_a1_drop_unwired_node_into_group_with_multiple_external_outputs() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-member", GraphNodeKind::Compressor, 118.0, 166.0),
            test_node_with_kind("n-free", GraphNodeKind::GainPan, 118.0, 250.0),
            test_node_with_kind("out1", GraphNodeKind::Output, 450.0, 100.0),
            test_node_with_kind("out2", GraphNodeKind::Output, 450.0, 200.0),
        ],
        edges: vec![
            adr0130_edge("grp-1", "out", "out1", "in"),
            adr0130_edge("grp-1", "out", "out2", "in"),
        ],
        node_groups: vec![adr0130_group("grp-1", vec!["n-member"])],
    };

    insert_node_into_group(&mut graph, "grp-1", "n-free").unwrap();
    let group = graph.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
    assert_eq!(group.node_ids, vec!["n-member", "n-free"]);
    assert_eq!(graph.edges.len(), 2);
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "grp-1" && e.from.port == "out" && e.to.node_id == "out1")
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.from.node_id == "grp-1" && e.from.port == "out" && e.to.node_id == "out2")
    );
}

fn adr0136_setup_node_editor(
    cx: &mut gpui::TestAppContext,
    label: &str,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    gpui::WindowHandle<crate::app::VoxidApp>,
    gpui::VisualTestContext,
) {
    let dir = adr0119_temp_dir(label);
    let cfg_path = dir.join("config.toml");
    let mut cfg = adr0119_test_app_config();
    if let Some(graph) = cfg.graph.as_mut() {
        for node in &mut graph.nodes {
            node.position.y = 120.0;
        }
        for grp in &mut graph.node_groups {
            grp.position.y = 54.0;
        }
    }
    voxid::fs::save_config(&cfg_path, &cfg).unwrap();
    let window = cx.open_window(gpui::size(px(1280.0), px(1000.0)), |_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    (dir, cfg_path, window, vcx)
}

fn adr0136_double_click_pos(vcx: &mut gpui::VisualTestContext, pos: gpui::Point<gpui::Pixels>) {
    vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
    vcx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: pos,
        modifiers: gpui::Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: MouseButton::Left,
        position: pos,
        modifiers: gpui::Modifiers::default(),
        click_count: 2,
    });
    vcx.run_until_parked();
}

fn adr0136_type_text(vcx: &mut gpui::VisualTestContext, text: &str) {
    for ch in text.chars() {
        if ch == ' ' {
            vcx.simulate_keystrokes("space");
        } else {
            let s = ch.to_string();
            vcx.simulate_keystrokes(&s);
        }
    }
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0136_i1_a1_double_click_group_frame_starts_inline_rename(cx: &mut gpui::TestAppContext) {
    let (dir, _cfg_path, window, mut vcx) = adr0136_setup_node_editor(cx, "0136-dbl");

    // Double-click group-title-grp-1 first
    let title_pos = vcx
        .debug_bounds("group-title-grp-1")
        .expect("missing debug_bounds for `group-title-grp-1`")
        .center();
    adr0136_double_click_pos(&mut vcx, title_pos);

    window
        .read_with(&vcx, |this, _| {
            let (gid, buf, _) = this
                .node_editor()
                .group_rename()
                .expect("group_rename_input should be Some after title double-click");
            assert_eq!(gid, "grp-1");
            assert_eq!(buf, "Group 1");
            assert!(this.is_text_input_focused());
        })
        .unwrap();

    // Cancel with Escape, then double-click group frame
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            assert!(this.node_editor().group_rename().is_none());
        })
        .unwrap();

    let frame_pos = adr0119_group_frame_safe_pos(&mut vcx);
    adr0136_double_click_pos(&mut vcx, frame_pos);

    window
        .read_with(&vcx, |this, _| {
            let (gid, buf, _) = this
                .node_editor()
                .group_rename()
                .expect("group_rename_input should be Some after frame double-click");
            assert_eq!(gid, "grp-1");
            assert_eq!(buf, "Group 1");
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0136_i1_a1_context_menu_rename_group_closes_menu_and_starts_rename(
    cx: &mut gpui::TestAppContext,
) {
    let (dir, _cfg_path, window, mut vcx) = adr0136_setup_node_editor(cx, "0136-ctx");

    adr0119_right_click_group(&mut vcx);
    assert!(vcx.debug_bounds("group-context-menu").is_some());
    assert!(vcx.debug_bounds("ctx-group-rename").is_some());

    adr0119_left_click_selector(&mut vcx, "ctx-group-rename");

    window
        .read_with(&vcx, |this, _| {
            assert!(this.active_group_context_menu().is_none());
            let (gid, buf, _) = this
                .node_editor()
                .group_rename()
                .expect("group_rename_input should be Some after ctx-group-rename click");
            assert_eq!(gid, "grp-1");
            assert_eq!(buf, "Group 1");
            assert!(this.is_text_input_focused());
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0136_i3_a1_enter_commits_trimmed_name_persists_and_supports_undo_redo(
    cx: &mut gpui::TestAppContext,
) {
    let (dir, cfg_path, window, mut vcx) = adr0136_setup_node_editor(cx, "0136-cmt");

    let frame_pos = adr0119_group_frame_safe_pos(&mut vcx);
    adr0136_double_click_pos(&mut vcx, frame_pos);

    // Clear "Group 1" (7 chars) and type "  Vocals  "
    for _ in 0..7 {
        vcx.simulate_keystrokes("backspace");
    }
    adr0136_type_text(&mut vcx, "  Vocals  ");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert!(this.node_editor().group_rename().is_none());
            assert!(this.last_error.is_none());
            assert_eq!(this.undo_stack.len(), 1);
            let g = this.current_graph_snapshot().unwrap();
            let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(grp.name, "Vocals");
        })
        .unwrap();

    let persisted = voxid::fs::load_config(&cfg_path).unwrap().unwrap();
    let persisted_grp = persisted
        .graph
        .as_ref()
        .unwrap()
        .node_groups
        .iter()
        .find(|g| g.id == "grp-1")
        .unwrap();
    assert_eq!(persisted_grp.name, "Vocals");

    // Single-step Undo
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.undo_config());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let g = this.current_graph_snapshot().unwrap();
            let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(grp.name, "Group 1");
        })
        .unwrap();

    // Single-step Redo
    window
        .update(&mut vcx, |this, _, cx| {
            assert!(this.redo_config());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    window
        .read_with(&vcx, |this, _| {
            let g = this.current_graph_snapshot().unwrap();
            let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(grp.name, "Vocals");
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0136_i2_a1_enter_rejects_empty_and_whitespace_name_with_error(cx: &mut gpui::TestAppContext) {
    let (dir, _cfg_path, window, mut vcx) = adr0136_setup_node_editor(cx, "0136-emp");

    let frame_pos = adr0119_group_frame_safe_pos(&mut vcx);
    adr0136_double_click_pos(&mut vcx, frame_pos);

    // Clear "Group 1" -> empty string
    for _ in 0..7 {
        vcx.simulate_keystrokes("backspace");
    }
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert!(this.last_error.is_some());
            assert!(this.node_editor().group_rename().is_some());
            assert_eq!(this.undo_stack.len(), 0);
            let g = this.current_graph_snapshot().unwrap();
            let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(grp.name, "Group 1");
        })
        .unwrap();

    // Whitespace-only
    adr0136_type_text(&mut vcx, "   ");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert!(this.last_error.is_some());
            assert!(this.node_editor().group_rename().is_some());
            assert_eq!(this.undo_stack.len(), 0);
            let g = this.current_graph_snapshot().unwrap();
            let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(grp.name, "Group 1");
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0136_i4_i5_a1_escape_cancels_and_unchanged_enter_skips_undo(cx: &mut gpui::TestAppContext) {
    let (dir, _cfg_path, window, mut vcx) = adr0136_setup_node_editor(cx, "0136-esc");

    let frame_pos = adr0119_group_frame_safe_pos(&mut vcx);
    adr0136_double_click_pos(&mut vcx, frame_pos);

    // Edit and press Escape -> cancelled
    adr0136_type_text(&mut vcx, "X");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert!(this.node_editor().group_rename().is_none());
            assert_eq!(this.undo_stack.len(), 0);
            let g = this.current_graph_snapshot().unwrap();
            let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(grp.name, "Group 1");
        })
        .unwrap();

    // Start again and press Enter without changing -> skips undo
    adr0136_double_click_pos(&mut vcx, frame_pos);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    window
        .read_with(&vcx, |this, _| {
            assert!(this.node_editor().group_rename().is_none());
            assert_eq!(this.undo_stack.len(), 0);
            let g = this.current_graph_snapshot().unwrap();
            let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
            assert_eq!(grp.name, "Group 1");
        })
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0194_i6_a3_evaluate_drop_target_and_border_color() {
    let g_in = NodeGroupConfig {
        id: "g-in".to_string(),
        name: "Inputs".to_string(),
        node_ids: vec!["in-1".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 100.0, y: 100.0 },
    };
    let g_empty_with_in = NodeGroupConfig {
        id: "g-empty-in".to_string(),
        name: "Empty In".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 500.0, y: 100.0 },
    };
    let g_empty_with_out = NodeGroupConfig {
        id: "g-empty-out".to_string(),
        name: "Empty Out".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 500.0, y: 300.0 },
    };
    let graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("in-1", GraphNodeKind::Input, 118.0, 166.0),
            test_node_with_kind("in-2", GraphNodeKind::Input, 20.0, 20.0),
            test_node_with_kind("n-gain", GraphNodeKind::GainPan, 20.0, 200.0),
            test_node_with_kind("out-1", GraphNodeKind::Output, 20.0, 400.0),
            test_node_with_kind("n-split", GraphNodeKind::Splitter, 20.0, 500.0),
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-2".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "g-empty-in".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "g-empty-out".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: vec![g_in.clone(), g_empty_with_in, g_empty_with_out],
    };

    // Compatible Input dropped into InputEndpoint -> Compatible + ACCENT_GREEN
    let ok_eval = evaluate_drop_target_group_at(&graph, None, "in-2", Some((140.0, 140.0)), 1.0)
        .expect("should hit g-in");
    assert_eq!(
        ok_eval,
        DropTargetEvaluation::Compatible("g-in".to_string())
    );
    assert_eq!(
        endpoint_frame_border(
            group_frame_drop_state(Some(&ok_eval), &g_in.id),
            false,
            g_in.enabled
        )
        .color,
        ACCENT_GREEN
    );

    // GainPan dropped into InputEndpoint -> Incompatible + ACCENT_RED
    let bad_mix = evaluate_drop_target_group_at(&graph, None, "n-gain", Some((140.0, 140.0)), 1.0)
        .expect("should hit g-in");
    assert!(matches!(
        bad_mix,
        DropTargetEvaluation::Incompatible { ref group_id, .. } if group_id == "g-in"
    ));
    assert_eq!(
        endpoint_frame_border(
            group_frame_drop_state(Some(&bad_mix), &g_in.id),
            false,
            g_in.enabled
        )
        .color,
        ACCENT_RED
    );
    assert_eq!(
        group_frame_state_badge(Some(&ok_eval), &g_in),
        Some(super::layout::GroupStateBadge {
            label: "DROP OK",
            tone: crate::ui::primitives::BadgeTone::Success,
        })
    );
    assert_eq!(
        group_frame_state_badge(Some(&bad_mix), &g_in),
        Some(super::layout::GroupStateBadge {
            label: "INCOMPATIBLE",
            tone: crate::ui::primitives::BadgeTone::Danger,
        })
    );
    let mut g_byp = g_in.clone();
    g_byp.bypass = true;
    assert_eq!(
        endpoint_frame_border(None, true, g_byp.enabled).color,
        ACCENT_AMBER
    );
    assert_eq!(
        endpoint_frame_border(None, true, g_byp.enabled).width_px,
        2.0
    );
    assert_eq!(group_frame_state_badge(None, &g_byp), None);
    let mut g_off = g_in.clone();
    g_off.enabled = false;
    assert_eq!(group_frame_state_badge(None, &g_off), None);
    assert_eq!(group_frame_state_badge(None, &g_in), None);

    // Splitter dropped into InputEndpoint -> Incompatible (find_drop_target wrapper still None)
    let bad_split =
        evaluate_drop_target_group_at(&graph, None, "n-split", Some((140.0, 140.0)), 1.0)
            .expect("should hit g-in");
    assert!(matches!(
        bad_split,
        DropTargetEvaluation::Incompatible { ref group_id, .. } if group_id == "g-in"
    ));
    assert_eq!(
        find_drop_target_group_id_at(&graph, None, "n-split", Some((140.0, 140.0)), 1.0),
        None
    );

    // Input dropped into empty group with incoming edge -> Incompatible
    let bad_empty_in =
        evaluate_drop_target_group_at(&graph, None, "in-2", Some((540.0, 140.0)), 1.0)
            .expect("should hit g-empty-in");
    assert!(matches!(
        bad_empty_in,
        DropTargetEvaluation::Incompatible { ref group_id, .. } if group_id == "g-empty-in"
    ));

    // Output dropped into empty group with outgoing edge -> Incompatible
    let bad_empty_out =
        evaluate_drop_target_group_at(&graph, None, "out-1", Some((540.0, 340.0)), 1.0)
            .expect("should hit g-empty-out");
    assert!(matches!(
        bad_empty_out,
        DropTargetEvaluation::Incompatible { ref group_id, .. } if group_id == "g-empty-out"
    ));
}

#[test]
fn adr0194_i6_a3_rewire_endpoint_groups_and_deduplicate() {
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("in-1", GraphNodeKind::Input, 0.0, 0.0),
            test_node_with_kind("in-2", GraphNodeKind::Input, 0.0, 100.0),
            test_node_with_kind("n-gain", GraphNodeKind::GainPan, 260.0, 0.0),
            test_node_with_kind("out-1", GraphNodeKind::Output, 520.0, 0.0),
            test_node_with_kind("out-2", GraphNodeKind::Output, 520.0, 100.0),
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-2".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-2".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: vec![
            NodeGroupConfig {
                id: "g-in".to_string(),
                name: "Inputs".to_string(),
                node_ids: vec!["in-1".to_string(), "in-2".to_string()],
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 0.0 },
            },
            NodeGroupConfig {
                id: "g-out".to_string(),
                name: "Outputs".to_string(),
                node_ids: vec!["out-1".to_string(), "out-2".to_string()],
                enabled: true,
                bypass: false,
                position: NodePosition { x: 500.0, y: 0.0 },
            },
        ],
    };

    rewire_group_edges(&mut graph, "g-in").expect("InputEndpoint rewire should succeed");
    rewire_group_edges(&mut graph, "g-out").expect("OutputEndpoint rewire should succeed");
    assert_eq!(graph.edges.len(), 2);
    assert_eq!(graph.edges[0].from.node_id, "g-in");
    assert_eq!(graph.edges[0].to.node_id, "n-gain");
    assert_eq!(graph.edges[1].from.node_id, "n-gain");
    assert_eq!(graph.edges[1].to.node_id, "g-out");
}

#[test]
fn adr0206_i1_a1_clamp_context_menu_flips_above_and_left_on_overflow() {
    // Bottom-right overflow flips above and left of pointer while staying in [4.0, max].
    assert_eq!(
        clamp_context_menu_position(780.0, 580.0, 800.0, 600.0, 196.0, 140.0),
        (584.0, 440.0)
    );

    // Bottom overflow only flips y and preserves x.
    assert_eq!(
        clamp_context_menu_position(100.0, 500.0, 800.0, 600.0, 156.0, 278.0),
        (100.0, 222.0)
    );

    // Exact fit boundary does not flip; 1.0 px past boundary flips both axes.
    assert_eq!(
        clamp_context_menu_position(640.0, 318.0, 800.0, 600.0, 156.0, 278.0),
        (640.0, 318.0)
    );
    assert_eq!(
        clamp_context_menu_position(641.0, 319.0, 800.0, 600.0, 156.0, 278.0),
        (485.0, 41.0)
    );

    // Flipping past top or left margin clamps back to 4.0.
    assert_eq!(
        clamp_context_menu_position(100.0, 200.0, 800.0, 400.0, 156.0, 278.0),
        (100.0, 4.0)
    );
    assert_eq!(
        clamp_context_menu_position(150.0, 100.0, 300.0, 600.0, 156.0, 278.0),
        (4.0, 100.0)
    );

    // Negative and non-finite coordinates clamp to 4.0.
    assert_eq!(
        clamp_context_menu_position(-10.0, -5.0, 800.0, 600.0, 196.0, 140.0),
        (4.0, 4.0)
    );
    assert_eq!(
        clamp_context_menu_position(f32::NAN, f32::INFINITY, 800.0, 600.0, 196.0, 140.0),
        (4.0, 4.0)
    );
    assert_eq!(
        clamp_context_menu_position(f32::NEG_INFINITY, f32::NAN, 800.0, 600.0, 196.0, 140.0),
        (4.0, 4.0)
    );

    // Non-finite and negative canvas/menu sizes normalize to 0.0 without NaN propagation.
    assert_eq!(
        clamp_context_menu_position(50.0, 50.0, f32::NAN, -100.0, f32::INFINITY, -20.0),
        (4.0, 4.0)
    );
    assert_eq!(
        clamp_context_menu_position(50.0, 50.0, -100.0, f32::NEG_INFINITY, -20.0, f32::NAN),
        (4.0, 4.0)
    );

    // Tiny canvas smaller than menu clamps cleanly without inverting bounds.
    assert_eq!(
        clamp_context_menu_position(50.0, 50.0, 150.0, 100.0, 196.0, 140.0),
        (4.0, 4.0)
    );

    // Re-clamping with identical canvas and menu sizes is idempotent.
    let (cw, ch) = (800.0, 600.0);
    let mw = NODE_CONTEXT_MENU_WIDTH;
    let mh = node_context_menu_height(false, true, 2);
    let bot = clamp_context_menu_position(120.0, 540.0, cw, ch, mw, mh);
    assert_eq!(
        clamp_context_menu_position(bot.0, bot.1, cw, ch, mw, mh),
        bot
    );
    let right = clamp_context_menu_position(760.0, 120.0, cw, ch, mw, mh);
    assert_eq!(
        clamp_context_menu_position(right.0, right.1, cw, ch, mw, mh),
        right
    );
}

#[test]
fn adr0206_i2_a2_dynamic_context_menu_heights_match_item_counts() {
    assert_eq!(context_menu_height_for_items(0), 10.0);
    assert_eq!(context_menu_height_for_items(1), 42.0);
    assert_eq!(context_menu_height_for_items(8), 294.0);
    for n in 1..=10 {
        let diff = context_menu_height_for_items(n + 1) - context_menu_height_for_items(n);
        assert_eq!(diff, 36.0, "expected +36.0px step for n={n}");
    }

    assert_eq!(node_context_menu_item_count(false, false, 0), 8);
    assert_eq!(node_context_menu_height(false, false, 0), 294.0);
    assert_eq!(node_context_menu_item_count(false, true, 3), 12);
    assert_eq!(node_context_menu_height(false, true, 3), 438.0);
    assert_eq!(node_context_menu_item_count(true, false, 0), 8);
    assert_eq!(node_context_menu_item_count(true, true, 2), 11);
    assert_eq!(node_context_menu_height(true, true, 2), 402.0);

    const {
        assert!(GROUP_CONTEXT_MENU_HEIGHT == 294.0);
        assert!(EDGE_CONTEXT_MENU_HEIGHT == 303.0);
        assert!(EDGE_CONTEXT_MENU_WIDTH == 180.0);
    }

    let graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-in", GraphNodeKind::Input, 0.0, 0.0),
            test_node_with_kind("n-g1", GraphNodeKind::GainPan, 100.0, 0.0),
            test_node_with_kind("n-g2", GraphNodeKind::GainPan, 200.0, 0.0),
            test_node_with_kind("n-g3", GraphNodeKind::GainPan, 300.0, 0.0),
        ],
        edges: Vec::new(),
        node_groups: vec![
            voxid::graph::NodeGroupConfig {
                id: "grp-self".to_string(),
                name: "Self".to_string(),
                node_ids: vec!["n-g1".to_string()],
                enabled: true,
                bypass: false,
                position: voxid::config::NodePosition { x: 80.0, y: 0.0 },
            },
            voxid::graph::NodeGroupConfig {
                id: "grp-c1".to_string(),
                name: "Compat 1".to_string(),
                node_ids: vec!["n-g2".to_string()],
                enabled: true,
                bypass: false,
                position: voxid::config::NodePosition { x: 180.0, y: 0.0 },
            },
            voxid::graph::NodeGroupConfig {
                id: "grp-c2".to_string(),
                name: "Compat 2".to_string(),
                node_ids: vec!["n-g3".to_string()],
                enabled: true,
                bypass: false,
                position: voxid::config::NodePosition { x: 280.0, y: 0.0 },
            },
            voxid::graph::NodeGroupConfig {
                id: "grp-in".to_string(),
                name: "Input Only".to_string(),
                node_ids: vec!["n-in".to_string()],
                enabled: true,
                bypass: false,
                position: voxid::config::NodePosition { x: 0.0, y: 0.0 },
            },
        ],
    };
    let compat = compatible_groups_for_node_menu(&graph, &[], "n-g1", Some("grp-self"));
    assert_eq!(
        compat,
        vec![
            ("grp-c1".to_string(), "Compat 1".to_string()),
            ("grp-c2".to_string(), "Compat 2".to_string()),
        ]
    );
    assert!(compatible_groups_for_node_menu(&graph, &[], "missing", None).is_empty());

    let mod_rs = include_str!("mod.rs");
    assert!(
        !mod_rs.contains("NODE_CONTEXT_MENU_HEIGHT"),
        "NODE_CONTEXT_MENU_HEIGHT must be removed from node_editor/mod.rs"
    );
}

#[gpui::test]
fn adr0206_i3_a3_context_menu_frame_max_height_applies_scroll_safety_valve(
    cx: &mut gpui::TestAppContext,
) {
    struct Harness {
        max_h: Option<f32>,
    }

    impl gpui::Render for Harness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut menu = ContextMenuFrame::new("test-max-h-menu", 16.0, 16.0).width_px(180.0);
            if let Some(h) = self.max_h {
                menu = menu.max_height_px(h);
            }
            for i in 0..12 {
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("item-{i}")))
                        .h(px(30.0))
                        .child(format!("Item {i}")),
                );
            }
            div().relative().size_full().child(menu)
        }
    }

    let window = cx.open_window(gpui::size(px(640.0), px(640.0)), |_w, _cx| Harness {
        max_h: Some(120.0),
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let h_capped: f32 = vcx
        .debug_bounds("test-max-h-menu")
        .expect("capped menu bounds")
        .size
        .height
        .into();
    assert!(
        h_capped <= 120.5 && h_capped > 0.0,
        "expected finite max_height_px(120.0) to cap height, got {h_capped}"
    );

    for (label, max_h, expect_unbounded, expect_zero) in [
        ("none", None, true, false),
        ("nan", Some(f32::NAN), true, false),
        ("inf", Some(f32::INFINITY), true, false),
        ("zero", Some(0.0), false, true),
        ("neg", Some(-12.0), false, true),
    ] {
        window
            .update(&mut vcx, |this, _, cx| {
                this.max_h = max_h;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let actual_h: f32 = vcx
            .debug_bounds("test-max-h-menu")
            .unwrap_or_else(|| panic!("menu bounds for {label}"))
            .size
            .height
            .into();
        if expect_unbounded {
            assert!(
                actual_h > 300.0,
                "expected {label} max_height_px to stay unbounded, got {actual_h}"
            );
        }
        if expect_zero {
            // In border-box layout, clamping content max-height to 0.0 px leaves only chrome (padding 4*2 + border 1*2 = 10.0 px).
            assert!(
                (actual_h - CONTEXT_MENU_CHROME_Y_PX).abs() <= 0.5,
                "expected {label} max_height_px to clamp content to 0.0 (border-box chrome {CONTEXT_MENU_CHROME_Y_PX} px), got {actual_h}"
            );
        }
    }
}

#[gpui::test]
fn adr0206_i1_i4_a4_all_three_node_editor_menus_flip_and_clamp_in_low_canvas(
    cx: &mut gpui::TestAppContext,
) {
    let dir = adr0119_temp_dir("ctx-menu-flip");
    let cfg_path = dir.join("config.toml");
    let mut cfg = adr0119_test_app_config();
    if let Some(graph) = cfg.graph.as_mut() {
        for idx in 1..=3 {
            let nid = format!("n-compat-{idx}");
            let gid = format!("grp-compat-{idx}");
            graph.nodes.push(test_node_with_kind(
                &nid,
                GraphNodeKind::GainPan,
                260.0 + idx as f32 * 40.0,
                160.0,
            ));
            graph.node_groups.push(voxid::graph::NodeGroupConfig {
                id: gid,
                name: format!("Compat Group {idx}"),
                node_ids: vec![nid],
                enabled: true,
                bypass: false,
                position: voxid::config::NodePosition {
                    x: 240.0 + idx as f32 * 40.0,
                    y: 140.0,
                },
            });
        }
    }
    voxid::fs::save_config(&cfg_path, &cfg.normalized()).unwrap();
    let window = cx.open_window(gpui::size(px(1280.0), px(720.0)), |_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let canvas_bounds = vcx
        .debug_bounds("node-editor-canvas")
        .expect("node-editor-canvas bounds");
    let cw: f32 = canvas_bounds.size.width.into();
    let canvas_left: f32 = canvas_bounds.left().into();
    let canvas_top: f32 = canvas_bounds.top().into();

    let edge_from = GraphPortRef {
        node_id: "n-in".to_string(),
        port: "out".to_string(),
    };
    let edge_to = GraphPortRef {
        node_id: "grp-1".to_string(),
        port: "in".to_string(),
    };

    for (label, test_ch, expected_cap) in [
        ("low-240", 240.0_f32, 232.0_f32),
        ("shrunk-120", 120.0_f32, 112.0_f32),
    ] {
        let raw_x = cw - 20.0;
        let raw_y = test_ch - 20.0;

        for (menu_id, item_id, mode) in [
            ("edge-context-menu", "ctx-edge-delete", 0usize),
            ("node-context-menu", "ctx-node-delete", 1usize),
            ("group-context-menu", "ctx-group-ungroup", 2usize),
        ] {
            let ef = edge_from.clone();
            let et = edge_to.clone();
            window
                .update(&mut vcx, |this, _, cx| {
                    this.node_editor().canvas_size().set((cw, test_ch));
                    match mode {
                        0 => this.open_edge_context_menu(ef, et, raw_x, raw_y),
                        1 => this.open_node_context_menu("n-gain".to_string(), raw_x, raw_y),
                        _ => this.open_group_context_menu("grp-1".to_string(), raw_x, raw_y),
                    };
                    cx.notify();
                })
                .unwrap();
            vcx.run_until_parked();

            let bounds = vcx
                .debug_bounds(menu_id)
                .unwrap_or_else(|| panic!("{label}: missing bounds for {menu_id}"));
            let rel_left = f32::from(bounds.left()) - canvas_left;
            let rel_top = f32::from(bounds.top()) - canvas_top;
            let actual_h: f32 = bounds.size.height.into();
            assert!(
                rel_left < raw_x && rel_top < raw_y,
                "{label} {menu_id} should flip left/above: rel=({rel_left}, {rel_top}), raw=({raw_x}, {raw_y})"
            );
            assert!(
                rel_top >= 0.0 && rel_top + actual_h <= test_ch + 0.5,
                "{label} {menu_id} overflows vertical canvas bounds: rel_top={rel_top}, h={actual_h}, ch={test_ch}"
            );
            assert!(
                actual_h <= expected_cap + 0.5,
                "{label} {menu_id} exceeded max_height_px cap: h={actual_h}, cap={expected_cap}"
            );
            assert!(
                vcx.debug_bounds(item_id).is_some(),
                "{label} {menu_id} missing required item {item_id}"
            );
        }
    }

    // Re-render shrinking canvas_bounds while edge menu stays open to confirm follow-up clamping.
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_edge_context_menu(edge_from.clone(), edge_to.clone(), cw - 20.0, 220.0);
            this.node_editor().canvas_size().set((cw, 240.0));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    window
        .update(&mut vcx, |this, _, cx| {
            this.node_editor().canvas_size().set((cw, 110.0));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let shrunk_edge = vcx
        .debug_bounds("edge-context-menu")
        .expect("shrunk edge-context-menu bounds");
    let shrunk_edge_top = f32::from(shrunk_edge.top()) - canvas_top;
    let shrunk_edge_h: f32 = shrunk_edge.size.height.into();
    assert!(
        shrunk_edge_top >= 0.0
            && shrunk_edge_top + shrunk_edge_h <= 110.5
            && shrunk_edge_h <= 102.5,
        "shrunk edge menu failed to follow canvas_bounds: top={shrunk_edge_top}, h={shrunk_edge_h}"
    );

    // Very short canvas (ch = 70.0) floors max_height_px at 80.0 px.
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_group_context_menu("grp-1".to_string(), 100.0, 50.0);
            this.node_editor().canvas_size().set((cw, 70.0));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let tiny_group = vcx
        .debug_bounds("group-context-menu")
        .expect("tiny group-context-menu bounds");
    let tiny_group_h: f32 = tiny_group.size.height.into();
    assert!(
        (79.5..=80.5).contains(&tiny_group_h),
        "expected ch=70.0 to floor group menu max_height_px at 80.0, got {tiny_group_h}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn adr0231_group(enabled: bool, bypass: bool) -> NodeGroupConfig {
    NodeGroupConfig {
        id: "g".to_string(),
        name: "Group".to_string(),
        node_ids: Vec::new(),
        enabled,
        bypass,
        position: NodePosition { x: 0.0, y: 0.0 },
    }
}

/// `None`, compatible / incompatible with `g`, and compatible / incompatible with another group.
fn adr0231_drop_evals() -> [Option<DropTargetEvaluation>; 5] {
    let incompatible = |id: &str| DropTargetEvaluation::Incompatible {
        group_id: id.to_string(),
        reason: "test".to_string(),
    };
    [
        None,
        Some(DropTargetEvaluation::Compatible("g".to_string())),
        Some(incompatible("g")),
        Some(DropTargetEvaluation::Compatible("other".to_string())),
        Some(incompatible("other")),
    ]
}

#[test]
fn adr0231_i3_a1_group_badge_never_says_off() {
    for (i, eval) in adr0231_drop_evals().iter().enumerate() {
        for enabled in [false, true] {
            for bypass in [false, true] {
                let label = group_frame_state_badge(eval.as_ref(), &adr0231_group(enabled, bypass))
                    .map(|b| b.label);
                let expected = match i {
                    1 => Some("DROP OK"),
                    2 => Some("INCOMPATIBLE"),
                    _ => None,
                };
                assert_eq!(
                    label, expected,
                    "eval={eval:?} enabled={enabled} bypass={bypass}"
                );
                assert_ne!(label, Some("OFF"));
            }
        }
    }
}

/// Selection is no input of the badge any more (root ADR 0273).
#[test]
fn adr0281_i1_i2_a1_group_badge_ignores_enabled_and_bypass() {
    for eval in &adr0231_drop_evals() {
        let badges = [(false, false), (false, true), (true, false), (true, true)].map(
            |(enabled, bypass)| {
                group_frame_state_badge(eval.as_ref(), &adr0231_group(enabled, bypass))
            },
        );
        assert!(
            badges.iter().all(|badge| *badge == badges[0]),
            "{eval:?}: {badges:?}"
        );
        assert_ne!(badges[0].map(|badge| badge.label), Some("BYP"), "{eval:?}");
    }
}

#[test]
fn adr0231_i4_i5_a1_endpoint_frame_border_rules() {
    let evals = adr0231_drop_evals();
    let states = evals
        .each_ref()
        .map(|e| group_frame_drop_state(e.as_ref(), "g"));
    assert_eq!(
        states,
        [
            None,
            Some(FrameDropState::Compatible),
            Some(FrameDropState::Incompatible),
            None,
            None,
        ]
    );

    for drop in states {
        for selected in [false, true] {
            for enabled in [false, true] {
                let (color, width_px) = match (drop, selected, enabled) {
                    (Some(FrameDropState::Compatible), ..) => (ACCENT_GREEN, 2.0),
                    (Some(FrameDropState::Incompatible), ..) => (ACCENT_RED, 2.0),
                    (None, true, _) => (ACCENT_AMBER, 2.0),
                    (None, false, true) => (ACCENT_BLUE, 1.0),
                    (None, false, false) => (BORDER_SUBTLE, 1.0),
                };
                assert_eq!(
                    endpoint_frame_border(drop, selected, enabled),
                    EndpointFrameBorder { color, width_px },
                    "drop={drop:?} selected={selected} enabled={enabled}"
                );
            }
        }
    }
}

#[test]
fn adr0231_i6_a1_frame_colors_meet_non_text_contrast() {
    let group_inner = blend_srgb_over(0x1f2633, BG_WINDOW, 0x44);
    assert_eq!(group_inner, 0x15181f);
    let mut colors = std::collections::BTreeSet::new();
    for drop in [
        None,
        Some(FrameDropState::Compatible),
        Some(FrameDropState::Incompatible),
    ] {
        for selected in [false, true] {
            for enabled in [false, true] {
                colors.insert(endpoint_frame_border(drop, selected, enabled).color);
            }
        }
    }
    assert_eq!(colors.len(), 5);
    for color in colors {
        for bg in [BG_WINDOW, group_inner, BG_CARD] {
            assert!(
                meets_wcag_aa_non_text(color, bg),
                "0x{color:06x} on 0x{bg:06x} is below 3:1"
            );
        }
    }
}

#[test]
fn adr0235_i2_i3_a1_group_chrome_metrics_boundaries() {
    for text_scale in [1.0, 2.0] {
        let base = group_chrome_metrics(GraphView::new((0.0, 0.0), 1.0, text_scale));
        for zoom in [0.5, 1.0 / 1.08, 1.0, 2.0] {
            let m = group_chrome_metrics(GraphView::new((0.0, 0.0), zoom, text_scale));
            assert_eq!(m.header_h, base.header_h * zoom);
            assert_eq!(m.port_h, base.port_h * zoom);
            assert_eq!(m.extra_top, base.extra_top * zoom);
            let view = GraphView::new((10.0, 20.0), zoom, text_scale);
            let scale = zoom * text_scale;
            let rect = group_frame_rect_px((100.0, 80.0, 260.0, 110.0), view);
            assert_eq!(rect.0, 110.0 * scale);
            assert_eq!(rect.1, 100.0 * scale - m.extra_top);
            assert_eq!(rect.2, 260.0 * scale);
            assert!((rect.1 + rect.3 - 210.0 * scale).abs() < 1e-3);
        }
    }
}

const ADR0235_ZOOMS: [f32; 4] = [0.5, 1.0 / 1.08, 1.0, 2.0];
const ADR0235_TEXT_SCALES: [f32; 2] = [1.0, 2.0];

/// A series group with two members and an empty group, both wired.
fn adr0235_setup(
    cx: &mut gpui::TestAppContext,
    label: &str,
) -> (
    std::path::PathBuf,
    gpui::WindowHandle<crate::app::VoxidApp>,
    gpui::VisualTestContext,
) {
    adr0273_setup_with(cx, label, |_| {})
}

fn adr0273_setup_with(
    cx: &mut gpui::TestAppContext,
    label: &str,
    customize: impl FnOnce(&mut AudioGraphConfig),
) -> (
    std::path::PathBuf,
    gpui::WindowHandle<crate::app::VoxidApp>,
    gpui::VisualTestContext,
) {
    let group = |id: &str, node_ids: Vec<String>, x: f32, y: f32| voxid::graph::NodeGroupConfig {
        id: id.to_string(),
        name: "A Very Long Group Name For Layout".to_string(),
        node_ids,
        enabled: false,
        bypass: false,
        position: NodePosition { x, y },
    };
    let mut cfg = adr0119_test_app_config();
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-in", GraphNodeKind::Input, 20.0, 120.0),
            test_node_with_kind("n-m1", GraphNodeKind::GainPan, 278.0, 146.0),
            test_node_with_kind("n-m2", GraphNodeKind::GainPan, 278.0, 260.0),
            test_node_with_kind("n-out", GraphNodeKind::Output, 900.0, 120.0),
        ],
        edges: vec![
            test_edge("n-in", "out", "grp-s", "in"),
            test_edge("grp-s", "out", "grp-e", "in"),
            test_edge("grp-e", "out", "n-out", "in"),
        ],
        node_groups: vec![
            group(
                "grp-s",
                vec!["n-m1".to_string(), "n-m2".to_string()],
                260.0,
                80.0,
            ),
            group("grp-e", Vec::new(), 580.0, 80.0),
        ],
    });
    customize(cfg.graph.as_mut().unwrap());
    let dir = adr0119_temp_dir(label);
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &cfg).unwrap();
    let window = cx.open_window(gpui::size(px(1280.0), px(1000.0)), |_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    (dir, window, vcx)
}

fn adr0235_set_view(
    window: &gpui::WindowHandle<crate::app::VoxidApp>,
    vcx: &mut gpui::VisualTestContext,
    zoom: f32,
    text_scale: f32,
    selected_group: Option<&str>,
) {
    window
        .update(vcx, |this, _, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| c.graph_zoom = zoom);
            this.layout_mut_for_test()
                .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = (0.0, 0.0));
            this.layout_mut_for_test()
                .edit_for_test(|c| c.ui_text_scale = text_scale);
            match selected_group {
                Some(group_id) => this.node_editor_mut_for_test().select_group(group_id),
                None => this.node_editor_mut_for_test().clear_selection(),
            }
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}

fn adr0235_bounds(vcx: &mut gpui::VisualTestContext, id: &str) -> gpui::Bounds<Pixels> {
    // `debug_bounds` wants a `'static` selector.
    vcx.debug_bounds(Box::leak(id.to_string().into_boxed_str()))
        .unwrap_or_else(|| panic!("missing debug_bounds for `{id}`"))
}

fn adr0235_overlap(a: gpui::Bounds<Pixels>, b: gpui::Bounds<Pixels>) -> (f32, f32) {
    (
        f32::from(a.right().min(b.right()) - a.left().max(b.left())),
        f32::from(a.bottom().min(b.bottom()) - a.top().max(b.top())),
    )
}

#[gpui::test]
fn adr0235_i1_i2_a1_group_ports_clear_header_and_cards(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0235-ports");
    for zoom in ADR0235_ZOOMS {
        for text_scale in ADR0235_TEXT_SCALES {
            for selected in [None, Some("grp-s"), Some("grp-e")] {
                adr0235_set_view(&window, &mut vcx, zoom, text_scale, selected);
                for (gid, members) in [("grp-s", &["n-m1", "n-m2"][..]), ("grp-e", &[][..])] {
                    let at = format!("{gid} zoom={zoom} text={text_scale} selected={selected:?}");
                    let frame = adr0235_bounds(&mut vcx, &format!("node-group-frame-{gid}"));
                    let ports = ["in", "out"]
                        .map(|p| adr0235_bounds(&mut vcx, &format!("port-group-{p}-{gid}")));
                    let buttons: Vec<_> = ["byp", "ungroup"]
                        .into_iter()
                        .filter_map(|b| {
                            vcx.debug_bounds(Box::leak(format!("group-{b}-{gid}").into_boxed_str()))
                        })
                        .collect();
                    let compact = zoom * text_scale < 0.75
                        || group_chrome_metrics(GraphView::new((0.0, 0.0), zoom, text_scale))
                            .port_h
                            < WCAG_TARGET_MIN_PX;
                    assert_eq!(buttons.len(), if compact { 0 } else { 2 }, "{at}");
                    assert_eq!(ports[0].top(), ports[1].top(), "{at}");
                    for port in ports {
                        for &button in &buttons {
                            let (w, h) = adr0235_overlap(port, button);
                            assert!(
                                w <= 0.0 || h <= 0.0,
                                "{at}: port {port:?} overlaps header button {button:?}"
                            );
                        }
                        for member in members {
                            let card = adr0235_bounds(&mut vcx, &format!("graph-node-{member}"));
                            let (w, h) = adr0235_overlap(port, card);
                            assert!(
                                w <= 1.0 || h <= 1.0,
                                "{at}: port {port:?} overlaps card {card:?}"
                            );
                        }
                    }
                    for inner in ports.into_iter().chain(buttons) {
                        assert!(
                            inner.left() >= frame.left()
                                && inner.right() <= frame.right()
                                && inner.top() >= frame.top()
                                && inner.bottom() <= frame.bottom(),
                            "{at}: {inner:?} leaves frame {frame:?}"
                        );
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn root_adr0274_a1_a3_canvas_repaints_downstream_edges_on_mic_toggle(
    cx: &mut gpui::TestAppContext,
) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0274-downstream");
    window
        .update(&mut vcx, |this, _, cx| {
            let graph = this.desired_config.graph.as_mut().unwrap();
            graph.nodes[0].device_id = Some("in-1".to_string());
            graph.nodes[3].kind = GraphNodeKind::Limiter;
            graph.nodes.push(test_node_with_kind(
                "n-m3",
                GraphNodeKind::GainPan,
                598.0,
                146.0,
            ));
            graph.node_groups[1].node_ids.push("n-m3".to_string());
            this.node_editor_mut_for_test().bump_graph_revision();
            cx.notify();
        })
        .unwrap();
    adr0235_set_view(&window, &mut vcx, 1.0, 1.0, None);
    for (enabled, selected, expected) in [
        (true, false, [(ACCENT_BLUE, 2.0); 3]),
        (
            false,
            true,
            [(TEXT_MUTED, 2.0), (TEXT_MUTED, 3.0), (TEXT_MUTED, 2.0)],
        ),
        (
            true,
            true,
            [(ACCENT_BLUE, 2.0), (ACCENT_AMBER, 3.0), (ACCENT_BLUE, 2.0)],
        ),
    ] {
        window
            .update(&mut vcx, |this, _, cx| {
                assert!(this.set_graph_node_enabled_with_undo("n-in", enabled));
                if selected {
                    let graph = this.desired_config.graph.as_ref().unwrap();
                    let edge = graph.edges[1].clone();
                    this.node_editor_mut_for_test()
                        .select_edge(edge.from, edge.to);
                }
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let painted = window
            .update(&mut vcx, |this, _, _| {
                this.node_editor().painted_edges_for_test().borrow().clone()
            })
            .unwrap();
        assert_eq!(painted, expected, "enabled={enabled}, selected={selected}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0235_i3_a1_group_edge_ends_at_port_center(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0235-edge-ends");
    for zoom in ADR0235_ZOOMS {
        for text_scale in ADR0235_TEXT_SCALES {
            for selected in [None, Some("grp-s"), Some("grp-e")] {
                adr0235_set_view(&window, &mut vcx, zoom, text_scale, selected);
                let origin = adr0235_bounds(&mut vcx, "node-editor-canvas").origin;
                let edges = window
                    .update(&mut vcx, |this, _, _| {
                        let cache = this.node_editor().last_render_cache_for_test();
                        cache.as_ref().expect("render cache").routed_edges.clone()
                    })
                    .unwrap();
                let ends = |from: &str, to: &str| {
                    let key = (
                        GraphPortRef {
                            node_id: from.to_string(),
                            port: "out".into(),
                        },
                        GraphPortRef {
                            node_id: to.to_string(),
                            port: "in".into(),
                        },
                    );
                    let segments = &edges[&key];
                    (segments[0].0, segments[segments.len() - 1].3)
                };
                for (port, (end_x, end_y)) in [
                    ("port-group-in-grp-s", ends("n-in", "grp-s").1),
                    ("port-group-out-grp-s", ends("grp-s", "grp-e").0),
                    ("port-group-in-grp-e", ends("grp-s", "grp-e").1),
                    ("port-group-out-grp-e", ends("grp-e", "n-out").0),
                ] {
                    let center = adr0235_bounds(&mut vcx, port).center();
                    let expected = point(origin.x + px(end_x), origin.y + px(end_y));
                    assert!(
                        (expected.x - center.x).abs() <= px(1.5)
                            && (expected.y - center.y).abs() <= px(1.5),
                        "{port} zoom={zoom} text={text_scale} selected={selected:?}, expected {expected:?}, actual {center:?}",
                    );
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0235_i3_i5_a1_text_scale_rebuilds_edges_without_moving_nodes(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0235-text-scale");
    adr0235_set_view(&window, &mut vcx, 1.0, 1.0, None);
    let snapshot = |vcx: &mut gpui::VisualTestContext| {
        window
            .update(vcx, |this, _, _| {
                let graph = this.desired_config.graph.clone().expect("graph");
                let bounds: Vec<_> = graph
                    .node_groups
                    .iter()
                    .map(|g| compute_group_bounds(g, &graph.nodes))
                    .collect();
                let cache = this.node_editor().last_render_cache_for_test();
                let edges = cache.as_ref().expect("render cache").routed_edges.clone();
                (
                    this.node_editor().cache_rebuild_count_for_test(),
                    edges,
                    graph,
                    bounds,
                )
            })
            .unwrap()
    };
    let before = snapshot(&mut vcx);
    // Rendering again with the same key reuses the cache.
    adr0235_set_view(&window, &mut vcx, 1.0, 1.0, None);
    assert_eq!(snapshot(&mut vcx).0, before.0);

    adr0235_set_view(&window, &mut vcx, 1.0, 2.0, None);
    let after = snapshot(&mut vcx);
    assert_eq!(after.0, before.0 + 1, "text scale must rebuild the cache");
    assert_ne!(after.1, before.1, "group edge ends must move");
    assert_eq!(after.2, before.2, "saved positions must not change");
    assert_eq!(after.3, before.3, "group bounds must not change");
    let _ = std::fs::remove_dir_all(&dir);
}

const ADR0239_ZOOMS: [f32; 5] = [0.5, 0.72, 0.93, 1.0, 2.0];
const ADR0239_TEXT_SCALES: [f32; 4] = [1.0, 1.3, 1.5, 2.0];

type Adr0239Window = gpui::WindowHandle<crate::app::VoxidApp>;

fn adr0239_group(id: &str, node_ids: &[&str], x: f32, y: f32) -> NodeGroupConfig {
    NodeGroupConfig {
        id: id.to_string(),
        name: format!("Group {id}"),
        node_ids: node_ids.iter().map(|id| id.to_string()).collect(),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
    }
}

/// Opens the node editor alone on `graph`, in a window with room for the canvas at every scale.
fn adr0239_setup(
    cx: &mut gpui::TestAppContext,
    label: &str,
    graph: AudioGraphConfig,
) -> (std::path::PathBuf, Adr0239Window, gpui::VisualTestContext) {
    let mut cfg = adr0119_test_app_config();
    cfg.graph = Some(graph);
    let dir = adr0119_temp_dir(label);
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &cfg).unwrap();
    let window = cx.open_window(gpui::size(px(1920.0), px(2000.0)), |_, cx| {
        crate::app::VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            dir.clone(),
        )
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    window
        .update(&mut vcx, |this, _, cx| {
            this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = true;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    (dir, window, vcx)
}

fn adr0239_set_view(
    window: &Adr0239Window,
    vcx: &mut gpui::VisualTestContext,
    pan: (f32, f32),
    zoom: f32,
    text_scale: f32,
) {
    window
        .update(vcx, |this, _, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = pan);
            this.layout_mut_for_test()
                .edit_for_test(|c| c.graph_zoom = zoom);
            this.layout_mut_for_test()
                .edit_for_test(|c| c.ui_text_scale = text_scale);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}

fn adr0239_graph(window: &Adr0239Window, vcx: &mut gpui::VisualTestContext) -> AudioGraphConfig {
    window
        .update(vcx, |this, _, _| this.current_graph_snapshot())
        .unwrap()
        .expect("graph")
}

/// Drawn rect of an element, relative to the canvas top left.
fn adr0239_rect(vcx: &mut gpui::VisualTestContext, id: &str) -> RectF32 {
    let origin = adr0235_bounds(vcx, "node-editor-canvas").origin;
    let b = adr0235_bounds(vcx, id);
    (
        f32::from(b.left() - origin.x),
        f32::from(b.top() - origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

fn adr0239_card_rect(vcx: &mut gpui::VisualTestContext, node_id: &str) -> RectF32 {
    adr0239_rect(vcx, &format!("graph-node-{node_id}"))
}

fn adr0239_frame_rect(vcx: &mut gpui::VisualTestContext, group_id: &str) -> RectF32 {
    adr0239_rect(vcx, &format!("node-group-frame-{group_id}"))
}

/// Drawn rects of every card and group frame, by id.
fn adr0239_all_rects(
    vcx: &mut gpui::VisualTestContext,
    graph: &AudioGraphConfig,
) -> BTreeMap<String, RectF32> {
    let mut rects = BTreeMap::new();
    for node in &graph.nodes {
        rects.insert(node.id.clone(), adr0239_card_rect(vcx, &node.id));
    }
    for group in &graph.node_groups {
        rects.insert(group.id.clone(), adr0239_frame_rect(vcx, &group.id));
    }
    rects
}

/// Every pair of endpoints except a group and its own members.
fn adr0239_pairs(graph: &AudioGraphConfig) -> Vec<(String, String)> {
    let ids: Vec<&String> = graph
        .nodes
        .iter()
        .map(|n| &n.id)
        .chain(graph.node_groups.iter().map(|g| &g.id))
        .collect();
    let owns = |gid: &String, nid: &String| {
        graph
            .node_groups
            .iter()
            .any(|g| &g.id == gid && g.node_ids.contains(nid))
    };
    let mut pairs = Vec::new();
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            if !owns(a, b) && !owns(b, a) {
                pairs.push(((*a).clone(), (*b).clone()));
            }
        }
    }
    pairs
}

/// Signed `(horizontal, vertical)` distance between two rects; negative where they overlap.
fn adr0239_gaps(a: RectF32, b: RectF32) -> (f32, f32) {
    (
        a.0.max(b.0) - (a.0 + a.2).min(b.0 + b.2),
        a.1.max(b.1) - (a.1 + a.3).min(b.1 + b.3),
    )
}

#[gpui::test]
fn adr0239_i1_a1_cards_are_drawn_at_view_scale(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0239-i1");
    let graph = adr0239_graph(&window, &mut vcx);
    let pan = (12.5, -7.25);
    let text_scales = ADR0239_TEXT_SCALES
        .map(|t| (t, t))
        .into_iter()
        // Out of range values fall back to the nearest valid scale.
        .chain([(0.5, 1.0), (3.0, 2.0), (f32::NAN, 1.0)]);
    for (text_scale, effective) in text_scales {
        for zoom in ADR0239_ZOOMS {
            adr0239_set_view(&window, &mut vcx, pan, zoom, text_scale);
            let at = format!("zoom={zoom} text={text_scale}");
            for node in &graph.nodes {
                let (x, y, w, _) = adr0239_card_rect(&mut vcx, &node.id);
                let expected = (
                    (node.position.x + pan.0) * zoom * effective,
                    (node.position.y + pan.1) * zoom * effective,
                    176.0 * zoom * effective,
                );
                assert!(
                    (x - expected.0).abs() <= 1.0
                        && (y - expected.1).abs() <= 1.0
                        && (w - expected.2).abs() <= 1.0,
                    "{at} {}: drawn {:?}, expected {expected:?}",
                    node.id,
                    (x, y, w)
                );
            }
            let (_, _, empty_w, _) = adr0239_frame_rect(&mut vcx, "grp-e");
            assert!(
                (empty_w - 260.0 * zoom * effective).abs() <= 1.0,
                "{at}: empty group is {empty_w} px wide"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);

    for (label, node_groups) in [
        ("adr0239-i1-none", Vec::new()),
        (
            "adr0239-i1-group",
            vec![adr0239_group("grp-only", &[], 40.0, 60.0)],
        ),
    ] {
        let (dir, window, mut vcx) = adr0239_setup(
            cx,
            label,
            AudioGraphConfig {
                nodes: Vec::new(),
                edges: Vec::new(),
                node_groups: node_groups.clone(),
            },
        );
        for zoom in ADR0239_ZOOMS {
            for text_scale in ADR0239_TEXT_SCALES {
                adr0239_set_view(&window, &mut vcx, (0.0, 0.0), zoom, text_scale);
                for group in &node_groups {
                    let (x, _, w, _) = adr0239_frame_rect(&mut vcx, &group.id);
                    let scale = zoom * text_scale;
                    assert!((x - 40.0 * scale).abs() <= 1.0, "{label}: x={x}");
                    assert!((w - 260.0 * scale).abs() <= 1.0, "{label}: w={w}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn adr0239_i2_a1_graph_view_round_trips() {
    let coords = [-10_000.0_f32, -123.456, 0.0, 0.1, 777.7, 10_000.0];
    for zoom in ADR0239_ZOOMS {
        for text_scale in ADR0239_TEXT_SCALES {
            for pan_x in coords {
                for pan_y in coords {
                    let view = GraphView::new((pan_x, pan_y), zoom, text_scale);
                    for x in coords {
                        for y in coords {
                            let back = view.point_to_world(view.point_to_canvas((x, y)));
                            assert!(
                                (back.0 - x).abs() <= 0.01 && (back.1 - y).abs() <= 0.01,
                                "{view:?}: ({x}, {y}) came back as {back:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    assert_eq!(GraphView::new((0.0, 0.0), 1.0, f32::NAN).scale(), 1.0);
    assert_eq!(GraphView::new((0.0, 0.0), 1.0, 0.5).scale(), 1.0);
    assert_eq!(GraphView::new((0.0, 0.0), 1.0, 3.0).scale(), 2.0);
}

#[gpui::test]
fn adr0239_i3_a1_text_scale_does_not_reduce_gaps(cx: &mut gpui::TestAppContext) {
    // `n-touch` is moved under `n-top` so that the two cards touch at each zoom.
    let mut graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-top", GraphNodeKind::Compressor, 20.0, 20.0),
            test_node_with_kind("n-touch", GraphNodeKind::Splitter, 20.0, 400.0),
            test_node_with_kind("n-side", GraphNodeKind::Mixer, 196.0, 20.0),
            test_node_with_kind("n-m1", GraphNodeKind::Limiter, 0.0, 0.0),
            test_node_with_kind("n-m2", GraphNodeKind::GainPan, 0.0, 0.0),
            test_node_with_kind("n-above", GraphNodeKind::VoiceIsolation, 440.0, 20.0),
        ],
        edges: Vec::new(),
        node_groups: vec![
            adr0239_group("grp-s", &["n-m1", "n-m2"], 420.0, 200.0),
            adr0239_group("grp-e", &[], 420.0, 460.0),
        ],
    };
    layout_group_members(&graph.node_groups[0], &mut graph.nodes);
    let (dir, window, mut vcx) = adr0239_setup(cx, "adr0239-i3", graph.clone());
    let pairs = adr0239_pairs(&graph);
    for zoom in ADR0239_ZOOMS {
        adr0239_set_view(&window, &mut vcx, (0.0, 0.0), zoom, 1.0);
        let top_h = adr0239_card_rect(&mut vcx, "n-top").3;
        graph.nodes[1].position.y = 20.0 + top_h / zoom;
        window
            .update(&mut vcx, |this, _, cx| {
                this.node_editor_mut_for_test()
                    .show_preview_graph_for_test(graph.clone());
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let base = adr0239_all_rects(&mut vcx, &graph);
        let touching = adr0239_gaps(base["n-top"], base["n-touch"]).1;
        assert!(touching.abs() <= 1.0, "zoom={zoom}: gap is {touching}");

        for text_scale in ADR0239_TEXT_SCALES {
            adr0239_set_view(&window, &mut vcx, (0.0, 0.0), zoom, text_scale);
            let rects = adr0239_all_rects(&mut vcx, &graph);
            let at = format!("zoom={zoom} text={text_scale}");
            let gap = adr0239_gaps(rects["n-top"], rects["n-touch"]).1;
            assert!(gap >= -5.0, "{at}: touching cards now overlap by {gap}");
            for (a, b) in &pairs {
                let before = adr0239_gaps(base[a], base[b]);
                let after = adr0239_gaps(rects[a], rects[b]);
                for (axis, before, after) in [("x", before.0, after.0), ("y", before.1, after.1)] {
                    if before >= 0.0 {
                        assert!(
                            after >= text_scale * before - 5.0,
                            "{at} {a}/{b}: {axis} gap went from {before} to {after}"
                        );
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every node kind, outside groups and (where the kind allows it) inside one.
fn adr0239_all_kinds_graph() -> AudioGraphConfig {
    let kinds: Vec<GraphNodeKind> = [GraphNodeKind::Input, GraphNodeKind::Output]
        .into_iter()
        .chain(GraphNodeKind::intermediate_kinds().iter().copied())
        .collect();
    assert_eq!(kinds.len(), 16, "cover the new node kind here");
    let mut graph = AudioGraphConfig {
        nodes: Vec::new(),
        edges: Vec::new(),
        node_groups: vec![
            adr0239_group("grp-in", &[], 0.0, 900.0),
            adr0239_group("grp-out", &[], 0.0, 900.0),
            adr0239_group("grp-series", &[], 0.0, 900.0),
            adr0239_group("grp-empty", &[], 0.0, 2000.0),
        ],
    };
    for (i, kind) in kinds.into_iter().enumerate() {
        let slug = kind_slug(kind);
        let y = i as f32;
        let mut nodes = vec![format!("free-{slug}")];
        let (ins, outs) = kind.ports();
        let group = match kind {
            GraphNodeKind::Input => Some(0),
            GraphNodeKind::Output => Some(1),
            _ => (ins.len() == 1 && outs.len() == 1).then_some(2),
        };
        if let Some(group) = group {
            // Two members, so that endpoint groups stack cards as well.
            for n in 1..=2 {
                let id = format!("member-{slug}-{n}");
                graph.node_groups[group].node_ids.push(id.clone());
                nodes.push(id);
            }
        }
        for id in nodes {
            graph.nodes.push(test_node_with_kind(&id, kind, 0.0, y));
        }
    }
    graph
}

#[gpui::test]
fn adr0239_i4_a1_aligned_cards_do_not_overlap(cx: &mut gpui::TestAppContext) {
    let mut graph = adr0239_all_kinds_graph();
    assert!(apply_auto_align_layout(&mut graph));
    let (dir, window, mut vcx) = adr0239_setup(cx, "adr0239-i4", graph.clone());
    assert_eq!(
        adr0239_graph(&window, &mut vcx).nodes.len(),
        graph.nodes.len()
    );
    let pairs = adr0239_pairs(&graph);
    let mut views = 0;
    for zoom in ADR0239_ZOOMS {
        for text_scale in ADR0239_TEXT_SCALES {
            if zoom * text_scale < 0.72 {
                continue;
            }
            views += 1;
            adr0239_set_view(&window, &mut vcx, (0.0, 0.0), zoom, text_scale);
            let rects = adr0239_all_rects(&mut vcx, &graph);
            let at = format!("zoom={zoom} text={text_scale}");
            for (a, b) in &pairs {
                let (gap_x, gap_y) = adr0239_gaps(rects[a], rects[b]);
                assert!(
                    gap_x >= -1.0 || gap_y >= -1.0,
                    "{at}: {a} {:?} overlaps {b} {:?}",
                    rects[a],
                    rects[b]
                );
            }
            for group in &graph.node_groups {
                let (_, gy, _, gh) = rects[&group.id];
                for member in &group.node_ids {
                    let (_, y, _, h) = rects[member];
                    assert!(
                        y + h <= gy + gh + 1.0,
                        "{at}: {member} ends at {}, its frame at {}",
                        y + h,
                        gy + gh
                    );
                }
            }
        }
    }
    assert_eq!(views, 18);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0239_i5_a1_title_width_scales_with_text(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0239-i5");
    for zoom in ADR0239_ZOOMS {
        // `n-in` is outside a group and `n-m1` is inside.
        for node_id in ["n-in", "n-m1"] {
            let mut width = |text_scale| {
                adr0239_set_view(&window, &mut vcx, (0.0, 0.0), zoom, text_scale);
                let title = adr0239_rect(&mut vcx, &format!("card-title-{node_id}"));
                let frame = adr0239_rect(&mut vcx, &format!("graph-node-{node_id}"));
                assert!(title.2 > 0.0 && title.0 + title.2 <= frame.0 + frame.2 + 1.0);
                let control = Box::leak(format!("card-en-{node_id}").into_boxed_str());
                (title.2, vcx.debug_bounds(control).is_none())
            };
            let (base, base_compact) = width(1.0);
            for text_scale in ADR0239_TEXT_SCALES {
                let (scaled, compact) = width(text_scale);
                // At the presentation boundary the regular controls take title space.
                if compact == base_compact {
                    assert!(
                        scaled >= text_scale * base - 2.0,
                        "zoom={zoom} text={text_scale} {node_id}: title width went from {base} to {scaled}"
                    );
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0239_i6_a1_text_scale_one_keeps_geometry(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0239-i6");
    let graph = adr0239_graph(&window, &mut vcx);
    let pan = (12.5_f32, -7.25_f32);
    for zoom in ADR0239_ZOOMS {
        let view = GraphView::new(pan, zoom, 1.0);
        assert_eq!(view.scale().to_bits(), zoom.to_bits());
        adr0239_set_view(&window, &mut vcx, pan, zoom, 1.0);
        let (rects, edges) = window
            .update(&mut vcx, |this, _, _| {
                let cache = this.node_editor().last_render_cache_for_test();
                let cache = cache.expect("render cache");
                (cache.endpoint_rects.clone(), cache.routed_edges.clone())
            })
            .unwrap();
        for node in &graph.nodes {
            let (x, y, w) = rects[&node.id];
            assert_eq!(
                (x, y),
                (
                    (node.position.x + pan.0) * zoom,
                    (node.position.y + pan.1) * zoom
                )
            );
            assert_eq!(w, NODE_WIDTH * zoom);
        }
        assert_eq!(edges.len(), graph.edges.len());
        let origin = adr0235_bounds(&mut vcx, "node-editor-canvas").origin;
        for edge in &graph.edges {
            let segments = &edges[&(edge.from.clone(), edge.to.clone())];
            for (side, port, endpoint) in [
                ("out", &edge.from, segments[0].0),
                ("in", &edge.to, segments.last().unwrap().3),
            ] {
                let id = if graph.node_groups.iter().any(|g| g.id == port.node_id) {
                    format!("port-group-{side}-{}", port.node_id)
                } else {
                    format!("port-{side}-{}-{}", port.node_id, port.port)
                };
                let center = adr0235_bounds(&mut vcx, &id).center();
                assert!((center.x - origin.x - px(endpoint.0)).abs() <= px(1.0));
                assert!((center.y - origin.y - px(endpoint.1)).abs() <= px(1.0));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0239_i7_a1_text_scale_changes_only_its_own_setting(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0235_setup(cx, "adr0239-i7");
    adr0239_set_view(&window, &mut vcx, (31.5, -12.25), 1.3, 1.0);
    let base = window
        .update(&mut vcx, |this, _, _| {
            this.persist_ui_layout();
            this.desired_config.clone()
        })
        .unwrap();
    assert_eq!(base.ui_layout.graph_zoom, 1.3);
    for text_scale in [1.0, 2.0, 1.0] {
        window
            .update(&mut vcx, |this, _, cx| {
                this.set_ui_text_scale(text_scale);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        window
            .update(&mut vcx, |this, _, _| {
                let mut expected = base.clone();
                expected.ui_layout.ui_text_scale = text_scale;
                assert_eq!(this.desired_config, expected, "text={text_scale}");
                let saved = this.bridge.as_ref().expect("bridge").config();
                assert_eq!(saved, &expected, "text={text_scale}");
                assert_eq!(this.layout().graph_zoom(), 1.3);
                assert_eq!(this.layout().graph_pan(), (31.5, -12.25));
            })
            .unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two free cards and an empty group, with nothing covering the canvas.
fn adr0239_pointer_setup(
    cx: &mut gpui::TestAppContext,
    label: &str,
) -> (std::path::PathBuf, Adr0239Window, gpui::VisualTestContext) {
    let graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-in", GraphNodeKind::Input, 20.0, 120.0),
            test_node_with_kind("n-out", GraphNodeKind::Output, 900.0, 120.0),
        ],
        edges: Vec::new(),
        node_groups: vec![adr0239_group("grp-e", &[], 580.0, 80.0)],
    };
    let (dir, window, mut vcx) = adr0239_setup(cx, label, graph);
    let overlay = window
        .update(&mut vcx, |this, _, _| this.active_overlay_kind())
        .unwrap();
    assert_eq!(overlay, crate::app::OverlayKind::None);
    (dir, window, vcx)
}

#[gpui::test]
fn adr0239_i8_a1_wheel_zoom_keeps_world_point_under_cursor(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0239-i8");
    for text_scale in [1.0_f32, 2.0] {
        for (zoom, delta_y, changes) in [
            (0.5, 40.0, true),
            (0.5, -40.0, false),
            (0.52, -40.0, true),
            (0.93, 40.0, true),
            (1.0, -40.0, true),
            (1.95, 40.0, true),
            (2.0, 40.0, false),
            (2.0, -40.0, true),
        ] {
            let pan = (33.0, -21.0);
            adr0239_set_view(&window, &mut vcx, pan, zoom, text_scale);
            let canvas = adr0235_bounds(&mut vcx, "node-editor-canvas");
            let origin = canvas.origin;
            let cursor = (
                f32::from(canvas.size.width) * 0.6,
                f32::from(canvas.size.height) * 0.7,
            );
            vcx.simulate_event(gpui::ScrollEvent {
                position: point(origin.x + px(cursor.0), origin.y + px(cursor.1)),
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(delta_y))),
                modifiers: gpui::Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            vcx.run_until_parked();
            let (new_zoom, new_pan) = window
                .update(&mut vcx, |this, _, _| {
                    (this.layout().graph_zoom(), this.layout().graph_pan())
                })
                .unwrap();
            let at = format!("zoom={zoom} delta={delta_y} text={text_scale}");
            assert!(
                (0.5..=2.0).contains(&new_zoom),
                "{at}: {new_zoom} in {canvas:?}"
            );
            if !changes {
                assert_eq!((new_zoom, new_pan), (zoom, pan), "{at}");
                continue;
            }
            assert_eq!(
                new_zoom > zoom,
                delta_y > 0.0,
                "{at}: {new_zoom} in {canvas:?}"
            );
            let world = |zoom: f32, pan: (f32, f32)| {
                (
                    cursor.0 / (zoom * text_scale) - pan.0,
                    cursor.1 / (zoom * text_scale) - pan.1,
                )
            };
            let (before, after) = (world(zoom, pan), world(new_zoom, new_pan));
            assert!(
                (before.0 - after.0).abs() <= 0.01 && (before.1 - after.1).abs() <= 0.01,
                "{at}: world point moved from {before:?} to {after:?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0239_i9_a1_drag_follows_pointer(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0239-i9");
    let text_scale = 2.0_f32;
    let left = MouseButton::Left;
    for zoom in ADR0239_ZOOMS {
        let scale = zoom * text_scale;
        for selector in ["graph-node-n-out", "node-group-frame-grp-e"] {
            let at = format!("zoom={zoom} {selector}");
            let world = if selector == "graph-node-n-out" {
                (900.0, 120.0)
            } else {
                (580.0, 80.0)
            };
            // Bring the target to the top left, clear of the panels.
            let pan = (40.0 / scale - world.0, 60.0 / scale - world.1);
            adr0239_set_view(&window, &mut vcx, pan, zoom, text_scale);
            let bounds = adr0235_bounds(&mut vcx, selector);
            let canvas = adr0235_bounds(&mut vcx, "node-editor-canvas");
            // The top left corner is header padding, without controls.
            let mut pos = point(bounds.left() + px(3.0), bounds.top() + px(3.0));
            vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
            vcx.simulate_mouse_down(pos, left, gpui::Modifiers::default());
            let raw = |vcx: &mut gpui::VisualTestContext| {
                window
                    .update(vcx, |this, _, _| {
                        this.node_editor().unsnapped_position_for_test()
                    })
                    .unwrap()
                    .unwrap_or_else(|| panic!("{at}: not dragging {bounds:?} in {canvas:?}"))
            };
            let start = raw(&mut vcx);
            assert_eq!((start.x, start.y), world, "{at}");
            let mut moved = (0.0, 0.0);
            for step in [(30.0, 18.0), (47.0, 25.0), (-12.0, 9.0)] {
                moved = (moved.0 + step.0, moved.1 + step.1);
                pos = point(pos.x + px(step.0), pos.y + px(step.1));
                vcx.simulate_mouse_move(pos, left, gpui::Modifiers::default());
                let now = raw(&mut vcx);
                let drawn = ((now.x - start.x) * scale, (now.y - start.y) * scale);
                assert!(
                    (drawn.0 - moved.0).abs() <= 0.01 && (drawn.1 - moved.1).abs() <= 0.01,
                    "{at}: pointer moved {moved:?}, endpoint moved {drawn:?}"
                );
            }
            window
                .update(&mut vcx, |this, _, cx| {
                    this.node_editor_mut_for_test().finish_endpoint_drag();
                    this.drag_start_config_snapshot = None;
                    this.bump_graph_revision();
                    cx.notify();
                })
                .unwrap();
            vcx.simulate_mouse_up(pos, left, gpui::Modifiers::default());
        }

        // A sidebar drop lands under the pointer.
        let pan = (15.0, -20.0);
        adr0239_set_view(&window, &mut vcx, pan, zoom, text_scale);
        let origin = adr0235_bounds(&mut vcx, "node-editor-canvas").origin;
        let pos = point(origin.x + px(400.0), origin.y + px(300.0));
        vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
        let drop = window
            .update(&mut vcx, |this, window, _| {
                this.canvas_drop_position(window)
            })
            .unwrap();
        assert!(
            (drop.x - (400.0 / scale - pan.0)).abs() <= 0.01
                && (drop.y - (300.0 / scale - pan.1)).abs() <= 0.01,
            "zoom={zoom}: dropped at {drop:?}"
        );

        // The marquee selects what is drawn under it: here the right end of the `n-in` card.
        adr0239_set_view(&window, &mut vcx, (0.0, 0.0), zoom, text_scale);
        let (x, y, w, _) = adr0239_card_rect(&mut vcx, "n-in");
        for (from_x, selected) in [(x + w - 4.0, true), (x + w + 4.0, false)] {
            window
                .update(&mut vcx, |this, _, cx| {
                    this.clear_graph_selection();
                    this.node_editor_mut_for_test()
                        .start_marquee((from_x, y + 4.0));
                    this.node_editor_mut_for_test()
                        .drag_marquee_to((from_x + 2.0, y + 8.0));
                    this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
                    assert_eq!(
                        this.node_editor().selected_nodes().contains("n-in"),
                        selected,
                        "zoom={zoom}: marquee from {from_x}, card ends at {}",
                        x + w
                    );
                    this.clear_graph_selection();
                })
                .unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Replaces comments, strings and character literals with spaces.
fn adr0239_blank_text(source: &str) -> Vec<char> {
    let mut out: Vec<char> = source.chars().collect();
    let mut i = 0;
    while i < out.len() {
        let start = i;
        let next = out.get(i + 1).copied();
        match out[i] {
            '/' if next == Some('/') => {
                while i < out.len() && out[i] != '\n' {
                    i += 1;
                }
            }
            '"' => {
                i += 1;
                while i < out.len() && out[i] != '"' {
                    i += if out[i] == '\\' { 2 } else { 1 };
                }
                i += 1;
            }
            '\'' if next == Some('\\') || out.get(i + 2) == Some(&'\'') => {
                i += 2;
                while i < out.len() && out[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            _ => {
                i += 1;
                continue;
            }
        }
        let end = i.min(out.len());
        out[start..end].fill(' ');
    }
    out
}

/// Splits code into identifiers, numbers and operators.
fn adr0239_tokens(code: &[char]) -> Vec<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut tokens: Vec<String> = Vec::new();
    let mut i = 0;
    while i < code.len() {
        let start = i;
        if code[i].is_whitespace() {
            i += 1;
            continue;
        }
        if word(code[i]) {
            let is_field = tokens.last().is_some_and(|t| t == ".");
            while i < code.len()
                && (word(code[i])
                    || (code[start].is_ascii_digit()
                        && !is_field
                        && code[i] == '.'
                        && code.get(i + 1).is_some_and(char::is_ascii_digit)))
            {
                i += 1;
            }
        } else {
            let pair: String = code[i..code.len().min(i + 2)].iter().collect();
            let paired = ["::", "->", "=>", "*=", "/=", "+=", "-=", "&&", "||", ".."];
            i += if paired.contains(&pair.as_str()) {
                2
            } else {
                1
            };
        }
        tokens.push(code[start..i].iter().collect());
    }
    tokens
}

/// Index of the bracket that pairs with the one at `at`, searching by `step`.
fn adr0239_pair(tokens: &[String], at: usize, step: isize) -> usize {
    let mut depth = 0_i32;
    let mut i = at;
    loop {
        match tokens[i].as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return i;
        }
        i = i.checked_add_signed(step).expect("balanced brackets");
    }
}

/// Finds arithmetic that converts coordinates outside `impl GraphView`: a product or a quotient
/// with a zoom or a pan, and a sum or a difference with a pan. The arguments of a call do not
/// count as operands.
fn adr0239_conversions(source: &str) -> Vec<String> {
    let mut tokens = adr0239_tokens(&adr0239_blank_text(source));
    if let Some(start) = tokens
        .windows(3)
        .position(|w| w[0] == "impl" && w[1] == "GraphView" && w[2] == "{")
    {
        let end = adr0239_pair(&tokens, start + 2, 1);
        tokens.drain(start..=end);
    }
    let keywords = [
        "as", "else", "if", "in", "let", "match", "mut", "return", "while",
    ];
    let is_word = |t: &String| {
        t.starts_with(|c: char| c.is_alphanumeric() || c == '_') && !keywords.contains(&t.as_str())
    };
    let at = |i: usize| tokens.get(i).map_or("", String::as_str);

    // An operand is a method chain. Returns its first and last token and the names it uses.
    let left_operand = |last: usize| -> (usize, Vec<String>) {
        let mut names = Vec::new();
        let mut i = last;
        loop {
            while at(i) == "?" {
                i -= 1;
            }
            if at(i) == ")" || at(i) == "]" {
                let open = adr0239_pair(&tokens, i, -1);
                if open > 0 && is_word(&tokens[open - 1]) {
                    i = open - 1;
                } else {
                    names.extend_from_slice(&tokens[open..i]);
                    return (open, names);
                }
            }
            names.push(tokens[i].clone());
            if i < 2 || ![".", "::", "as"].contains(&at(i - 1)) {
                return (i, names);
            }
            i -= 2;
        }
    };
    let right_operand = |first: usize| -> (usize, Vec<String>) {
        let mut names = Vec::new();
        let mut i = first;
        while ["-", "*", "&", "!"].contains(&at(i)) {
            i += 1;
        }
        if at(i) == "(" {
            let close = adr0239_pair(&tokens, i, 1);
            names.extend_from_slice(&tokens[i..close]);
            i = close;
        } else {
            names.push(at(i).to_string());
        }
        loop {
            match at(i + 1) {
                "(" | "[" => i = adr0239_pair(&tokens, i + 1, 1),
                "?" => i += 1,
                "." | "::" | "as" => {
                    names.push(at(i + 2).to_string());
                    i += 2;
                }
                _ => return (i, names),
            }
        }
    };

    let mut found = Vec::new();
    for i in 1..tokens.len() {
        let op = at(i);
        let factors: &[&str] = match op {
            "*" | "/" | "*=" | "/=" => &["zoom", "pan"],
            "+" | "-" | "+=" | "-=" => &["pan"],
            _ => continue,
        };
        let binary = is_word(&tokens[i - 1]) || [")", "]", "?"].contains(&at(i - 1));
        if !binary {
            continue;
        }
        let (start, mut names) = left_operand(i - 1);
        let (end, right_names) = right_operand(i + 1);
        names.extend(right_names);
        // `old_zoom` and `graph_pan` count, `CANVAS_ZOOM` and `pane` do not.
        if names
            .iter()
            .any(|name| name.split('_').any(|part| factors.contains(&part)))
        {
            found.push(tokens[start..=end].concat());
        }
    }
    found
}

#[test]
fn adr0239_i10_a1_only_graph_view_converts_coordinates() {
    // The scanner itself.
    for (source, expected) in [
        (
            "let x = (node.x + pan.0) * zoom;",
            &["node.x+pan.0", "(node.x+pan.0)*zoom"][..],
        ),
        (
            "let x = (mx - ox) / self.graph_zoom.max(0.1) - self.graph_pan.0;",
            &[
                "(mx-ox)/self.graph_zoom.max(0.1)",
                "self.graph_zoom.max(0.1)-self.graph_pan.0",
            ],
        ),
        ("w * view.zoom()", &["w*view.zoom()"]),
        ("x *= zoom as f32;", &["x*=zoomasf32"]),
        ("f(a)? / -(b * zoom)", &["f(a)?/-(b*zoom)", "b*zoom"]),
        ("view.pan().0 + x", &["view.pan().0+x"]),
        (
            "impl GraphView { fn f() { x * zoom } } fn g() { y * zoom }",
            &["y*zoom"],
        ),
        ("// x * zoom\nlet s = \"x * zoom\"; let c = '*';", &[]),
        ("fn f<'a>(x: &'a f32, zoom: &'a f32) -> f32 { *x }", &[]),
        ("w * view.scale() + layout(zoom) * 2.0", &[]),
        ("this.graph_zoom - 0.1; pane + 1.0; ZOOM_MAX * x", &[]),
        ("match zoom { x => *x, _ => -pan }", &[]),
    ] {
        assert_eq!(adr0239_conversions(source), expected, "{source}");
    }

    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // `LayoutState` holds the pan and the zoom (root ADR 0240).
    let layout_state = std::fs::read_to_string(src.join("app/layout_state.rs")).unwrap();
    let mut found: Vec<String> = adr0239_conversions(&layout_state)
        .iter()
        .map(|conversion| format!("app/layout_state.rs: {conversion}"))
        .collect();
    for dir in ["app/views/node_editor", "features/node_editor"] {
        for entry in std::fs::read_dir(src.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            assert!(path.is_file(), "scan subdirectories too: {path:?}");
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name == "tests.rs" {
                continue;
            }
            for conversion in adr0239_conversions(&std::fs::read_to_string(&path).unwrap()) {
                found.push(format!("{dir}/{name}: {conversion}"));
            }
        }
    }
    found.sort();
    let allowed = [
        // `drag_graph` adds a converted distance to the pan, and `step_graph_pan` a world distance.
        "app/layout_state.rs: self.graph_pan.0+=dx",
        "app/layout_state.rs: self.graph_pan.0+dx",
        "app/layout_state.rs: self.graph_pan.1+=dy",
        "app/layout_state.rs: self.graph_pan.1+dy",
        // Padding above the group state badge.
        "app/views/node_editor/render.rs: 2.0*zoom",
        // The wheel zoom step.
        "app/views/node_editor/render.rs: old_zoom*factor",
    ];
    assert_eq!(found, allowed);
}

// ---------------------------------------------------------------------------
// root ADR 0240: behavior that moving the node editor state must keep
// ---------------------------------------------------------------------------

/// Window position at a distance from the top left of a drawn element.
fn adr0240_at(
    vcx: &mut gpui::VisualTestContext,
    selector: &'static str,
    offset: (f32, f32),
) -> gpui::Point<gpui::Pixels> {
    let origin = adr0235_bounds(vcx, selector).origin;
    point(origin.x + px(offset.0), origin.y + px(offset.1))
}

fn adr0240_click(
    vcx: &mut gpui::VisualTestContext,
    pos: gpui::Point<gpui::Pixels>,
    modifiers: gpui::Modifiers,
) {
    vcx.simulate_mouse_move(pos, None, modifiers);
    vcx.simulate_mouse_down(pos, MouseButton::Left, modifiers);
    vcx.simulate_mouse_up(pos, MouseButton::Left, modifiers);
    vcx.run_until_parked();
}

/// Inspected node or edge (`node:port>node:port`), selected nodes, and selected group.
type Adr0240Selection = (Option<String>, Vec<String>, Option<String>);

fn adr0240_selection(
    window: &Adr0239Window,
    vcx: &mut gpui::VisualTestContext,
) -> Adr0240Selection {
    window
        .update(vcx, |this, _, _| {
            (
                match this.node_editor().selection() {
                    GraphSelection::Edge { from, to } => Some(format!(
                        "{}:{}>{}:{}",
                        from.node_id, from.port, to.node_id, to.port
                    )),
                    _ => this.node_editor().inspected_node().map(str::to_string),
                },
                this.node_editor()
                    .selected_nodes()
                    .iter()
                    .cloned()
                    .collect(),
                this.node_editor().selected_group().map(str::to_string),
            )
        })
        .unwrap()
}

fn adr0240_expected(node: Option<&str>, nodes: &[&str], group: Option<&str>) -> Adr0240Selection {
    (
        node.map(str::to_string),
        nodes.iter().map(ToString::to_string).collect(),
        group.map(str::to_string),
    )
}

#[gpui::test]
fn adr0240_node_drag_shows_guides_until_release(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0240-guides");
    let none = gpui::Modifiers::default();
    let start = adr0240_at(&mut vcx, "graph-node-n-in", (3.0, 3.0));
    vcx.simulate_mouse_move(start, None, none);
    vcx.simulate_mouse_down(start, MouseButton::Left, none);
    let end = point(start.x + px(101.0), start.y + px(2.0));
    vcx.simulate_mouse_move(end, MouseButton::Left, none);
    window
        .update(&mut vcx, |this, _, _| {
            assert!(this.is_dragging_endpoint());
            assert_eq!(this.node_editor().snap_guides(), (None, Some(120.0)));
            let preview = this.node_editor().preview_graph().expect("preview");
            // 121 snaps to the grid, and 122 to the other card.
            assert_eq!(
                preview.nodes[0].position,
                NodePosition { x: 128.0, y: 120.0 }
            );
        })
        .unwrap();
    vcx.simulate_mouse_up(end, MouseButton::Left, none);
    window
        .update(&mut vcx, |this, _, _| {
            assert!(!this.is_dragging_endpoint());
            assert_eq!(this.node_editor().snap_guides(), (None, None));
            assert!(this.node_editor().preview_graph().is_none());
            assert_eq!(this.undo_stack.len(), 1);
            let graph = this.current_graph_snapshot().expect("graph");
            assert_eq!(graph.nodes[0].position, NodePosition { x: 128.0, y: 120.0 });
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_clicks_select_nodes_and_groups(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0240-clicks");
    let none = gpui::Modifiers::default();
    let shift = gpui::Modifiers::shift();
    let n_in = adr0240_at(&mut vcx, "graph-node-n-in", (3.0, 3.0));
    let n_out = adr0240_at(&mut vcx, "graph-node-n-out", (3.0, 3.0));
    let group = adr0240_at(&mut vcx, "node-group-frame-grp-e", (3.0, 3.0));
    let steps = [
        (n_in, none, adr0240_expected(Some("n-in"), &["n-in"], None)),
        (
            n_out,
            shift,
            adr0240_expected(Some("n-out"), &["n-in", "n-out"], None),
        ),
        // Taking a node away leaves the inspector on one that stays selected.
        (
            n_out,
            shift,
            adr0240_expected(Some("n-in"), &["n-in"], None),
        ),
        (n_in, shift, adr0240_expected(None, &[], None)),
        (group, none, adr0240_expected(None, &[], Some("grp-e"))),
        (
            n_out,
            shift,
            adr0240_expected(Some("n-out"), &["n-out"], None),
        ),
        (group, none, adr0240_expected(None, &[], Some("grp-e"))),
        (n_in, none, adr0240_expected(Some("n-in"), &["n-in"], None)),
    ];
    for (step, (pos, modifiers, expected)) in steps.into_iter().enumerate() {
        adr0240_click(&mut vcx, pos, modifiers);
        assert_eq!(
            adr0240_selection(&window, &mut vcx),
            expected,
            "step {step}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_canvas_drags_pan_or_select(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0240-canvas");
    let none = gpui::Modifiers::default();
    let shift = gpui::Modifiers::shift();
    let drag = |vcx: &mut gpui::VisualTestContext, from, to, button, modifiers| {
        vcx.simulate_mouse_move(from, None, modifiers);
        vcx.simulate_mouse_down(from, button, modifiers);
        vcx.simulate_mouse_move(to, button, modifiers);
        vcx.simulate_mouse_up(to, button, modifiers);
        vcx.run_until_parked();
    };
    let pans = |vcx: &mut gpui::VisualTestContext| {
        window
            .update(vcx, |this, _, _| {
                assert!(!this.is_panning_canvas());
                let saved = &this.desired_config.ui_layout;
                (
                    this.layout().graph_pan(),
                    (saved.graph_pan_x, saved.graph_pan_y),
                )
            })
            .unwrap()
    };
    let (start_pan, start_saved) = pans(&mut vcx);

    // Shift and drag: every node that the frame touches, without moving the canvas.
    let canvas = adr0235_bounds(&mut vcx, "node-editor-canvas");
    let card = adr0235_bounds(&mut vcx, "graph-node-n-out");
    let below = point(canvas.left() + px(5.0), card.bottom() + px(200.0));
    let above = point(card.left() + px(10.0), card.bottom() - px(5.0));
    drag(&mut vcx, below, above, MouseButton::Left, shift);
    let both = adr0240_expected(None, &["n-in", "n-out"], None);
    assert_eq!(adr0240_selection(&window, &mut vcx), both);
    assert_eq!(pans(&mut vcx), (start_pan, start_saved));

    // Dragging the empty canvas moves it, keeps the selection, and saves the position.
    let moved_to = point(below.x + px(40.0), below.y - px(30.0));
    drag(&mut vcx, below, moved_to, MouseButton::Left, none);
    let left_pan = (start_pan.0 + 40.0, start_pan.1 - 30.0);
    assert_eq!(pans(&mut vcx), (left_pan, left_pan));
    assert_eq!(adr0240_selection(&window, &mut vcx), both);

    // The middle button moves it too, and does not save the position.
    drag(&mut vcx, below, moved_to, MouseButton::Middle, none);
    let middle_pan = (left_pan.0 + 40.0, left_pan.1 - 30.0);
    assert_eq!(pans(&mut vcx), (middle_pan, left_pan));
    adr0240_click(&mut vcx, below, none);
    assert_eq!(
        adr0240_selection(&window, &mut vcx),
        adr0240_expected(None, &[], None)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_node_numbers_advance_with_new_nodes(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0240-numbers");
    window
        .update(&mut vcx, |this, _, _| {
            let last_id = |this: &crate::app::VoxidApp| {
                let graph = this.current_graph_snapshot().expect("graph");
                graph.nodes.last().expect("node").id.clone()
            };
            this.add_intermediate_node(GraphNodeKind::GainPan);
            let first = last_id(this);
            let (stem, number) = first.rsplit_once('-').expect("numbered id");
            assert_eq!(number, "1");

            // An edge that does not exist takes no number.
            let port = |node_id: &str, port: &str| GraphPortRef {
                node_id: node_id.to_string(),
                port: port.to_string(),
            };
            let (from, to) = (port("n-in", "out"), port("n-out", "in"));
            assert!(!this.insert_node_on_edge(&from, &to, GraphNodeKind::GainPan));
            assert!(this.last_error.take().is_some());

            this.node_editor_mut_for_test().start_wire(from.clone());
            this.complete_wire_to(to.clone());
            assert!(this.node_editor().pending_wire().is_none());
            assert_eq!(
                *this.node_editor().selection(),
                GraphSelection::Edge {
                    from: from.clone(),
                    to: to.clone()
                }
            );
            assert!(this.insert_node_on_edge(&from, &to, GraphNodeKind::GainPan));
            assert_eq!(last_id(this), format!("{stem}-2"));
            // A group takes a number for its position.
            assert!(this.add_empty_group());
            this.add_intermediate_node(GraphNodeKind::GainPan);
            assert_eq!(last_id(this), format!("{stem}-4"));
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_group_that_cannot_be_removed_stays_selected(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0240-ungroup");
    window
        .update(&mut vcx, |this, _, _| {
            for (group_id, left) in [("missing", Some("missing")), ("grp-e", None)] {
                this.select_graph_group_on_left_click(group_id);
                this.delete_selected_graph_target();
                assert_eq!(this.node_editor().selected_group(), left);
                assert_eq!(this.last_error.take().is_some(), left.is_some());
            }
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_binaural_drags_follow_the_pressed_button(cx: &mut gpui::TestAppContext) {
    let graph = AudioGraphConfig {
        nodes: vec![test_node_with_kind(
            "n-bin",
            GraphNodeKind::BinauralPanner,
            20.0,
            1200.0,
        )],
        edges: Vec::new(),
        node_groups: Vec::new(),
    };
    let (dir, window, mut vcx) = adr0239_setup(cx, "adr0240-binaural", graph);
    window
        .update(&mut vcx, |this, _, cx| {
            this.select_graph_node_on_left_click("n-bin", false);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let none = gpui::Modifiers::default();
    let mut undo = 0;
    for (selector, key) in [
        ("inline-bin-spatial-pad", "azimuth_deg"),
        ("inline-bin-elev-bar", "elevation_deg"),
    ] {
        let value = |vcx: &mut gpui::VisualTestContext| {
            window
                .update(vcx, |this, _, _| {
                    let graph = this.current_graph_snapshot().expect("graph");
                    (
                        node_param_f64(&graph.nodes[0], key, 0.0),
                        this.undo_stack.len(),
                    )
                })
                .unwrap()
        };
        let from = adr0240_at(&mut vcx, selector, (10.0, 40.0));
        let to = adr0240_at(&mut vcx, selector, (14.0, 110.0));
        vcx.simulate_mouse_move(from, None, none);
        vcx.simulate_mouse_down(from, MouseButton::Left, none);
        let pressed = value(&mut vcx);
        vcx.simulate_mouse_move(to, MouseButton::Left, none);
        let dragged = value(&mut vcx);
        assert_ne!(dragged.0, pressed.0, "{selector}");
        assert_eq!((pressed.1, dragged.1), (undo, undo), "{selector}");
        // A move without the button ends the drag as one undo step.
        vcx.simulate_mouse_move(from, None, none);
        undo += 1;
        assert_eq!(value(&mut vcx), (dragged.0, undo), "{selector}");
        vcx.simulate_mouse_move(from, MouseButton::Left, none);
        assert_eq!(value(&mut vcx), (dragged.0, undo), "{selector}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A click on a node card closes the menu without reaching the root, so nothing may be left for
/// the first `Escape` to close but the focused search box.
#[gpui::test]
fn adr0246_i3_a1_first_escape_after_menu_closed_by_click(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0246-i3");
    let none = gpui::Modifiers::default();
    window
        .update(&mut vcx, |this, w, cx| w.focus(&this.root_focus, cx))
        .unwrap();
    let search_box = vcx.debug_bounds("se-search-box").expect("SE search box");
    adr0240_click(&mut vcx, search_box.center(), none);
    let state = |vcx: &mut gpui::VisualTestContext| {
        window
            .read_with(vcx, |this, _| {
                (
                    this.deck().is_se_search_focused(),
                    this.active_context_menu().is_some(),
                )
            })
            .unwrap()
    };

    let node = adr0240_at(&mut vcx, "graph-node-n-in", (3.0, 3.0));
    vcx.simulate_mouse_down(node, MouseButton::Right, none);
    vcx.simulate_mouse_up(node, MouseButton::Right, none);
    vcx.run_until_parked();
    assert_eq!(state(&mut vcx), (true, true), "right click opens the menu");

    let other = adr0240_at(&mut vcx, "graph-node-n-out", (3.0, 3.0));
    adr0240_click(&mut vcx, other, none);
    assert_eq!(state(&mut vcx), (true, false), "left click closes the menu");

    vcx.simulate_keystrokes("escape");
    assert_eq!(
        state(&mut vcx),
        (false, false),
        "the first Escape must end the search"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Menus and pickers open after a quit that could not stop the recording (root ADR 0246).
#[gpui::test]
fn adr0246_i2_menus_and_pickers_open_after_failed_quit(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0239_pointer_setup(cx, "adr0246-i2");
    window
        .update(&mut vcx, |this, _, _| {
            let _ = this.request_quit_with_predicates(
                crate::app::QuitRequestSource::CmdQ,
                &[|_| Some(crate::app::QuitGuardReason::RecordingActive { elapsed_ms: 1 })],
            );
            let _ = this.resolve_quit_confirmation(
                crate::quit_guard::QuitConfirmationChoice::StopActiveAndQuit,
            );
            assert!(this.last_error.is_some(), "stopping must fail");
            this.open_node_context_menu("n-in".to_string(), 10.0, 20.0);
            assert_eq!(
                this.active_node_context_menu(),
                Some(("n-in".to_string(), 10.0, 20.0))
            );
            this.open_picker(crate::app::PickerKind::InputSource);
            assert!(this.active_context_menu().is_none());
            assert!(this.close_picker());
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Three free gain nodes between the input and the output, two edges, and an empty group.
fn adr0246_setup(
    cx: &mut gpui::TestAppContext,
    label: &str,
) -> (std::path::PathBuf, Adr0239Window, gpui::VisualTestContext) {
    let gain = |id, x, y| test_node_with_kind(id, GraphNodeKind::GainPan, x, y);
    let graph = AudioGraphConfig {
        nodes: vec![
            test_node_with_kind("n-in", GraphNodeKind::Input, 20.0, 120.0),
            gain("n-a", 320.0, 120.0),
            gain("n-b", 320.0, 420.0),
            gain("n-c", 320.0, 720.0),
            test_node_with_kind("n-out", GraphNodeKind::Output, 620.0, 120.0),
        ],
        edges: vec![
            test_edge("n-in", "out", "n-a", "in"),
            test_edge("n-a", "out", "n-out", "in"),
        ],
        node_groups: vec![adr0239_group("grp-e", &[], 620.0, 720.0)],
    };
    adr0239_setup(cx, label, graph)
}

fn adr0246_port(node_id: &str, port: &str) -> GraphPortRef {
    GraphPortRef {
        node_id: node_id.to_string(),
        port: port.to_string(),
    }
}

fn adr0246_press(
    vcx: &mut gpui::VisualTestContext,
    pos: gpui::Point<gpui::Pixels>,
    button: MouseButton,
) {
    let none = gpui::Modifiers::default();
    vcx.simulate_mouse_move(pos, None, none);
    vcx.simulate_mouse_down(pos, button, none);
    vcx.simulate_mouse_up(pos, button, none);
    vcx.run_until_parked();
}

/// Middle of the edge from the input to `n-a`.
fn adr0246_middle_of_edge(
    window: &Adr0239Window,
    vcx: &mut gpui::VisualTestContext,
) -> gpui::Point<gpui::Pixels> {
    let origin = adr0235_bounds(vcx, "node-editor-canvas").origin;
    let segments = window
        .update(vcx, |app, _, _| {
            let cache = app.node_editor().last_render_cache_for_test().unwrap();
            cache.routed_edges[&(adr0246_port("n-in", "out"), adr0246_port("n-a", "in"))].clone()
        })
        .unwrap();
    let middle = segments[segments.len() / 2];
    let (x, y) = eval_cubic_bezier(middle.0, middle.1, middle.2, middle.3, 0.5);
    point(origin.x + px(x), origin.y + px(y))
}

fn adr0246_on_node(vcx: &mut gpui::VisualTestContext, node_id: &str) -> gpui::Point<gpui::Pixels> {
    let origin = adr0235_bounds(vcx, &format!("graph-node-{node_id}")).origin;
    point(origin.x + px(3.0), origin.y + px(3.0))
}

fn adr0246_click_on(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let center = adr0235_bounds(vcx, selector).center();
    adr0246_press(vcx, center, MouseButton::Left);
}

type Adr0246Operation = fn(&Adr0239Window, &mut gpui::VisualTestContext);

/// Every row of the table in section 3 of root ADR 0246: the nodes selected before (the last one is
/// inspected), the operation, and the selection after it.
#[gpui::test]
fn adr0246_i4_a1_selection_after_each_graph_operation(cx: &mut gpui::TestAppContext) {
    fn edge(from: &str, to: &str) -> Adr0240Selection {
        (Some(format!("{from}:out>{to}:in")), Vec::new(), None)
    }
    let only = |id: &'static str| adr0240_expected(Some(id), &[id], None);
    let nothing = || adr0240_expected(None, &[], None);
    let rows: Vec<(&str, &[&str], Adr0246Operation, Adr0240Selection)> = vec![
        (
            "add a node",
            &["n-a"],
            |window, vcx| {
                let add = |this: &mut crate::app::VoxidApp| {
                    this.add_intermediate_node(GraphNodeKind::GainPan);
                };
                window.update(vcx, |this, _, _| add(this)).unwrap();
            },
            only("node-gain-1"),
        ),
        (
            "insert a node on an edge",
            &["n-b"],
            |window, vcx| {
                let (from, to) = (adr0246_port("n-in", "out"), adr0246_port("n-a", "in"));
                window
                    .update(vcx, |this, _, _| {
                        assert!(this.insert_node_on_edge(&from, &to, GraphNodeKind::GainPan));
                    })
                    .unwrap();
            },
            only("node-gain-1"),
        ),
        (
            "place a channel from the sidebar",
            &["n-a"],
            |window, vcx| {
                window
                    .update(vcx, |this, _, _| {
                        let channel = this.state.channels[0].id;
                        this.drop_channel_on_node_editor(
                            channel,
                            NodePosition { x: 20.0, y: 420.0 },
                        );
                        assert_eq!(this.last_error, None);
                    })
                    .unwrap();
            },
            only("in-in-1"),
        ),
        (
            "finish a wire",
            &["n-a"],
            |window, vcx| {
                window
                    .update(vcx, |this, _, _| {
                        this.node_editor_mut_for_test()
                            .start_wire(adr0246_port("n-b", "out"));
                        this.complete_wire_to(adr0246_port("n-c", "in"));
                        assert_eq!(this.last_error, None);
                    })
                    .unwrap();
            },
            edge("n-b", "n-c"),
        ),
        (
            "left click an edge",
            &["n-a", "n-b"],
            |window, vcx| {
                let pos = adr0246_middle_of_edge(window, vcx);
                adr0246_press(vcx, pos, MouseButton::Left);
            },
            edge("n-in", "n-a"),
        ),
        (
            "right click an edge",
            &["n-a", "n-b"],
            |window, vcx| {
                let pos = adr0246_middle_of_edge(window, vcx);
                adr0246_press(vcx, pos, MouseButton::Right);
            },
            edge("n-in", "n-a"),
        ),
        (
            "Edit Parameters of a selected node",
            &["n-b", "n-a"],
            |window, vcx| {
                window
                    .update(vcx, |this, _, cx| {
                        this.open_node_context_menu("n-b".to_string(), 10.0, 20.0);
                        cx.notify();
                    })
                    .unwrap();
                vcx.run_until_parked();
                adr0246_click_on(vcx, "ctx-node-edit-params");
            },
            adr0240_expected(Some("n-b"), &["n-a", "n-b"], None),
        ),
        (
            "Edit Parameters of another node",
            &["n-b", "n-a"],
            |window, vcx| {
                window
                    .update(vcx, |this, _, cx| {
                        this.open_node_context_menu("n-c".to_string(), 10.0, 20.0);
                        cx.notify();
                    })
                    .unwrap();
                vcx.run_until_parked();
                adr0246_click_on(vcx, "ctx-node-edit-params");
            },
            only("n-c"),
        ),
        (
            "right click a selected node",
            &["n-b", "n-a"],
            |_, vcx| {
                let pos = adr0246_on_node(vcx, "n-b");
                adr0246_press(vcx, pos, MouseButton::Right);
            },
            adr0240_expected(Some("n-b"), &["n-a", "n-b"], None),
        ),
        (
            "right click another node",
            &["n-a"],
            |_, vcx| {
                let pos = adr0246_on_node(vcx, "n-c");
                adr0246_press(vcx, pos, MouseButton::Right);
            },
            only("n-c"),
        ),
        (
            "right click another node, then Group Selected",
            &["n-b"],
            |window, vcx| {
                let pos = adr0246_on_node(vcx, "n-c");
                adr0246_press(vcx, pos, MouseButton::Right);
                window
                    .update(vcx, |this, _, _| {
                        this.create_node_group_from_selection(None);
                        let graph = this.current_graph_snapshot().expect("graph");
                        let group = graph.node_groups.iter().find(|g| !g.node_ids.is_empty());
                        let members = group.expect("group with members").node_ids.clone();
                        // Shown as the selection, so that a wrong member is listed with the rest.
                        this.clear_graph_selection();
                        for id in members {
                            this.select_graph_node_on_left_click(&id, true);
                        }
                    })
                    .unwrap();
            },
            only("n-c"),
        ),
        (
            "close the panel of a node",
            &["n-b", "n-a"],
            |_, vcx| adr0246_click_on(vcx, "inline-graph-param-close"),
            nothing(),
        ),
        (
            "close the panel of an edge",
            &["n-a"],
            |window, vcx| {
                let pos = adr0246_middle_of_edge(window, vcx);
                adr0246_press(vcx, pos, MouseButton::Right);
                vcx.simulate_keystrokes("escape");
                vcx.run_until_parked();
                adr0246_click_on(vcx, "inline-graph-param-close");
            },
            nothing(),
        ),
        (
            "delete the inspected node with the key",
            &["n-b", "n-a"],
            |window, vcx| {
                window
                    .update(vcx, |this, w, cx| w.focus(&this.root_focus, cx))
                    .unwrap();
                vcx.simulate_keystrokes("delete");
                vcx.run_until_parked();
                let graph = adr0239_graph(window, vcx);
                assert!(graph.nodes.iter().all(|n| n.id != "n-a"), "{graph:?}");
            },
            nothing(),
        ),
    ];

    let mut wrong = Vec::new();
    for (name, selected, operation, expected) in rows {
        let (dir, window, mut vcx) = adr0246_setup(cx, "adr0246-i4");
        window
            .update(&mut vcx, |this, _, cx| {
                for (at, id) in selected.iter().enumerate() {
                    this.select_graph_node_on_left_click(id, at > 0);
                }
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        operation(&window, &mut vcx);
        window.update(&mut vcx, |_, _, cx| cx.notify()).unwrap();
        vcx.run_until_parked();
        let after = adr0240_selection(&window, &mut vcx);
        if after != expected {
            wrong.push(format!("{name}: {after:?}, expected {expected:?}"));
        }
        // The toolbar offers a group for the selected nodes only.
        let offers_group = vcx.debug_bounds("group-selected-nodes").is_some();
        if offers_group == expected.1.is_empty() {
            wrong.push(format!("{name}: Group button is shown: {offers_group}"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The selection never points at something that the graph no longer has (root ADR 0246).
#[gpui::test]
fn adr0246_i5_a1_selection_follows_removed_graph_items(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0246_setup(cx, "adr0246-i5");
    let mut wrong = Vec::new();
    let mut check = |vcx: &mut gpui::VisualTestContext, name: &str, expected: Adr0240Selection| {
        let after = adr0240_selection(&window, vcx);
        if after != expected {
            wrong.push(format!("{name}: {after:?}, expected {expected:?}"));
        }
    };
    let nothing = || adr0240_expected(None, &[], None);
    let run = |vcx: &mut gpui::VisualTestContext, f: fn(&mut crate::app::VoxidApp)| {
        window.update(vcx, |this, _, _| f(this)).unwrap();
    };
    /// Applies `edit` as a change that another program wrote to `config.toml`.
    fn change_outside(
        this: &mut crate::app::VoxidApp,
        edit: impl FnOnce(&mut voxid::config::VoxidConfig),
    ) {
        // Unsaved edits of the graph would be merged into the change (root ADR 0241).
        assert!(this.dispatch_effect(crate::app::BridgeEffect::SaveConfigNow));
        let mut cfg = this.desired_config.clone();
        edit(&mut cfg);
        let text = toml::to_string(&cfg).unwrap();
        let bridge = this.bridge.as_mut().expect("bridge");
        // The daemon reads the file by itself.
        std::fs::write(bridge.config_path(), &text).unwrap();
        let outcome = bridge.apply_external_config_str(&text);
        assert!(
            matches!(outcome, crate::bridge::ConfigReloadOutcome::Applied { .. }),
            "{outcome:?}"
        );
        this.apply_config_reload_outcome(outcome);
        assert_eq!(this.desired_config.graph, cfg.normalized().graph);
    }

    run(&mut vcx, |this| {
        this.add_intermediate_node(GraphNodeKind::GainPan);
        assert!(this.undo_config());
    });
    check(&mut vcx, "undo the addition of a node", nothing());

    run(&mut vcx, |this| {
        this.select_graph_node_on_left_click("n-c", false);
        this.delete_selected_graph_target();
        assert!(this.undo_config());
        this.select_graph_node_on_left_click("n-c", false);
        assert!(this.redo_config());
    });
    check(&mut vcx, "redo the deletion of a node", nothing());

    run(&mut vcx, |this| {
        this.node_editor_mut_for_test()
            .start_wire(adr0246_port("n-b", "out"));
        this.complete_wire_to(adr0246_port("n-out", "in"));
        assert!(this.undo_config());
    });
    check(&mut vcx, "undo a wire", nothing());

    run(&mut vcx, |this| {
        assert!(this.add_empty_group());
        assert!(this.undo_config());
    });
    check(&mut vcx, "undo a group", nothing());

    run(&mut vcx, |this| {
        this.select_graph_node_on_left_click("n-a", false);
        this.select_graph_node_on_left_click("n-b", true);
        change_outside(this, |cfg| {
            let graph = cfg.graph.as_mut().expect("graph");
            graph.nodes.retain(|n| n.id != "n-b");
        });
    });
    check(
        &mut vcx,
        "the inspected node disappears outside",
        adr0240_expected(Some("n-a"), &["n-a"], None),
    );

    run(&mut vcx, |this| {
        this.select_graph_group_on_left_click("grp-e");
        change_outside(this, |cfg| {
            cfg.graph.as_mut().expect("graph").node_groups.clear();
        });
    });
    check(&mut vcx, "the group disappears outside", nothing());

    let _ = std::fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Without devices, the right pane stops asking for one while something is inspected.
#[gpui::test]
fn adr0246_i4_inspector_is_not_empty_while_inspecting(cx: &mut gpui::TestAppContext) {
    use voxid::ui_state::InspectorEmptyState::{NoDevicesConfigured, Selected};
    let (dir, window, mut vcx) = adr0246_setup(cx, "adr0246-empty");
    window
        .update(&mut vcx, |this, _, _| {
            this.state.channels.clear();
            this.state.groups.clear();
            this.state.selected_target = None;
            assert_eq!(this.inspector_empty_state(), NoDevicesConfigured);
            this.select_graph_node_on_left_click("n-a", false);
            assert_eq!(this.inspector_empty_state(), Selected);
            this.node_editor_mut_for_test()
                .select_edge(adr0246_port("n-in", "out"), adr0246_port("n-a", "in"));
            assert_eq!(this.inspector_empty_state(), Selected);
            this.select_graph_group_on_left_click("grp-e");
            assert_eq!(this.inspector_empty_state(), NoDevicesConfigured);
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0273_i1_i4_a1_projected_frames_keep_adjacent_cards_disjoint() {
    let node = make_intermediate_node(GraphNodeKind::Limiter, 1, NodePosition { x: 10.0, y: 90.0 });
    let group = NodeGroupConfig {
        id: "group".into(),
        name: "Group".into(),
        node_ids: vec![node.id.clone()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
    };
    for text in [1.0, 2.0] {
        let full_view = GraphView::new((0.0, 0.0), 1.0, text);
        let full = node_card_layout(&node, true, full_view);
        let group_bounds = compute_group_bounds(&group, std::slice::from_ref(&node)).unwrap();
        let full_group = group_frame_rect_px(group_bounds, full_view);
        let mut neighbor = node.clone();
        neighbor.position.y = (full_group.1 + full_group.3) / text;
        for zoom in [0.5, 0.75, 1.0] {
            let view = GraphView::new((0.0, 0.0), zoom, text);
            let member = node_card_layout(&node, true, view).rect;
            let frame = group_frame_rect_px(group_bounds, view);
            let next = node_card_layout(&neighbor, false, view).rect;
            assert!(frame.1 <= member.1 && frame.1 + frame.3 + 0.01 >= member.1 + member.3);
            assert!(frame.1 + frame.3 <= next.1 + 0.01);
            assert!((member.3 - full.rect.3 * zoom).abs() < 0.01);
        }
    }
}

#[gpui::test]
fn adr0273_i2_i3_i5_a2_a3_zoomed_render_select_and_restore_controls(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0273_setup_with(cx, "adr0273-zoomed", |graph| {
        for group in &mut graph.node_groups {
            group.name = format!("Zoom {}", group.id);
        }
        graph.nodes.extend([
            test_node_with_kind("split", GraphNodeKind::Splitter, 280.0, 360.0),
            test_node_with_kind("mix", GraphNodeKind::Mixer, 280.0, 510.0),
        ]);
        graph.edges.extend([
            test_edge("split", "out_a", "mix", "in_a"),
            test_edge("split", "out_b", "mix", "in_b"),
        ]);
    });
    let before = adr0239_graph(&window, &mut vcx);
    let bounds = |vcx: &mut gpui::VisualTestContext| {
        [
            "node-group-frame-grp-s",
            "graph-node-split",
            "graph-node-mix",
        ]
        .map(|id| adr0235_bounds(vcx, id))
    };
    for zoom in [1.0, 0.5] {
        adr0235_set_view(&window, &mut vcx, zoom, 1.0, None);
        let [group, split, mix] = bounds(&mut vcx);
        assert!(group.bottom() <= split.top() && split.bottom() <= mix.top());
        let member = adr0235_bounds(&mut vcx, "graph-node-n-m2");
        assert!(member.bottom() <= group.bottom());
        let edges = window
            .update(&mut vcx, |app, _, _| {
                app.node_editor()
                    .last_render_cache_for_test()
                    .unwrap()
                    .routed_edges
                    .clone()
            })
            .unwrap();
        let origin = adr0235_bounds(&mut vcx, "node-editor-canvas").origin;
        let mut outgoing_y = Vec::new();
        for (out, input) in [("out_a", "in_a"), ("out_b", "in_b")] {
            let from = GraphPortRef {
                node_id: "split".into(),
                port: out.into(),
            };
            let to = GraphPortRef {
                node_id: "mix".into(),
                port: input.into(),
            };
            let segments = &edges[&(from, to)];
            let start = segments[0].0;
            let end = segments.last().unwrap().3;
            outgoing_y.push(start.1);
            for (anchor, id) in [
                (start, format!("port-out-split-{out}")),
                (end, format!("port-in-mix-{input}")),
            ] {
                let center = adr0235_bounds(&mut vcx, &id).center();
                assert!((origin.x + px(anchor.0) - center.x).abs() <= px(1.0));
                assert!((origin.y + px(anchor.1) - center.y).abs() <= px(1.0));
            }
        }
        assert!(outgoing_y[0] < outgoing_y[1]);
        assert_eq!(before, adr0239_graph(&window, &mut vcx));
    }

    assert!(vcx.debug_bounds("card-en-split").is_none());
    let compact_split = bounds(&mut vcx)[1];
    let canvas_rect_before_selection = adr0239_card_rect(&mut vcx, "split");
    let click = point(compact_split.center().x, compact_split.top() + px(6.0));
    assert!(adr0235_bounds(&mut vcx, "node-editor-canvas").contains(&click));
    let modifiers = gpui::Modifiers::default();
    vcx.simulate_mouse_move(click, None, modifiers);
    vcx.simulate_mouse_down(click, MouseButton::Left, modifiers);
    let on_down = window
        .update(&mut vcx, |app, _, _| {
            (
                app.node_editor().selection().clone(),
                app.is_dragging_endpoint(),
                app.active_overlay_kind(),
            )
        })
        .unwrap();
    vcx.simulate_mouse_up(click, MouseButton::Left, modifiers);
    vcx.run_until_parked();
    let (selection, selected_split) = window
        .update(&mut vcx, |app, _, _| {
            (
                app.node_editor().selection().clone(),
                app.node_editor().selected_nodes().contains("split"),
            )
        })
        .unwrap();
    assert!(
        selected_split,
        "click {click:?}, card {compact_split:?}, mouse down {on_down:?}, mouse up {selection:?}"
    );

    assert!(vcx.debug_bounds("node-selected-badge-split").is_none());
    assert_eq!(
        adr0239_card_rect(&mut vcx, "split"),
        canvas_rect_before_selection
    );

    adr0235_set_view(&window, &mut vcx, 1.0, 1.0, Some("grp-s"));
    assert!(vcx.debug_bounds("card-en-split").is_some());
    assert_eq!(before, adr0239_graph(&window, &mut vcx));
    assert_eq!(endpoint_frame_border(None, true, true).color, ACCENT_AMBER);
    assert_eq!(endpoint_frame_border(None, true, true).width_px, 2.0);
    let _ = std::fs::remove_dir_all(dir);
}

/// Drawing leaves the saved positions as they are, and one undo after `Auto Align` restores them.
#[gpui::test]
fn adr0297_i7_drawing_keeps_positions_and_undo_restores_them(cx: &mut gpui::TestAppContext) {
    let (dir, window, mut vcx) = adr0246_setup(cx, "adr0297-undo");
    let saved = || {
        let config = voxid::fs::load_config(&dir.join("config.toml")).unwrap();
        config.unwrap().graph.unwrap()
    };
    let before = adr0239_graph(&window, &mut vcx);
    for (zoom, text_scale) in [(0.5, 1.0), (1.0, 2.0), (1.0, 1.0)] {
        adr0235_set_view(&window, &mut vcx, zoom, text_scale, None);
        assert_eq!(adr0239_graph(&window, &mut vcx), before);
    }
    assert_eq!(saved(), before);

    adr0246_click_on(&mut vcx, "node-editor-view-trigger");
    adr0246_click_on(&mut vcx, "auto-align");
    let aligned = adr0239_graph(&window, &mut vcx);
    assert_ne!(aligned, before);
    assert_eq!(aligned.edges, before.edges);

    let undone = window.update(&mut vcx, |app, _, _| app.undo_config());
    assert!(undone.unwrap());
    assert_eq!(adr0239_graph(&window, &mut vcx), before);
}
