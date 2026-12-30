//! `geometry` submodule of the node editor (root ADR 0178).

use super::edge_lanes::{EdgeEnds, EdgeRun, edge_lane_segments, edge_runs};
use super::*;

/// The node editor view. Only this type converts between world coordinates (saved positions) and
/// canvas coordinates (screen px from the canvas top left) (root ADR 0239).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GraphView {
    pan: (f32, f32),
    zoom: f32,
    text_scale: f32,
}

impl GraphView {
    /// Keeps `zoom` at `0.1` or more and `text_scale` in `[1.0, 2.0]`.
    pub(crate) fn new(pan: (f32, f32), zoom: f32, text_scale: f32) -> Self {
        Self {
            pan,
            zoom: zoom.max(0.1),
            text_scale: normalize_text_scale(text_scale),
        }
    }

    pub(crate) fn pan(&self) -> (f32, f32) {
        self.pan
    }

    /// Sizes the contents of a card. Coordinates use [`Self::scale`] instead.
    pub(crate) fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Projects a length already expressed in 100%-zoom pixels.
    pub(crate) fn zoom_px(&self, length: f32) -> f32 {
        length * self.zoom
    }

    pub(crate) fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// Canvas px per world unit.
    pub(crate) fn scale(&self) -> f32 {
        self.zoom * self.text_scale
    }

    pub(crate) fn point_to_canvas(&self, world: (f32, f32)) -> (f32, f32) {
        let scale = self.scale();
        (
            (world.0 + self.pan.0) * scale,
            (world.1 + self.pan.1) * scale,
        )
    }

    pub(crate) fn rect_to_canvas(&self, world: RectF32) -> RectF32 {
        let scale = self.scale();
        let (x, y) = self.point_to_canvas((world.0, world.1));
        (x, y, world.2 * scale, world.3 * scale)
    }

    pub(crate) fn point_to_world(&self, canvas: (f32, f32)) -> (f32, f32) {
        let (x, y) = self.delta_to_world(canvas);
        (x - self.pan.0, y - self.pan.1)
    }

    /// `origin` is the canvas top left in window coordinates.
    pub(crate) fn window_to_world(&self, window: (f32, f32), origin: (f32, f32)) -> (f32, f32) {
        self.point_to_world((window.0 - origin.0, window.1 - origin.1))
    }

    /// Converts a distance, which does not depend on the pan.
    pub(crate) fn delta_to_world(&self, canvas: (f32, f32)) -> (f32, f32) {
        let scale = self.scale();
        (canvas.0 / scale, canvas.1 / scale)
    }

    /// Changes the zoom and keeps the world point under `cursor` (canvas coordinates) in place.
    pub(crate) fn zoomed_at(&self, cursor: (f32, f32), zoom: f32) -> Self {
        let world = self.point_to_world(cursor);
        let next = Self::new((0.0, 0.0), zoom, self.text_scale);
        let from_origin = next.delta_to_world(cursor);
        Self {
            pan: (from_origin.0 - world.0, from_origin.1 - world.1),
            ..next
        }
    }
}

pub(crate) fn is_canvas_empty_click(start: (f32, f32), end: (f32, f32)) -> bool {
    if !start.0.is_finite() || !start.1.is_finite() || !end.0.is_finite() || !end.1.is_finite() {
        return false;
    }
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    dx.hypot(dy) <= CANVAS_CLICK_DRAG_THRESHOLD_PX
}

pub(crate) const EDGE_AVOID_MARGIN_PX: f32 = 16.0;

#[derive(Debug, Clone, PartialEq)]
pub struct EdgeObstacleRect {
    pub id: String,
    pub rect: (f32, f32, f32, f32), // (x, y, width, height) in canvas-local px
}

pub(crate) type BezierQuad = ((f32, f32), (f32, f32), (f32, f32), (f32, f32));

pub(crate) type RectF32 = (f32, f32, f32, f32);

pub(crate) type EdgeExclusionMap = BTreeMap<(String, String), Vec<String>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeGraphCacheKey {
    pub graph_revision: u64,
    pub zoom_bits: u32,
    pub pan_x_bits: u32,
    pub pan_y_bits: u32,
    pub text_scale_bits: u32,
}

impl NodeGraphCacheKey {
    pub(crate) fn new(graph_revision: u64, zoom: f32, pan: (f32, f32), text_scale: f32) -> Self {
        Self {
            graph_revision,
            zoom_bits: zoom.to_bits(),
            pan_x_bits: pan.0.to_bits(),
            pan_y_bits: pan.1.to_bits(),
            text_scale_bits: text_scale.to_bits(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GraphRenderCache {
    cards: BTreeMap<String, CardGeometry>,
    #[cfg(test)]
    pub endpoint_rects: BTreeMap<String, (f32, f32, f32)>,
    pub routed_edges: BTreeMap<(GraphPortRef, GraphPortRef), Vec<BezierQuad>>,
}

impl GraphRenderCache {
    pub(crate) fn card(&self, id: &str) -> Option<CardGeometry> {
        self.cards.get(id).copied()
    }

    pub(crate) fn build(
        graph: &AudioGraphConfig,
        view: GraphView,
        frozen_group: Option<(&str, RectF32)>,
    ) -> Self {
        let scale = view.scale();
        let mut cards = BTreeMap::new();
        let mut ports_by_id = BTreeMap::new();
        for node in &graph.nodes {
            let in_group = is_node_in_any_group(&node.id, &graph.node_groups);
            cards.insert(node.id.clone(), node_card_layout(node, in_group, view));
            ports_by_id.insert(node.id.as_str(), node.kind.ports());
        }
        for group in &graph.node_groups {
            let bounds = frozen_group
                .filter(|(id, _)| *id == group.id)
                .map(|(_, bounds)| bounds)
                .or_else(|| compute_group_bounds(group, &graph.nodes));
            if let Some(bounds) = bounds {
                cards.insert(group.id.clone(), group_card_layout(bounds, view));
                ports_by_id.insert(
                    group.id.as_str(),
                    derive_group_kind(group, &graph.nodes).ports(),
                );
            }
        }
        let (edge_obstacles, edge_exclusions) = build_edge_obstacles_and_exclusions(graph, &cards);
        let port_center = |reference: &GraphPortRef, direction: PortChipDirection| {
            let card = cards.get(&reference.node_id)?;
            let (inputs, outputs) = ports_by_id.get(reference.node_id.as_str())?;
            let ports = match direction {
                PortChipDirection::Input => inputs,
                PortChipDirection::Output => outputs,
            };
            let row = ports.iter().position(|name| *name == reference.port)?;
            Some(card.port(direction, row, &reference.port).0)
        };
        // Sorted by the ports, so that the lines do not depend on the order of the edges.
        let links: BTreeSet<(&GraphPortRef, &GraphPortRef)> = graph
            .edges
            .iter()
            .map(|edge| (&edge.from, &edge.to))
            .collect();
        let mut routed_edges = BTreeMap::new();
        let mut taken: Vec<(&GraphPortRef, &GraphPortRef, EdgeRun)> = Vec::new();
        for (from, to) in links {
            let (Some(start), Some(end), Some(from_card), Some(to_card)) = (
                port_center(from, PortChipDirection::Output),
                port_center(to, PortChipDirection::Input),
                cards.get(&from.node_id),
                cards.get(&to.node_id),
            ) else {
                continue;
            };
            let excluded_refs: Vec<&str> = edge_exclusions
                .get(&(from.node_id.clone(), to.node_id.clone()))
                .map(|ids| ids.iter().map(String::as_str).collect())
                .unwrap_or_default();
            let between: Vec<RectF32> = edge_obstacles
                .iter()
                .filter(|obstacle| !excluded_refs.contains(&obstacle.id.as_str()))
                .map(|obstacle| obstacle.rect)
                .collect();
            // Lines of one port may share a height (root ADR 0297).
            let others: Vec<EdgeRun> = taken
                .iter()
                .filter(|(other_from, other_to, _)| *other_from != from && *other_to != to)
                .map(|(_, _, run)| *run)
                .collect();
            let ends = EdgeEnds {
                start,
                end,
                from_right: from_card.rect.0 + from_card.rect.2,
                to_left: to_card.rect.0,
            };
            let segments = edge_lane_segments(ends, &between, &others, scale)
                .inspect(|lane| taken.extend(edge_runs(lane).map(|run| (from, to, run))))
                .unwrap_or_else(|| {
                    edge_routed_segments(
                        start,
                        0.0,
                        end,
                        (0.0, 0.0),
                        scale,
                        &edge_obstacles,
                        &excluded_refs,
                    )
                });
            routed_edges.insert((from.clone(), to.clone()), segments);
        }
        Self {
            #[cfg(test)]
            endpoint_rects: cards
                .iter()
                .map(|(id, card)| {
                    let (x, y, w, _) = card.rect;
                    (id.to_string(), (x, y, w))
                })
                .collect(),
            cards,
            routed_edges,
        }
    }
}

/// Squared distance from `point` to a curve drawn as 24 straight pieces. Measuring to the pieces
/// and not to their ends finds long curves everywhere.
fn distance_sq_to_quad(point: (f32, f32), (p0, p1, p2, p3): BezierQuad) -> f32 {
    let mut start = p0;
    let mut nearest = f32::MAX;
    for step in 1..=24 {
        let end = eval_cubic_bezier(p0, p1, p2, p3, step as f32 / 24.0);
        let along = (end.0 - start.0, end.1 - start.1);
        let length_sq = along.0 * along.0 + along.1 * along.1;
        let t = if length_sq > 0.0 {
            let dot = (point.0 - start.0) * along.0 + (point.1 - start.1) * along.1;
            (dot / length_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = start.0 + along.0 * t - point.0;
        let dy = start.1 + along.1 * t - point.1;
        nearest = nearest.min(dx * dx + dy * dy);
        start = end;
    }
    nearest
}

pub(crate) fn hit_test_edge_with_cache(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    cache: &GraphRenderCache,
) -> Option<(GraphEdgeConfig, (f32, f32))> {
    let mut best_dist_sq = EDGE_HIT_THRESHOLD_PX * EDGE_HIT_THRESHOLD_PX;
    let mut best: Option<(GraphEdgeConfig, (f32, f32))> = None;

    for edge in edges {
        let key = (edge.from.clone(), edge.to.clone());
        let Some(segments) = cache.routed_edges.get(&key) else {
            continue;
        };
        if segments.is_empty() {
            continue;
        }
        let min_d2 = segments
            .iter()
            .map(|&quad| distance_sq_to_quad(cursor, quad))
            .fold(f32::MAX, f32::min);
        if min_d2 <= best_dist_sq {
            best_dist_sq = min_d2;
            let mid = match segments.len() {
                2 => segments[0].3,
                count => {
                    let (p0, p1, p2, p3) = segments[count / 2];
                    eval_cubic_bezier(p0, p1, p2, p3, 0.5)
                }
            };
            best = Some((edge.clone(), mid));
        }
    }
    best
}

/// Distance from a node card top to the ends of its edges, in screen px.
pub(crate) fn node_port_offset_y(scale: f32) -> f32 {
    (NODE_HEADER_HEIGHT + 12.0) * scale
}

/// Computes the default curve between two endpoints whose tops are `from` and `to`.
///
/// `port_offsets_y` holds the distance from each top to the `(from, to)` port center.
pub fn edge_bezier_geometry_with_width(
    from: (f32, f32),
    from_width_screen: f32,
    to: (f32, f32),
    port_offsets_y: (f32, f32),
    scale: f32,
) -> BezierQuad {
    let start = (from.0 + from_width_screen, from.1 + port_offsets_y.0);
    let end = (to.0, to.1 + port_offsets_y.1);
    let dx = ((end.0 - start.0).abs() * 0.5).max(40.0 * scale);
    let ctrl1 = (start.0 + dx, start.1);
    let ctrl2 = (end.0 - dx, end.1);
    (start, ctrl1, ctrl2, end)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn edge_bezier_geometry(from: (f32, f32), to: (f32, f32), scale: f32) -> BezierQuad {
    let port_y = node_port_offset_y(scale);
    edge_bezier_geometry_with_width(from, NODE_WIDTH * scale, to, (port_y, port_y), scale)
}

pub(crate) fn eval_cubic_bezier(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    let uuu = uu * u;
    let ttt = tt * t;
    let x = uuu * p0.0 + 3.0 * uu * t * p1.0 + 3.0 * u * tt * p2.0 + ttt * p3.0;
    let y = uuu * p0.1 + 3.0 * uu * t * p1.1 + 3.0 * u * tt * p2.1 + ttt * p3.1;
    (x, y)
}

pub(crate) fn segment_intersects_rect(
    a: (f32, f32),
    b: (f32, f32),
    rect: (f32, f32, f32, f32),
) -> bool {
    let (rx, ry, rw, rh) = rect;
    if rw <= 0.0 || rh <= 0.0 {
        return false;
    }
    let mut tmin = 0.0_f32;
    let mut tmax = 1.0_f32;

    for (p0, p1, min_b, max_b) in [(a.0, b.0, rx, rx + rw), (a.1, b.1, ry, ry + rh)] {
        let d = p1 - p0;
        if d.abs() <= f32::EPSILON {
            if p0 < min_b || p0 > max_b {
                return false;
            }
        } else {
            let inv = 1.0 / d;
            let mut t1 = (min_b - p0) * inv;
            let mut t2 = (max_b - p0) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return false;
            }
        }
    }
    true
}

pub(crate) fn quad_intersects_rect(quad: BezierQuad, rect: (f32, f32, f32, f32)) -> bool {
    let mut prev = eval_cubic_bezier(quad.0, quad.1, quad.2, quad.3, 0.0);
    for step in 1..=24 {
        let curr = eval_cubic_bezier(quad.0, quad.1, quad.2, quad.3, step as f32 / 24.0);
        if segment_intersects_rect(prev, curr, rect) {
            return true;
        }
        prev = curr;
    }
    false
}

pub(crate) fn horizontal_tangent_quad(
    p0: (f32, f32),
    p3: (f32, f32),
    exit_right: bool,
    enter_from_left: bool,
    min_offset: f32,
) -> BezierQuad {
    let half_dx = (p3.0 - p0.0).abs() * 0.5;
    let offset = if (exit_right && p3.0 >= p0.0) && (enter_from_left && p3.0 >= p0.0) {
        half_dx
    } else {
        half_dx.max(min_offset)
    };
    let c1x = if exit_right {
        p0.0 + offset
    } else {
        p0.0 - offset
    };
    let c2x = if enter_from_left {
        p3.0 - offset
    } else {
        p3.0 + offset
    };
    (p0, (c1x, p0.1), (c2x, p3.1), p3)
}

/// Computes 1 to 3 cubic-bezier segments for an edge, avoiding non-excluded obstacle
/// rectangles when the default single curve intersects any padded obstacle (ADR 0127).
pub fn edge_routed_segments(
    from: (f32, f32),
    from_width_screen: f32,
    to: (f32, f32),
    port_offsets_y: (f32, f32),
    scale: f32,
    obstacles: &[EdgeObstacleRect],
    excluded_ids: &[&str],
) -> Vec<BezierQuad> {
    let default_quad =
        edge_bezier_geometry_with_width(from, from_width_screen, to, port_offsets_y, scale);
    let margin = EDGE_AVOID_MARGIN_PX * scale;
    let active: Vec<(RectF32, RectF32)> = obstacles
        .iter()
        .filter(|obs| !excluded_ids.contains(&obs.id.as_str()))
        .map(|obs| {
            let (ox, oy, ow, oh) = obs.rect;
            let padded = (
                ox - margin,
                oy - margin,
                ow + 2.0 * margin,
                oh + 2.0 * margin,
            );
            (obs.rect, padded)
        })
        .collect();

    if active.is_empty() {
        return vec![default_quad];
    }

    let mut merged = vec![false; active.len()];
    let mut any_hit = false;
    for (idx, &(_, padded)) in active.iter().enumerate() {
        if quad_intersects_rect(default_quad, padded) {
            merged[idx] = true;
            any_hit = true;
        }
    }
    if !any_hit {
        return vec![default_quad];
    }

    let (sx, sy) = default_quad.0;
    let (ex, ey) = default_quad.3;
    let min_offset = 40.0 * scale;
    let mut segments = Vec::new();

    for _ in 0..active.len() {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (idx, &((ox, oy, ow, oh), _)) in active.iter().enumerate() {
            if merged[idx] {
                min_x = min_x.min(ox);
                min_y = min_y.min(oy);
                max_x = max_x.max(ox + ow);
                max_y = max_y.max(oy + oh);
            }
        }

        let above_y = min_y - margin;
        let below_y = max_y + margin;
        let dist_above = (sy - above_y).abs() + (ey - above_y).abs();
        let dist_below = (sy - below_y).abs() + (ey - below_y).abs();
        let clearance_y = if (dist_above - dist_below).abs() <= f32::EPSILON {
            if above_y >= 4.0 { above_y } else { below_y }
        } else if dist_above < dist_below {
            above_y
        } else {
            below_y
        };

        let enter_x = min_x - margin;
        let exit_x = max_x + margin;
        segments.clear();
        if sx < enter_x && exit_x < ex {
            let p_enter = (enter_x, clearance_y);
            let p_exit = (exit_x, clearance_y);
            segments.push(horizontal_tangent_quad(
                (sx, sy),
                p_enter,
                true,
                true,
                min_offset,
            ));
            segments.push(horizontal_tangent_quad(
                p_enter, p_exit, true, true, min_offset,
            ));
            segments.push(horizontal_tangent_quad(
                p_exit,
                (ex, ey),
                true,
                true,
                min_offset,
            ));
        } else {
            let mid_x = 0.5 * (sx + ex);
            let p_mid = (mid_x, clearance_y);
            if sx <= ex {
                segments.push(horizontal_tangent_quad(
                    (sx, sy),
                    p_mid,
                    true,
                    true,
                    min_offset,
                ));
                segments.push(horizontal_tangent_quad(
                    p_mid,
                    (ex, ey),
                    true,
                    true,
                    min_offset,
                ));
            } else {
                segments.push(horizontal_tangent_quad(
                    (sx, sy),
                    p_mid,
                    true,
                    false,
                    min_offset,
                ));
                segments.push(horizontal_tangent_quad(
                    p_mid,
                    (ex, ey),
                    false,
                    true,
                    min_offset,
                ));
            }
        }

        let mut added = false;
        for (idx, &(_, padded)) in active.iter().enumerate() {
            if !merged[idx] && segments.iter().any(|&q| quad_intersects_rect(q, padded)) {
                merged[idx] = true;
                added = true;
            }
        }
        if !added {
            break;
        }
    }

    segments
}

/// Finds the closest edge within `EDGE_HIT_THRESHOLD_PX` of `cursor` (in canvas-local px),
/// returning the matching edge and its cubic-bezier midpoint.
pub fn hit_test_edge(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    node_positions: &BTreeMap<String, (f32, f32, usize, usize)>,
    scale: f32,
) -> Option<(GraphEdgeConfig, (f32, f32))> {
    let widths: BTreeMap<String, (f32, f32, f32)> = node_positions
        .iter()
        .map(|(id, &(x, y, _, _))| (id.clone(), (x, y, NODE_WIDTH * scale)))
        .collect();
    hit_test_edge_with_widths(cursor, edges, &widths, scale)
}

pub fn hit_test_edge_with_obstacles(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    endpoint_rects: &BTreeMap<String, (f32, f32, f32)>,
    obstacles: &[EdgeObstacleRect],
    excluded_by_edge: &BTreeMap<(String, String), Vec<String>>,
    scale: f32,
) -> Option<(GraphEdgeConfig, (f32, f32))> {
    let mut best_dist_sq = EDGE_HIT_THRESHOLD_PX * EDGE_HIT_THRESHOLD_PX;
    let mut best: Option<(GraphEdgeConfig, (f32, f32))> = None;

    for edge in edges {
        let (Some(&(fx, fy, fw)), Some(&(tx, ty, _))) = (
            endpoint_rects.get(&edge.from.node_id),
            endpoint_rects.get(&edge.to.node_id),
        ) else {
            continue;
        };
        let key = (edge.from.node_id.clone(), edge.to.node_id.clone());
        let excluded_refs: Vec<&str> = excluded_by_edge
            .get(&key)
            .map(|ids| ids.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let port_y = node_port_offset_y(scale);
        let segments = edge_routed_segments(
            (fx, fy),
            fw,
            (tx, ty),
            (port_y, port_y),
            scale,
            obstacles,
            &excluded_refs,
        );
        if segments.is_empty() {
            continue;
        }
        let mut min_d2 = f32::MAX;
        for &(p0, p1, p2, p3) in &segments {
            for step in 0..=24 {
                let t = step as f32 / 24.0;
                let pt = eval_cubic_bezier(p0, p1, p2, p3, t);
                let dx = pt.0 - cursor.0;
                let dy = pt.1 - cursor.1;
                min_d2 = min_d2.min(dx * dx + dy * dy);
            }
        }
        if min_d2 <= best_dist_sq {
            best_dist_sq = min_d2;
            let mid = match segments.len() {
                1 => {
                    let (p0, p1, p2, p3) = segments[0];
                    eval_cubic_bezier(p0, p1, p2, p3, 0.5)
                }
                2 => segments[0].3,
                _ => {
                    let (p0, p1, p2, p3) = segments[1];
                    eval_cubic_bezier(p0, p1, p2, p3, 0.5)
                }
            };
            best = Some((edge.clone(), mid));
        }
    }
    best
}

pub fn hit_test_edge_with_widths(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    endpoint_rects: &BTreeMap<String, (f32, f32, f32)>,
    scale: f32,
) -> Option<(GraphEdgeConfig, (f32, f32))> {
    hit_test_edge_with_obstacles(cursor, edges, endpoint_rects, &[], &BTreeMap::new(), scale)
}

fn build_edge_obstacles_and_exclusions(
    graph: &AudioGraphConfig,
    cards: &BTreeMap<String, CardGeometry>,
) -> (Vec<EdgeObstacleRect>, EdgeExclusionMap) {
    let obstacles = cards
        .iter()
        .filter(|(id, _)| !is_node_in_any_group(id, &graph.node_groups))
        .map(|(id, card)| EdgeObstacleRect {
            id: id.clone(),
            rect: card.rect,
        })
        .collect();
    let group_members: BTreeMap<&str, &[String]> = graph
        .node_groups
        .iter()
        .map(|group| (group.id.as_str(), group.node_ids.as_slice()))
        .collect();
    let mut excluded_by_edge: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for edge in &graph.edges {
        let mut ids = vec![edge.from.node_id.clone(), edge.to.node_id.clone()];
        if let Some(members) = group_members.get(edge.from.node_id.as_str()) {
            ids.extend(members.iter().cloned());
        }
        if let Some(members) = group_members.get(edge.to.node_id.as_str()) {
            ids.extend(members.iter().cloned());
        }
        excluded_by_edge.insert((edge.from.node_id.clone(), edge.to.node_id.clone()), ids);
    }
    (obstacles, excluded_by_edge)
}

/// ノードとグループ共通の非負クランプ、整列スナップ、およびグリッドスナップを計算する。
pub fn snap_endpoint_position(
    raw: NodePosition,
    moving_endpoint_id: Option<&str>,
    graph: &AudioGraphConfig,
) -> (NodePosition, Option<f32>, Option<f32>) {
    let clamped_x = if raw.x.is_finite() {
        raw.x.max(0.0)
    } else {
        0.0
    };
    let clamped_y = if raw.y.is_finite() {
        raw.y.max(0.0)
    } else {
        0.0
    };
    let mut snap_x = (clamped_x / NODE_GRID_SNAP_PX).round() * NODE_GRID_SNAP_PX;
    let mut snap_y = (clamped_y / NODE_GRID_SNAP_PX).round() * NODE_GRID_SNAP_PX;
    let mut guide_x = None;
    let mut guide_y = None;
    let mut best_dx = NODE_ALIGN_THRESHOLD_PX;
    let mut best_dy = NODE_ALIGN_THRESHOLD_PX;

    let moving_members: BTreeSet<&str> = moving_endpoint_id
        .and_then(|gid| graph.node_groups.iter().find(|g| g.id == gid))
        .map(|g| g.node_ids.iter().map(String::as_str).collect())
        .unwrap_or_default();

    for other in &graph.nodes {
        if moving_endpoint_id.is_some_and(|id| id == other.id)
            || moving_members.contains(other.id.as_str())
        {
            continue;
        }
        let dx = (clamped_x - other.position.x).abs();
        if dx <= best_dx {
            best_dx = dx;
            snap_x = other.position.x.max(0.0);
            guide_x = Some(snap_x);
        }
        let dy = (clamped_y - other.position.y).abs();
        if dy <= best_dy {
            best_dy = dy;
            snap_y = other.position.y.max(0.0);
            guide_y = Some(snap_y);
        }
    }

    for other_group in &graph.node_groups {
        if moving_endpoint_id.is_some_and(|id| id == other_group.id) {
            continue;
        }
        let dx = (clamped_x - other_group.position.x).abs();
        if dx <= best_dx {
            best_dx = dx;
            snap_x = other_group.position.x.max(0.0);
            guide_x = Some(snap_x);
        }
        let dy = (clamped_y - other_group.position.y).abs();
        if dy <= best_dy {
            best_dy = dy;
            snap_y = other_group.position.y.max(0.0);
            guide_y = Some(snap_y);
        }
    }

    (
        NodePosition {
            x: snap_x.max(0.0),
            y: snap_y.max(0.0),
        },
        guide_x,
        guide_y,
    )
}
