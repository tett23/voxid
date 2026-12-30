//! `layout` submodule of the node editor (root ADR 0178).

use super::*;

/// Computes a grid spacing that keeps rendered grid lines at or below
/// [`CANVAS_GRID_MAX_LINES_PER_AXIS`] on each axis (ADR 0181).
#[must_use]
pub fn compute_canvas_grid_step(bw: f32, bh: f32, scale: f32) -> f32 {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let mut step = (CANVAS_GRID_STEP_PX * safe_scale).max(12.0);
    let max_span = bw.max(bh);
    if !max_span.is_finite() || max_span <= 0.0 {
        return step;
    }
    while (max_span / step).ceil() as usize > CANVAS_GRID_MAX_LINES_PER_AXIS {
        step *= 2.0;
        if !step.is_finite() {
            return max_span;
        }
    }
    step
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EndpointZoomLayout {
    pub(crate) scale: f32,
    pub(crate) header_pad_x: f32,
    pub(crate) header_pad_y: f32,
    pub(crate) header_gap: f32,
    pub(crate) title_font_size: f32,
    pub(crate) badge_pad_x: f32,
    pub(crate) badge_pad_bottom: f32,
    pub(crate) badge_font_size: f32,
    pub(crate) port_chip_min_w: f32,
    pub(crate) port_chip_min_h: f32,
    pub(crate) port_chip_pad_x: f32,
    pub(crate) port_chip_pad_y: f32,
    pub(crate) port_chip_gap: f32,
    pub(crate) port_chip_font_size: f32,
    pub(crate) port_chip_icon_size: f32,
}

impl EndpointZoomLayout {
    pub(crate) fn from_zoom(zoom: f32) -> Self {
        let scale = normalize_layout_scale(zoom);
        Self {
            scale,
            header_pad_x: 8.0 * scale,
            header_pad_y: 4.0 * scale,
            header_gap: 4.0 * scale,
            title_font_size: 14.0 * scale,
            badge_pad_x: 8.0 * scale,
            badge_pad_bottom: 4.0 * scale,
            badge_font_size: 12.0 * scale,
            port_chip_min_w: WCAG_TARGET_MIN_PX,
            port_chip_min_h: WCAG_TARGET_MIN_PX,
            port_chip_pad_x: 4.0 * scale,
            port_chip_pad_y: 2.0 * scale,
            port_chip_gap: 4.0 * scale,
            port_chip_font_size: 14.0 * scale,
            port_chip_icon_size: ICON_SIZE_XS_PX * scale,
        }
    }
}

/// Geometry for a card and its port rows, shared by drawing, selection and routing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CardGeometry {
    pub(crate) rect: RectF32,
    pub(crate) compact: bool,
    pub(crate) header_h: f32,
    pub(crate) badge_h: f32,
    pub(crate) port_h: f32,
    port_top: f32,
    port_gap: f32,
    port_margin: f32,
    text_scale: f32,
    content_scale: f32,
}

impl CardGeometry {
    /// Computes the center of the port and the width of the regular chip.
    pub(crate) fn port(
        self,
        direction: PortChipDirection,
        row: usize,
        name: &str,
    ) -> ((f32, f32), f32) {
        let chip_w = (name.len() as f32 * 8.0 * self.text_scale + ICON_SIZE_XS_PX + 14.0)
            * self.content_scale;
        let chip_w = chip_w.max(WCAG_TARGET_MIN_PX);
        let inset = if self.compact {
            2.0 + COMPACT_PORT_DIAMETER / 2.0
        } else {
            self.port_margin + chip_w / 2.0
        };
        let (x, y, w, _) = self.rect;
        let x = match direction {
            PortChipDirection::Input => x + inset,
            PortChipDirection::Output => x + w - inset,
        };
        let y = y + self.port_top + self.port_h / 2.0 + row as f32 * (self.port_h + self.port_gap);
        ((x, y), chip_w)
    }
}

pub(crate) const COMPACT_PORT_DIAMETER: f32 = 4.0;

fn base_card_chrome(text_scale: f32) -> (f32, f32, f32) {
    let text_scale = normalize_text_scale(text_scale);
    let line = |font: f32| (font * text_scale * std::f32::consts::GOLDEN_RATIO).round();
    let header = (control_height_px(1.0, text_scale) + 8.0).ceil();
    let badge = (line(12.0) + 4.0).ceil();
    let port = (line(14.0) + 6.0).max(WCAG_TARGET_MIN_PX).ceil();
    (header, badge, port)
}

pub(crate) fn node_card_layout(
    node: &GraphNodeConfig,
    in_group: bool,
    view: GraphView,
) -> CardGeometry {
    let (header, badge, port) = base_card_chrome(view.text_scale());
    let badge = if dsp_node_param_summary(node).is_some() {
        badge
    } else {
        0.0
    };
    let (inputs, outputs) = node.kind.ports();
    let rows = if in_group {
        0
    } else {
        inputs.len().max(outputs.len())
    };
    // Include a stable two-pixel border budget on each edge and the port row padding.
    let base_h = if rows == 0 {
        4.0 + header + badge
    } else {
        12.0 + header + badge + port * rows as f32 + 4.0 * (rows - 1) as f32
    };
    let base_h = base_h.max(node_card_height_for_group_state(node, in_group) * view.text_scale());
    let (x, y) = view.point_to_canvas((node.position.x, node.position.y));
    CardGeometry {
        rect: (x, y, NODE_WIDTH * view.scale(), view.zoom_px(base_h)),
        compact: CONTROL_HEIGHT_BASE_PX * view.scale() < WCAG_TARGET_MIN_PX
            || (rows > 0 && view.zoom_px(port) < WCAG_TARGET_MIN_PX),
        header_h: view.zoom_px(header),
        badge_h: view.zoom_px(badge),
        port_h: view.zoom_px(port),
        port_top: view.zoom_px(6.0 + header + badge),
        port_gap: view.zoom_px(4.0),
        port_margin: view.zoom_px(6.0),
        text_scale: view.text_scale(),
        content_scale: normalize_layout_scale(view.zoom()),
    }
}

/// Vertical dimensions of a group frame in screen px (root ADRs 0235, 0273).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GroupChromeMetrics {
    pub(crate) header_h: f32,
    pub(crate) port_h: f32,
    pub(crate) extra_top: f32,
}

#[must_use]
pub(crate) fn group_chrome_metrics(view: GraphView) -> GroupChromeMetrics {
    let text_scale = view.text_scale();
    let (header, _, port) = base_card_chrome(text_scale);
    GroupChromeMetrics {
        header_h: view.zoom_px(header),
        port_h: view.zoom_px(port),
        extra_top: view.zoom_px((2.0 + header + port - GROUP_PAD_TOP * text_scale).max(0.0)),
    }
}

/// Maps group bounds to the screen with projected group chrome.
#[must_use]
pub(crate) fn group_frame_rect_px(bounds_world: RectF32, view: GraphView) -> RectF32 {
    let (x, y, w, h) = view.rect_to_canvas(bounds_world);
    let extra_top = group_chrome_metrics(view).extra_top;
    (x, y - extra_top, w, h + extra_top)
}

pub(crate) fn group_card_layout(bounds_world: RectF32, view: GraphView) -> CardGeometry {
    let chrome = group_chrome_metrics(view);
    CardGeometry {
        rect: group_frame_rect_px(bounds_world, view),
        compact: CONTROL_HEIGHT_BASE_PX * view.scale() < WCAG_TARGET_MIN_PX
            || chrome.port_h < WCAG_TARGET_MIN_PX,
        header_h: chrome.header_h,
        badge_h: 0.0,
        port_h: chrome.port_h,
        port_top: view.zoom_px(2.0) + chrome.header_h,
        port_gap: 0.0,
        port_margin: view.zoom_px(6.0),
        text_scale: view.text_scale(),
        content_scale: normalize_layout_scale(view.zoom()),
    }
}

pub(crate) fn endpoint_canvas_rect(
    graph: &AudioGraphConfig,
    endpoint_id: &str,
    view: GraphView,
) -> Option<RectF32> {
    if let Some(node) = graph.nodes.iter().find(|node| node.id == endpoint_id) {
        let member = is_node_in_any_group(endpoint_id, &graph.node_groups);
        return Some(node_card_layout(node, member, view).rect);
    }
    graph
        .node_groups
        .iter()
        .find(|group| group.id == endpoint_id)
        .and_then(|group| compute_group_bounds(group, &graph.nodes))
        .map(|bounds| group_frame_rect_px(bounds, view))
}

/// Builds the next `AudioGraphConfig` after deleting `node_id`.
///
/// Intermediate nodes (anything other than `Input` or `Output`) automatically
/// reconnect every valid `(incoming.from, outgoing.to)` pair while skipping
/// self-loops and duplicate edges, preserving `in_edge.enabled && out_edge.enabled`.
pub fn build_graph_after_node_delete_with_reconnect(
    graph: &AudioGraphConfig,
    node_id: &str,
) -> Result<AudioGraphConfig, String> {
    let Some(target) = graph.nodes.iter().find(|n| n.id == node_id) else {
        return Err(format!("graph node '{node_id}' not found"));
    };
    let is_intermediate = !matches!(target.kind, GraphNodeKind::Input | GraphNodeKind::Output);

    let incoming: Vec<&GraphEdgeConfig> = graph
        .edges
        .iter()
        .filter(|e| {
            e.to.node_id == node_id
                && (target.kind != GraphNodeKind::VoiceIsolation || e.to.port == "in")
        })
        .collect();
    let outgoing: Vec<&GraphEdgeConfig> = graph
        .edges
        .iter()
        .filter(|e| e.from.node_id == node_id)
        .collect();

    let nodes = graph
        .nodes
        .iter()
        .filter(|n| n.id != node_id)
        .cloned()
        .collect();
    let mut edges: Vec<GraphEdgeConfig> = graph
        .edges
        .iter()
        .filter(|e| e.from.node_id != node_id && e.to.node_id != node_id)
        .cloned()
        .collect();

    if is_intermediate && !incoming.is_empty() && !outgoing.is_empty() {
        for in_edge in &incoming {
            for out_edge in &outgoing {
                let from = in_edge.from.clone();
                let to = out_edge.to.clone();
                if from.node_id == to.node_id {
                    continue;
                }
                if edges.iter().any(|e| e.from == from && e.to == to) {
                    continue;
                }
                edges.push(GraphEdgeConfig {
                    from,
                    to,
                    enabled: in_edge.enabled && out_edge.enabled,
                });
            }
        }
    }

    let mut node_groups = graph.node_groups.clone();
    for group in &mut node_groups {
        group.node_ids.retain(|id| id != node_id);
    }

    Ok(AudioGraphConfig {
        nodes,
        edges,
        node_groups,
    })
}

/// Computes `(x, y, width, height)` in world coordinates enclosing all members of `group`,
/// or the default empty-group frame bounds when `group.node_ids` has no present nodes.
#[must_use]
pub fn compute_group_bounds(
    group: &NodeGroupConfig,
    nodes: &[GraphNodeConfig],
) -> Option<(f32, f32, f32, f32)> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut found = false;

    for nid in &group.node_ids {
        if let Some(node) = nodes.iter().find(|n| &n.id == nid) {
            found = true;
            min_x = min_x.min(node.position.x);
            min_y = min_y.min(node.position.y);
            max_x = max_x.max(node.position.x + NODE_WIDTH);
            max_y = max_y.max(node.position.y + node_card_height_for_group_state(node, true));
        }
    }

    if !found {
        return Some((
            group.position.x,
            group.position.y,
            GROUP_EMPTY_WIDTH,
            GROUP_EMPTY_HEIGHT,
        ));
    }

    Some((
        min_x - GROUP_PAD_X,
        min_y - GROUP_PAD_TOP,
        ((max_x - min_x) + GROUP_PAD_X * 2.0).max(GROUP_MIN_WIDTH),
        (max_y - min_y) + GROUP_PAD_TOP + GROUP_PAD_BOTTOM,
    ))
}

pub(crate) fn layout_group_members(group: &NodeGroupConfig, nodes: &mut [GraphNodeConfig]) {
    let mut cur_y = group.position.y + GROUP_PAD_TOP;
    for nid in &group.node_ids {
        if let Some(node) = nodes.iter_mut().find(|n| &n.id == nid) {
            node.position.x = group.position.x + GROUP_PAD_X;
            node.position.y = cur_y;
            cur_y += node_card_height_for_group_state(node, true) + GROUP_STACK_GAP_Y;
        }
    }
}

pub(crate) fn rewire_group_edges(
    graph: &mut AudioGraphConfig,
    group_id: &str,
) -> Result<(), String> {
    let Some(group) = graph.node_groups.iter().find(|g| g.id == group_id) else {
        return Err(format!("node group `{group_id}` not found"));
    };
    let node_map: BTreeMap<&str, &GraphNodeConfig> =
        graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let group_kind = classify_node_group(group, &node_map).map_err(|e| e.to_string())?;
    if group_kind == NodeGroupKind::Empty {
        return Ok(());
    }
    let member_set: BTreeSet<String> = group.node_ids.iter().cloned().collect();

    let mut ext_in_member_sources: BTreeSet<GraphPortRef> = BTreeSet::new();
    let mut ext_in_group_sources: BTreeSet<GraphPortRef> = BTreeSet::new();
    let mut ext_in_targets: BTreeSet<String> = BTreeSet::new();
    let mut ext_out_member_sources: BTreeSet<String> = BTreeSet::new();
    let mut ext_out_member_targets: BTreeSet<GraphPortRef> = BTreeSet::new();
    let mut ext_out_group_targets: BTreeSet<GraphPortRef> = BTreeSet::new();
    let mut int_out_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut int_in_counts: BTreeMap<String, usize> = BTreeMap::new();

    for edge in &graph.edges {
        let from_in = member_set.contains(&edge.from.node_id);
        let to_in = member_set.contains(&edge.to.node_id);
        let is_group_direct =
            (from_in && edge.to.node_id == group_id) || (edge.from.node_id == group_id && to_in);
        if is_group_direct {
            continue;
        }
        match (from_in, to_in) {
            (false, true) => {
                ext_in_member_sources.insert(edge.from.clone());
                ext_in_targets.insert(edge.to.node_id.clone());
            }
            (true, false) => {
                ext_out_member_sources.insert(edge.from.node_id.clone());
                ext_out_member_targets.insert(edge.to.clone());
            }
            (true, true) => {
                *int_out_counts.entry(edge.from.node_id.clone()).or_default() += 1;
                *int_in_counts.entry(edge.to.node_id.clone()).or_default() += 1;
            }
            (false, false) => {
                if edge.to.node_id == group_id && edge.from.node_id != group_id {
                    ext_in_group_sources.insert(edge.from.clone());
                } else if edge.from.node_id == group_id && edge.to.node_id != group_id {
                    ext_out_group_targets.insert(edge.to.clone());
                }
            }
        }
    }

    match group_kind {
        NodeGroupKind::InputEndpoint => {
            if !ext_in_group_sources.is_empty() || !ext_in_targets.is_empty() {
                return Err(format!(
                    "input endpoint group `{group_id}` cannot have incoming edges"
                ));
            }
        }
        NodeGroupKind::OutputEndpoint => {
            if !ext_out_group_targets.is_empty() || !ext_out_member_sources.is_empty() {
                return Err(format!(
                    "output endpoint group `{group_id}` cannot have outgoing edges"
                ));
            }
        }
        NodeGroupKind::Series => {
            if ext_in_targets.len() > 1
                || (!ext_in_group_sources.is_empty()
                    && !ext_in_targets.is_empty()
                    && ext_in_member_sources != ext_in_group_sources)
            {
                return Err(format!(
                    "group `{group_id}` cannot absorb conflicting external input edges"
                ));
            }
            if ext_out_member_sources.len() > 1
                || (!ext_out_group_targets.is_empty()
                    && !ext_out_member_targets.is_empty()
                    && ext_out_group_targets != ext_out_member_targets)
            {
                return Err(format!(
                    "group `{group_id}` cannot absorb conflicting external output edges"
                ));
            }
            if int_out_counts.values().any(|&c| c > 1) || int_in_counts.values().any(|&c| c > 1) {
                return Err(format!(
                    "group `{group_id}` only supports a single serial chain without internal branches"
                ));
            }
        }
        NodeGroupKind::Empty => return Ok(()),
    }

    let mut next_edges = Vec::with_capacity(graph.edges.len());
    let mut seen_pairs: BTreeSet<(GraphPortRef, GraphPortRef)> = BTreeSet::new();

    for mut edge in graph.edges.drain(..) {
        let from_in = member_set.contains(&edge.from.node_id);
        let to_in = member_set.contains(&edge.to.node_id);
        if (from_in && to_in)
            || (from_in && edge.to.node_id == group_id)
            || (edge.from.node_id == group_id && to_in)
        {
            continue;
        }
        if to_in {
            edge.to = GraphPortRef {
                node_id: group_id.to_string(),
                port: "in".to_string(),
            };
        }
        if from_in {
            edge.from = GraphPortRef {
                node_id: group_id.to_string(),
                port: "out".to_string(),
            };
        }
        if seen_pairs.insert((edge.from.clone(), edge.to.clone())) {
            next_edges.push(edge);
        }
    }
    graph.edges = next_edges;
    Ok(())
}

pub(crate) fn insert_node_into_group(
    graph: &mut AudioGraphConfig,
    group_id: &str,
    node_id: &str,
) -> Result<(), String> {
    let node_y = graph
        .nodes
        .iter()
        .find(|n| n.id == node_id)
        .map(|n| n.position.y)
        .ok_or_else(|| format!("graph node `{node_id}` not found"))?;

    let node_pos_y: BTreeMap<String, f32> = graph
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.position.y))
        .collect();

    {
        let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
            return Err(format!("node group `{group_id}` not found"));
        };
        if !group.node_ids.iter().any(|id| id == node_id) {
            let insert_idx = group
                .node_ids
                .iter()
                .position(|existing_id| {
                    node_pos_y
                        .get(existing_id)
                        .is_some_and(|&existing_y| node_y < existing_y)
                })
                .unwrap_or(group.node_ids.len());
            group.node_ids.insert(insert_idx, node_id.to_string());
        }
    }

    rewire_group_edges(graph, group_id)?;

    if let Some(group) = graph.node_groups.iter().find(|g| g.id == group_id).cloned() {
        layout_group_members(&group, &mut graph.nodes);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DropTargetEvaluation {
    Compatible(String),
    Incompatible { group_id: String, reason: String },
}

pub(crate) fn node_group_category(kind: GraphNodeKind) -> Option<NodeGroupKind> {
    match kind {
        GraphNodeKind::Input => Some(NodeGroupKind::InputEndpoint),
        GraphNodeKind::Output => Some(NodeGroupKind::OutputEndpoint),
        GraphNodeKind::Splitter | GraphNodeKind::Mixer => None,
        _ => {
            let (ins, outs) = kind.ports();
            (ins.len() == 1 && outs.len() == 1).then_some(NodeGroupKind::Series)
        }
    }
}

pub(crate) fn derive_group_kind(
    group: &NodeGroupConfig,
    nodes: &[GraphNodeConfig],
) -> NodeGroupKind {
    let node_map: BTreeMap<&str, &GraphNodeConfig> =
        nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    classify_node_group(group, &node_map).unwrap_or(NodeGroupKind::Empty)
}

pub(crate) fn evaluate_group_drop_compatibility_with_groups(
    graph: &AudioGraphConfig,
    group: &NodeGroupConfig,
    node: &GraphNodeConfig,
    channel_groups: &[voxid::config::ChannelGroup],
) -> DropTargetEvaluation {
    let Some(node_cat) = node_group_category(node.kind) else {
        return DropTargetEvaluation::Incompatible {
            group_id: group.id.clone(),
            reason: format!(
                "node `{}` ({}) cannot be placed in a node group",
                node.id,
                node.kind.display_name()
            ),
        };
    };

    let node_map: BTreeMap<&str, &GraphNodeConfig> =
        graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let group_kind = match classify_node_group(group, &node_map) {
        Ok(k) => k,
        Err(err) => {
            return DropTargetEvaluation::Incompatible {
                group_id: group.id.clone(),
                reason: err.to_string(),
            };
        }
    };

    // Endpoint-origin empty groups (registered in `VoxidConfig::groups`) reject DSP nodes
    // and opposite-direction endpoints (root ADR 0196, invariant I6).
    if group_kind == NodeGroupKind::Empty
        && let Some(cg) = channel_groups.iter().find(|cg| cg.id == group.id)
    {
        let expected_cat = if cg.kind.is_output() {
            NodeGroupKind::OutputEndpoint
        } else {
            NodeGroupKind::InputEndpoint
        };
        if node_cat != expected_cat {
            return DropTargetEvaluation::Incompatible {
                group_id: group.id.clone(),
                reason: format!(
                    "endpoint-origin empty group `{}` ({expected_cat:?}) cannot accept node `{}` ({node_cat:?})",
                    group.id, node.id
                ),
            };
        }
    }

    match (group_kind, node_cat) {
        (NodeGroupKind::Empty, NodeGroupKind::InputEndpoint) => {
            let has_incoming = graph
                .edges
                .iter()
                .any(|e| e.to.node_id == group.id && e.from.node_id != group.id);
            if has_incoming {
                DropTargetEvaluation::Incompatible {
                    group_id: group.id.clone(),
                    reason: format!(
                        "empty group `{}` already has incoming edges and cannot accept Input node `{}`",
                        group.id, node.id
                    ),
                }
            } else {
                DropTargetEvaluation::Compatible(group.id.clone())
            }
        }
        (NodeGroupKind::Empty, NodeGroupKind::OutputEndpoint) => {
            let has_outgoing = graph
                .edges
                .iter()
                .any(|e| e.from.node_id == group.id && e.to.node_id != group.id);
            if has_outgoing {
                DropTargetEvaluation::Incompatible {
                    group_id: group.id.clone(),
                    reason: format!(
                        "empty group `{}` already has outgoing edges and cannot accept Output node `{}`",
                        group.id, node.id
                    ),
                }
            } else {
                DropTargetEvaluation::Compatible(group.id.clone())
            }
        }
        (NodeGroupKind::Empty, NodeGroupKind::Series) => {
            DropTargetEvaluation::Compatible(group.id.clone())
        }
        (g, n) if g == n => DropTargetEvaluation::Compatible(group.id.clone()),
        (g, n) => DropTargetEvaluation::Incompatible {
            group_id: group.id.clone(),
            reason: format!(
                "group `{}` ({g:?}) cannot accept node `{}` ({n:?})",
                group.id, node.id
            ),
        },
    }
}

pub(crate) fn rects_intersect(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 + a.2 >= b.0 && a.0 <= b.0 + b.2 && a.1 + a.3 >= b.1 && a.1 <= b.1 + b.3
}

pub(crate) fn point_in_rect(px: f32, py: f32, rect: (f32, f32, f32, f32)) -> bool {
    px >= rect.0 && px <= rect.0 + rect.2 && py >= rect.1 && py <= rect.1 + rect.3
}

pub(crate) fn node_world_rect(node: &GraphNodeConfig, in_group: bool) -> (f32, f32, f32, f32) {
    (
        node.position.x,
        node.position.y,
        NODE_WIDTH,
        node_card_height_for_group_state(node, in_group),
    )
}

pub(crate) fn evaluate_drop_target_group_at_with_groups(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
    pointer_world: Option<(f32, f32)>,
    scale: f32,
    channel_groups: &[voxid::config::ChannelGroup],
) -> Option<DropTargetEvaluation> {
    let node = graph.nodes.iter().find(|n| n.id == node_id)?;

    let existing_group_id = graph
        .node_groups
        .iter()
        .find(|g| g.node_ids.iter().any(|id| id == node_id))
        .map(|g| g.id.as_str());

    let target_group = if let Some((px_w, py_w)) = pointer_world {
        let tol = GROUP_DROP_EDGE_TOLERANCE_PX / scale.max(0.1);
        let mut best: Option<(f32, &NodeGroupConfig)> = None;
        for group in &graph.node_groups {
            if existing_group_id == Some(group.id.as_str()) {
                continue;
            }
            let Some((gx, gy, gw, gh)) = compute_group_bounds(group, &graph.nodes) else {
                continue;
            };
            if !point_in_rect(
                px_w,
                py_w,
                (gx - tol, gy - tol, gw + 2.0 * tol, gh + 2.0 * tol),
            ) {
                continue;
            }
            let g_cx = gx + gw * 0.5;
            let g_cy = gy + gh * 0.5;
            let dx = px_w - g_cx;
            let dy = py_w - g_cy;
            let dist_sq = dx * dx + dy * dy;
            if best
                .as_ref()
                .is_none_or(|(best_dist, _)| dist_sq < *best_dist)
            {
                best = Some((dist_sq, group));
            }
        }
        best.map(|(_, g)| g)?
    } else {
        let node_rect = node_world_rect(node, existing_group_id.is_some());

        let still_inside_orig = if let Some(gid) = existing_group_id {
            let prev = prev_graph?;
            let prev_bounds = prev
                .node_groups
                .iter()
                .find(|g| g.id == gid)
                .and_then(|g| compute_group_bounds(g, &prev.nodes));
            prev_bounds.is_some_and(|b| rects_intersect(node_rect, b))
        } else {
            false
        };

        let node_cx = node_rect.0 + node_rect.2 * 0.5;
        let node_cy = node_rect.1 + node_rect.3 * 0.5;

        let mut best: Option<(f32, &NodeGroupConfig)> = None;
        for group in &graph.node_groups {
            if existing_group_id == Some(group.id.as_str()) {
                continue;
            }
            let Some((gx, gy, gw, gh)) = compute_group_bounds(group, &graph.nodes) else {
                continue;
            };
            if !rects_intersect(node_rect, (gx, gy, gw, gh)) {
                continue;
            }
            if existing_group_id.is_some()
                && still_inside_orig
                && !point_in_rect(node_cx, node_cy, (gx, gy, gw, gh))
            {
                continue;
            }
            let g_cx = gx + gw * 0.5;
            let g_cy = gy + gh * 0.5;
            let dx = node_cx - g_cx;
            let dy = node_cy - g_cy;
            let dist_sq = dx * dx + dy * dy;
            if best
                .as_ref()
                .is_none_or(|(best_dist, _)| dist_sq < *best_dist)
            {
                best = Some((dist_sq, group));
            }
        }
        best.map(|(_, g)| g)?
    };

    Some(evaluate_group_drop_compatibility_with_groups(
        graph,
        target_group,
        node,
        channel_groups,
    ))
}

#[cfg(test)]
pub(crate) fn evaluate_drop_target_group_at(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
    pointer_world: Option<(f32, f32)>,
    scale: f32,
) -> Option<DropTargetEvaluation> {
    evaluate_drop_target_group_at_with_groups(graph, prev_graph, node_id, pointer_world, scale, &[])
}

#[cfg(test)]
pub(crate) fn find_drop_target_group_id_at(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
    pointer_world: Option<(f32, f32)>,
    scale: f32,
) -> Option<String> {
    match evaluate_drop_target_group_at(graph, prev_graph, node_id, pointer_world, scale) {
        Some(DropTargetEvaluation::Compatible(id)) => Some(id),
        Some(DropTargetEvaluation::Incompatible { .. }) | None => None,
    }
}

#[cfg(test)]
pub(crate) fn find_drop_target_group_id(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
) -> Option<String> {
    find_drop_target_group_id_at(graph, prev_graph, node_id, None, 1.0)
}

/// Non-color text badge summarizing a node group frame's active state (root ADR 0198).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GroupStateBadge {
    pub label: &'static str,
    pub tone: BadgeTone,
}

/// Returns the non-color status badge for a node group frame (root ADR 0198).
///
/// An OFF group gets no badge: its header toggle already reads `OFF` (root ADR 0231).
#[must_use]
pub(crate) fn group_frame_state_badge(
    drop_eval: Option<&DropTargetEvaluation>,
    group: &NodeGroupConfig,
) -> Option<GroupStateBadge> {
    if let Some(eval) = drop_eval {
        match eval {
            DropTargetEvaluation::Compatible(id) if id == &group.id => {
                return Some(GroupStateBadge {
                    label: "DROP OK",
                    tone: BadgeTone::Success,
                });
            }
            DropTargetEvaluation::Incompatible { group_id, .. } if group_id == &group.id => {
                return Some(GroupStateBadge {
                    label: "INCOMPATIBLE",
                    tone: BadgeTone::Danger,
                });
            }
            _ => {}
        }
    }
    if group.enabled && group.bypass {
        Some(GroupStateBadge {
            label: "BYP",
            tone: BadgeTone::Warning,
        })
    } else {
        None
    }
}

/// Drop feedback for the frame currently under a dragged node (root ADR 0231).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameDropState {
    Compatible,
    Incompatible,
}

/// Border color and width shared by node cards and group frames (root ADR 0231).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EndpointFrameBorder {
    pub color: u32,
    pub width_px: f32,
}

/// Returns the drop feedback of `drop_eval` when it targets `group_id` (root ADR 0231).
#[must_use]
pub(crate) fn group_frame_drop_state(
    drop_eval: Option<&DropTargetEvaluation>,
    group_id: &str,
) -> Option<FrameDropState> {
    match drop_eval? {
        DropTargetEvaluation::Compatible(id) if id == group_id => Some(FrameDropState::Compatible),
        DropTargetEvaluation::Incompatible { group_id: id, .. } if id == group_id => {
            Some(FrameDropState::Incompatible)
        }
        _ => None,
    }
}

/// Frame border rule in priority order: drop feedback, selection, then the endpoint's own ON/OFF
/// state (root ADR 0231).
#[must_use]
pub(crate) fn endpoint_frame_border(
    drop: Option<FrameDropState>,
    is_selected: bool,
    enabled: bool,
) -> EndpointFrameBorder {
    let (color, width_px) = match (drop, is_selected, enabled) {
        (Some(FrameDropState::Compatible), ..) => (ACCENT_GREEN, 2.0),
        (Some(FrameDropState::Incompatible), ..) => (ACCENT_RED, 2.0),
        (None, true, _) => (ACCENT_AMBER, 2.0),
        (None, false, true) => (ACCENT_BLUE, 1.0),
        (None, false, false) => (BORDER_SUBTLE, 1.0),
    };
    EndpointFrameBorder { color, width_px }
}

pub(crate) fn reorder_group_members_by_y(
    graph: &mut AudioGraphConfig,
    group_id: &str,
) -> Result<(), String> {
    let node_pos_y: BTreeMap<String, f32> = graph
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.position.y))
        .collect();
    {
        let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
            return Err(format!("node group `{group_id}` not found"));
        };
        group.node_ids.sort_by(|a, b| {
            let ya = node_pos_y.get(a).copied().unwrap_or(0.0);
            let yb = node_pos_y.get(b).copied().unwrap_or(0.0);
            ya.total_cmp(&yb).then_with(|| a.cmp(b))
        });
    }
    if let Some(group) = graph.node_groups.iter().find(|g| g.id == group_id).cloned() {
        layout_group_members(&group, &mut graph.nodes);
    }
    Ok(())
}

/// Estimates the rendered height (px) of a vertical context menu with `item_count` button rows.
pub(crate) const fn context_menu_height_for_items(item_count: usize) -> f32 {
    let gaps = if item_count > 1 {
        (item_count - 1) as f32 * CONTEXT_MENU_ITEM_GAP_PX
    } else {
        0.0
    };
    CONTEXT_MENU_CHROME_Y_PX + item_count as f32 * CONTEXT_MENU_ITEM_HEIGHT_PX + gaps
}

/// Counts the menu rows rendered inside `node-context-menu` for a given node state.
pub(crate) fn node_context_menu_item_count(
    in_group: bool,
    has_selection: bool,
    compatible_group_count: usize,
) -> usize {
    // Base rows: Edit Parameters, Enable/Disable, Move Left/Right/Up/Down, Delete Node.
    let base = 7;
    let bypass_row = usize::from(!in_group);
    let group_sel_row = usize::from(has_selection);
    let remove_row = usize::from(in_group);
    base + bypass_row + group_sel_row + remove_row + compatible_group_count
}

/// Estimates the rendered height (px) of `node-context-menu` for the given node state.
pub(crate) fn node_context_menu_height(
    in_group: bool,
    has_selection: bool,
    compatible_group_count: usize,
) -> f32 {
    context_menu_height_for_items(node_context_menu_item_count(
        in_group,
        has_selection,
        compatible_group_count,
    ))
}

/// Returns `(group_id, group_name)` pairs for groups compatible with adding/moving `node_id`.
pub(crate) fn compatible_groups_for_node_menu(
    graph: &AudioGraphConfig,
    channel_groups: &[voxid::config::ChannelGroup],
    node_id: &str,
    member_group_id: Option<&str>,
) -> Vec<(String, String)> {
    let Some(node_ref) = graph.nodes.iter().find(|n| n.id == node_id) else {
        return Vec::new();
    };
    graph
        .node_groups
        .iter()
        .filter(|g| member_group_id != Some(g.id.as_str()))
        .filter(|g| {
            matches!(
                evaluate_group_drop_compatibility_with_groups(graph, g, node_ref, channel_groups),
                DropTargetEvaluation::Compatible(_)
            )
        })
        .map(|g| (g.id.clone(), g.name.clone()))
        .collect()
}

/// Positions context menu coordinates `(raw_x, raw_y)` inside the canvas bounds,
/// flipping above/left of the pointer when extending past the bottom/right edges.
pub fn clamp_context_menu_position(
    raw_x: f32,
    raw_y: f32,
    canvas_w: f32,
    canvas_h: f32,
    menu_w: f32,
    menu_h: f32,
) -> (f32, f32) {
    const MARGIN: f32 = 4.0;
    let cw = if canvas_w.is_finite() {
        canvas_w.max(0.0)
    } else {
        0.0
    };
    let ch = if canvas_h.is_finite() {
        canvas_h.max(0.0)
    } else {
        0.0
    };
    let mw = if menu_w.is_finite() {
        menu_w.max(0.0)
    } else {
        0.0
    };
    let mh = if menu_h.is_finite() {
        menu_h.max(0.0)
    } else {
        0.0
    };
    let max_x = (cw - mw - MARGIN).max(MARGIN);
    let max_y = (ch - mh - MARGIN).max(MARGIN);
    let x = if raw_x.is_finite() {
        let candidate = if raw_x + mw + MARGIN > cw {
            raw_x - mw
        } else {
            raw_x
        };
        candidate.clamp(MARGIN, max_x)
    } else {
        MARGIN
    };
    let y = if raw_y.is_finite() {
        let candidate = if raw_y + mh + MARGIN > ch {
            raw_y - mh
        } else {
            raw_y
        };
        candidate.clamp(MARGIN, max_y)
    } else {
        MARGIN
    };
    (x, y)
}

/// Single-input/single-output intermediate node kinds that can be inserted
/// directly onto an existing edge via the edge context menu (ADR 0051).
pub const INSERTABLE_EDGE_NODE_KINDS: [GraphNodeKind; 11] = [
    GraphNodeKind::GainPan,
    GraphNodeKind::Delay,
    GraphNodeKind::NoiseGate,
    GraphNodeKind::NoiseSuppressor,
    GraphNodeKind::Equalizer,
    GraphNodeKind::Compressor,
    GraphNodeKind::Limiter,
    GraphNodeKind::VoiceConversion,
    GraphNodeKind::VoiceProfile,
    GraphNodeKind::Reverb,
    GraphNodeKind::VoiceIsolation,
];

/// Result of computing an edge node insertion without mutating engine state.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeInsertPlan {
    pub prev_graph: AudioGraphConfig,
    pub next_graph: AudioGraphConfig,
    pub new_node_id: String,
}

pub(crate) fn default_intermediate_node_params(
    kind: GraphNodeKind,
) -> BTreeMap<String, toml::Value> {
    let mut params = BTreeMap::new();
    match kind {
        GraphNodeKind::GainPan => {
            params.insert("gain_db".to_string(), toml::Value::Float(0.0));
            params.insert("pan".to_string(), toml::Value::Float(0.0));
        }
        GraphNodeKind::Delay => {
            params.insert("delay_ms".to_string(), toml::Value::Float(0.0));
        }
        GraphNodeKind::Compressor => {
            params.insert("threshold_db".to_string(), toml::Value::Float(-18.0));
            params.insert("ratio".to_string(), toml::Value::Float(4.0));
            params.insert("attack_ms".to_string(), toml::Value::Float(10.0));
            params.insert("release_ms".to_string(), toml::Value::Float(100.0));
            params.insert("makeup_db".to_string(), toml::Value::Float(0.0));
        }
        GraphNodeKind::Limiter => {
            params.insert("ceiling_db".to_string(), toml::Value::Float(-1.0));
            params.insert("release_ms".to_string(), toml::Value::Float(50.0));
        }
        GraphNodeKind::NoiseGate => {
            params.insert("threshold_db".to_string(), toml::Value::Float(-40.0));
            params.insert("attack_ms".to_string(), toml::Value::Float(2.0));
            params.insert("release_ms".to_string(), toml::Value::Float(100.0));
        }
        GraphNodeKind::Equalizer => {
            params.insert("low_gain_db".to_string(), toml::Value::Float(0.0));
            params.insert("mid_gain_db".to_string(), toml::Value::Float(0.0));
            params.insert("high_gain_db".to_string(), toml::Value::Float(0.0));
        }
        GraphNodeKind::BinauralPanner => {
            params.insert("azimuth_deg".to_string(), toml::Value::Float(0.0));
            params.insert("elevation_deg".to_string(), toml::Value::Float(0.0));
            params.insert("distance_m".to_string(), toml::Value::Float(1.0));
            params.insert("reference_yaw_deg".to_string(), toml::Value::Float(0.0));
            params.insert(
                "binaural_mode".to_string(),
                toml::Value::String(BinauralMode::ItdIld.as_str().to_string()),
            );
        }
        GraphNodeKind::Reverb => {
            params.insert("room_size".to_string(), toml::Value::Float(0.5));
            params.insert("damping".to_string(), toml::Value::Float(0.5));
            params.insert("pre_delay_ms".to_string(), toml::Value::Float(10.0));
            params.insert("low_cut_hz".to_string(), toml::Value::Float(80.0));
            params.insert("stereo_width".to_string(), toml::Value::Float(1.0));
            params.insert("mix_pct".to_string(), toml::Value::Float(25.0));
        }
        GraphNodeKind::VoiceIsolation => {
            params = VoiceIsolationPreset::Standard.to_params_map(0.0);
        }
        _ => {}
    }
    params
}

pub(crate) fn make_intermediate_node(
    kind: GraphNodeKind,
    seq: u32,
    position: NodePosition,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: format!("node-{}-{seq}", kind_slug(kind)),
        kind,
        label: Some(format!("{} {seq}", kind.display_name())),
        device_id: None,
        enabled: true,
        bypass: false,
        position,
        params: default_intermediate_node_params(kind),
    }
}

/// Builds a new `AudioGraphConfig` by replacing edge `from -> to` with
/// `from -> new_node.in` and `new_node.out -> to`, inheriting `enabled`.
pub fn build_graph_with_inserted_node(
    graph: &AudioGraphConfig,
    from: &GraphPortRef,
    to: &GraphPortRef,
    new_node: GraphNodeConfig,
) -> Result<AudioGraphConfig, String> {
    let (in_ports, out_ports) = new_node.kind.ports();
    if !in_ports.contains(&"in") || !out_ports.contains(&"out") {
        return Err(format!(
            "node kind {:?} does not have single `in`/`out` ports",
            new_node.kind
        ));
    }

    let mut next = graph.clone();
    let Some(edge_idx) = next
        .edges
        .iter()
        .position(|e| &e.from == from && &e.to == to)
    else {
        return Err(format!(
            "edge `{}:{}` -> `{}:{}` not found",
            from.node_id, from.port, to.node_id, to.port
        ));
    };
    let removed = next.edges.remove(edge_idx);

    let new_node_id = new_node.id.clone();
    if next.nodes.iter().any(|n| n.id == new_node_id) {
        return Err(format!("duplicate node id `{new_node_id}`"));
    }

    next.nodes.push(new_node);
    next.edges.push(GraphEdgeConfig {
        from: from.clone(),
        to: GraphPortRef {
            node_id: new_node_id.clone(),
            port: "in".to_string(),
        },
        enabled: removed.enabled,
    });
    next.edges.push(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: new_node_id,
            port: "out".to_string(),
        },
        to: to.clone(),
        enabled: removed.enabled,
    });
    Ok(next)
}

/// ドラッグ移動やスナップの対象となるキャンバス上の端点種別。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EndpointDragTarget {
    Node(String),
    Group(String),
}

/// 共通ポートチップの入出力方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PortChipDirection {
    Input,
    Output,
}

/// ノード ID またはグループ ID からワールド座標の矩形 `(x, y, width, height)` を返す。
pub fn endpoint_bounds_world(
    graph: &AudioGraphConfig,
    endpoint_id: &str,
) -> Option<(f32, f32, f32, f32)> {
    if let Some(node) = graph.nodes.iter().find(|n| n.id == endpoint_id) {
        let in_group = is_node_in_any_group(&node.id, &graph.node_groups);
        return Some((
            node.position.x,
            node.position.y,
            NODE_WIDTH,
            node_card_height_for_group_state(node, in_group),
        ));
    }
    graph
        .node_groups
        .iter()
        .find(|g| g.id == endpoint_id)
        .and_then(|group| compute_group_bounds(group, &graph.nodes))
}

pub(crate) fn endpoint_position(
    graph: &AudioGraphConfig,
    target: &EndpointDragTarget,
) -> Option<NodePosition> {
    match target {
        EndpointDragTarget::Node(id) => {
            graph.nodes.iter().find(|n| &n.id == id).map(|n| n.position)
        }
        EndpointDragTarget::Group(id) => graph
            .node_groups
            .iter()
            .find(|g| &g.id == id)
            .map(|g| g.position),
    }
}

/// Computes the before/after `AudioGraphConfig` snapshots for inserting a node
/// of `kind` onto the edge `from -> to` at the grid-snapped midpoint.
pub fn compute_insert_node_on_edge(
    graph: &AudioGraphConfig,
    from: &GraphPortRef,
    to: &GraphPortRef,
    kind: GraphNodeKind,
    seq: u32,
) -> Result<EdgeInsertPlan, String> {
    let (fx, fy, _, _) = endpoint_bounds_world(graph, &from.node_id)
        .ok_or_else(|| format!("source endpoint `{}` not found", from.node_id))?;
    let (tx, ty, _, _) = endpoint_bounds_world(graph, &to.node_id)
        .ok_or_else(|| format!("target endpoint `{}` not found", to.node_id))?;

    let raw = NodePosition {
        x: (fx + tx) * 0.5,
        y: (fy + ty) * 0.5,
    };
    let (snapped, _, _) = snap_endpoint_position(raw, None, graph);
    let new_node = make_intermediate_node(kind, seq, snapped);
    let new_node_id = new_node.id.clone();
    let next_graph = build_graph_with_inserted_node(graph, from, to, new_node)?;

    Ok(EdgeInsertPlan {
        prev_graph: graph.clone(),
        next_graph,
        new_node_id,
    })
}

/// Returns `true` if `node_id` belongs to any group in `node_groups`.
#[must_use]
pub fn is_node_in_any_group(node_id: &str, node_groups: &[NodeGroupConfig]) -> bool {
    node_groups
        .iter()
        .any(|group| group.node_ids.iter().any(|id| id == node_id))
}

/// Computes the rendered height of a node card, omitting the port row when `in_group` is `true`.
#[must_use]
pub fn node_card_height_for_group_state(node: &GraphNodeConfig, in_group: bool) -> f32 {
    let badge_h = if dsp_node_param_summary(node).is_some() {
        NODE_PARAM_BADGE_HEIGHT
    } else {
        0.0
    };
    let ports_h = if in_group {
        0.0
    } else {
        let (in_ports, out_ports) = node.kind.ports();
        let port_rows = in_ports.len().max(out_ports.len()).max(1) as f32;
        NODE_PORTS_PADDING_Y + port_rows * WCAG_TARGET_MIN_PX + (port_rows - 1.0) * PORT_ROW_GAP_Y
    };
    NODE_CARD_BORDER_Y + NODE_CARD_HEADER_HEIGHT + badge_h + ports_h + NODE_CARD_HEIGHT_MARGIN
}

/// Conservative upper-bound rendered height of a node card in canvas world pixels (ADR 0065).
#[must_use]
pub fn node_card_height(node: &GraphNodeConfig) -> f32 {
    node_card_height_for_group_state(node, false)
}

pub(crate) fn ceil_to_grid(value: f32, grid: f32) -> f32 {
    (value / grid).ceil() * grid
}

/// Applies a non-overlapping layered layout to `graph`, treating groups as
/// single topological endpoints and aligning group members inside each group
/// (ADR 0045, ADR 0065, ADR 0120). Returns `true` if any node or group position changed.
pub fn apply_auto_align_layout(graph: &mut AudioGraphConfig) -> bool {
    if graph.nodes.is_empty() && graph.node_groups.is_empty() {
        return false;
    }

    let prev_node_positions: Vec<NodePosition> = graph.nodes.iter().map(|n| n.position).collect();
    let prev_group_positions: Vec<NodePosition> =
        graph.node_groups.iter().map(|g| g.position).collect();

    let mut normalized_nodes = graph.nodes.clone();
    for group in &graph.node_groups {
        layout_group_members(group, &mut normalized_nodes);
    }

    let node_map: BTreeMap<&str, &GraphNodeConfig> =
        graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let group_kinds: BTreeMap<&str, NodeGroupKind> = graph
        .node_groups
        .iter()
        .map(|g| {
            (
                g.id.as_str(),
                classify_node_group(g, &node_map).unwrap_or(NodeGroupKind::Empty),
            )
        })
        .collect();

    let mut mid_ids: BTreeSet<&str> = BTreeSet::new();
    for node in &graph.nodes {
        if !is_node_in_any_group(&node.id, &graph.node_groups)
            && !matches!(node.kind, GraphNodeKind::Input | GraphNodeKind::Output)
        {
            mid_ids.insert(node.id.as_str());
        }
    }
    for group in &graph.node_groups {
        let kind = group_kinds
            .get(group.id.as_str())
            .copied()
            .unwrap_or(NodeGroupKind::Empty);
        if matches!(kind, NodeGroupKind::Empty | NodeGroupKind::Series) {
            mid_ids.insert(group.id.as_str());
        }
    }

    let mut mid_col: BTreeMap<&str, usize> = mid_ids.iter().map(|&id| (id, 1)).collect();
    let mut indegree: BTreeMap<&str, usize> = mid_ids.iter().map(|&id| (id, 0)).collect();
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();

    for edge in &graph.edges {
        let from = edge.from.node_id.as_str();
        let to = edge.to.node_id.as_str();
        if from == to || !mid_ids.contains(from) || !mid_ids.contains(to) {
            continue;
        }
        adj.entry(from).or_default().push(to);
        if let Some(deg) = indegree.get_mut(to) {
            *deg += 1;
        }
    }

    let mut queue: VecDeque<&str> = indegree
        .iter()
        .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
        .collect();
    while let Some(u) = queue.pop_front() {
        let u_col = mid_col.get(u).copied().unwrap_or(1);
        if let Some(neighbors) = adj.get(u) {
            for &v in neighbors {
                let target_col = u_col + 1;
                if let Some(v_col) = mid_col.get_mut(v)
                    && target_col > *v_col
                {
                    *v_col = target_col;
                }
                if let Some(deg) = indegree.get_mut(v) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        queue.push_back(v);
                    }
                }
            }
        }
    }

    let max_mid_col = mid_col.values().copied().max().unwrap_or(0);
    let output_col = max_mid_col + 1;

    enum AlignEndpointKind {
        Node(usize),
        Group(usize),
    }
    struct AlignEndpoint<'a> {
        id: &'a str,
        current_y: f32,
        width: f32,
        height: f32,
        kind: AlignEndpointKind,
    }

    let mut endpoints: Vec<AlignEndpoint<'_>> = Vec::new();
    let mut id_to_ep: BTreeMap<&str, usize> = BTreeMap::new();
    let mut columns: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, node) in graph.nodes.iter().enumerate() {
        if is_node_in_any_group(&node.id, &graph.node_groups) {
            continue;
        }
        let col = match node.kind {
            GraphNodeKind::Input => 0,
            GraphNodeKind::Output => output_col,
            _ => mid_col.get(node.id.as_str()).copied().unwrap_or(1),
        };
        let ep_idx = endpoints.len();
        id_to_ep.insert(node.id.as_str(), ep_idx);
        endpoints.push(AlignEndpoint {
            id: node.id.as_str(),
            current_y: node.position.y,
            width: NODE_WIDTH,
            height: node_card_height(node),
            kind: AlignEndpointKind::Node(idx),
        });
        columns.entry(col).or_default().push(ep_idx);
    }
    for (idx, group) in graph.node_groups.iter().enumerate() {
        let col = match group_kinds
            .get(group.id.as_str())
            .copied()
            .unwrap_or(NodeGroupKind::Empty)
        {
            NodeGroupKind::InputEndpoint => 0,
            NodeGroupKind::OutputEndpoint => output_col,
            NodeGroupKind::Empty | NodeGroupKind::Series => {
                mid_col.get(group.id.as_str()).copied().unwrap_or(1)
            }
        };
        let (_, _, width, height) = compute_group_bounds(group, &normalized_nodes).unwrap_or((
            group.position.x,
            group.position.y,
            GROUP_EMPTY_WIDTH,
            GROUP_EMPTY_HEIGHT,
        ));
        let ep_idx = endpoints.len();
        id_to_ep.insert(group.id.as_str(), ep_idx);
        endpoints.push(AlignEndpoint {
            id: group.id.as_str(),
            current_y: group.position.y,
            width,
            height,
            kind: AlignEndpointKind::Group(idx),
        });
        columns.entry(col).or_default().push(ep_idx);
    }

    let max_col = columns.keys().copied().max().unwrap_or(0);
    let mut col_x = vec![AUTO_ALIGN_START_X; max_col + 1];
    for c in 0..max_col {
        let max_w = columns
            .get(&c)
            .into_iter()
            .flatten()
            .map(|&ep_idx| endpoints[ep_idx].width)
            .fold(0.0_f32, f32::max);
        let step = AUTO_ALIGN_COL_PITCH_X.max(max_w + AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX);
        col_x[c + 1] = ceil_to_grid(col_x[c] + step, NODE_GRID_SNAP_PX);
    }

    let mut col_ep_indices: Vec<Vec<usize>> = vec![Vec::new(); max_col + 1];
    let mut ep_col = vec![0usize; endpoints.len()];
    let mut ep_y = vec![AUTO_ALIGN_START_Y; endpoints.len()];

    let restack_column =
        |col_indices: &[usize], endpoints: &[AlignEndpoint<'_>], ep_y: &mut [f32]| {
            let mut y = AUTO_ALIGN_START_Y;
            for &ep_idx in col_indices {
                ep_y[ep_idx] = y;
                let y_raw = y + endpoints[ep_idx].height + AUTO_ALIGN_MIN_VERTICAL_GAP_PX;
                y = ceil_to_grid(y_raw, NODE_GRID_SNAP_PX);
            }
        };

    for (col, mut ep_indices) in columns {
        ep_indices.sort_by(|&a, &b| {
            endpoints[a]
                .current_y
                .total_cmp(&endpoints[b].current_y)
                .then_with(|| endpoints[a].id.cmp(endpoints[b].id))
        });
        for &ep_idx in &ep_indices {
            ep_col[ep_idx] = col;
        }
        restack_column(&ep_indices, &endpoints, &mut ep_y);
        col_ep_indices[col] = ep_indices;
    }

    let mut incoming: Vec<Vec<usize>> = vec![Vec::new(); endpoints.len()];
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); endpoints.len()];
    let mut skip_edges: Vec<(usize, usize)> = Vec::new();
    for edge in &graph.edges {
        let (Some(&u), Some(&v)) = (
            id_to_ep.get(edge.from.node_id.as_str()),
            id_to_ep.get(edge.to.node_id.as_str()),
        ) else {
            continue;
        };
        if ep_col[u] < ep_col[v] {
            incoming[v].push(u);
            outgoing[u].push(v);
            if ep_col[v] - ep_col[u] > 1 {
                skip_edges.push((u, v));
            }
        }
    }

    let barycenter_sort_col = |col_indices: &mut Vec<usize>,
                               neighbors: &[Vec<usize>],
                               endpoints: &[AlignEndpoint<'_>],
                               ep_y: &mut [f32]|
     -> bool {
        if col_indices.len() <= 1 {
            return false;
        }
        let mut keyed: Vec<(f32, usize, usize)> = col_indices
            .iter()
            .enumerate()
            .map(|(pos, &ep_idx)| {
                let ns = &neighbors[ep_idx];
                let key = if ns.is_empty() {
                    ep_y[ep_idx]
                } else {
                    ns.iter().map(|&n| ep_y[n]).sum::<f32>() / ns.len() as f32
                };
                (key, pos, ep_idx)
            })
            .collect();
        keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let new_order: Vec<usize> = keyed.into_iter().map(|(_, _, ep_idx)| ep_idx).collect();
        if new_order == *col_indices {
            return false;
        }
        *col_indices = new_order;
        restack_column(col_indices, endpoints, ep_y);
        true
    };

    let shift_column_endpoint_down = |col_indices: &[usize],
                                      target_pos: usize,
                                      min_y: f32,
                                      endpoints: &[AlignEndpoint<'_>],
                                      ep_y: &mut [f32]|
     -> f32 {
        let new_y = ceil_to_grid(min_y, NODE_GRID_SNAP_PX);
        let target_idx = col_indices[target_pos];
        if new_y <= ep_y[target_idx] {
            return 0.0;
        }
        let mut moved = new_y - ep_y[target_idx];
        ep_y[target_idx] = new_y;
        for k in (target_pos + 1)..col_indices.len() {
            let prev_idx = col_indices[k - 1];
            let curr_idx = col_indices[k];
            let min_next = ceil_to_grid(
                ep_y[prev_idx] + endpoints[prev_idx].height + AUTO_ALIGN_MIN_VERTICAL_GAP_PX,
                NODE_GRID_SNAP_PX,
            );
            if ep_y[curr_idx] < min_next {
                moved += min_next - ep_y[curr_idx];
                ep_y[curr_idx] = min_next;
            }
        }
        moved
    };

    let port_offset = NODE_HEADER_HEIGHT + 12.0;
    for _iter in 0..4 {
        let prev_y = ep_y.clone();
        let mut any_reordered = false;
        for _pass in 0..2 {
            for col_indices in col_ep_indices.iter_mut().skip(1) {
                any_reordered |= barycenter_sort_col(col_indices, &incoming, &endpoints, &mut ep_y);
            }
            for col_indices in col_ep_indices.iter_mut().take(max_col).rev() {
                any_reordered |= barycenter_sort_col(col_indices, &outgoing, &endpoints, &mut ep_y);
            }
        }
        if any_reordered {
            for col_indices in &col_ep_indices {
                restack_column(col_indices, &endpoints, &mut ep_y);
            }
        }

        for &(u, v) in &skip_edges {
            let from_col = ep_col[u];
            let to_col = ep_col[v];
            let port_y_u = ep_y[u] + port_offset;
            let port_y_v = ep_y[v] + port_offset;
            let band_min = port_y_u.min(port_y_v) - EDGE_AVOID_MARGIN_PX;
            let band_max = port_y_u.max(port_y_v) + EDGE_AVOID_MARGIN_PX;

            let mut max_w_bottom: Option<f32> = None;
            for col_indices in &col_ep_indices[(from_col + 1)..to_col] {
                for &w in col_indices {
                    let wy = ep_y[w];
                    let wh = endpoints[w].height;
                    if wy < band_max && wy + wh > band_min {
                        max_w_bottom = Some(max_w_bottom.map_or(wy + wh, |m| m.max(wy + wh)));
                    }
                }
            }
            let Some(w_bottom) = max_w_bottom else {
                continue;
            };

            let mut ep_y_a = ep_y.clone();
            let mut cost_a = 0.0_f32;
            for col_indices in &col_ep_indices[(from_col + 1)..to_col] {
                if let Some(pos) = col_indices.iter().position(|&w| {
                    let wy = ep_y_a[w];
                    let wh = endpoints[w].height;
                    wy < band_max && wy + wh > band_min
                }) {
                    cost_a += shift_column_endpoint_down(
                        col_indices,
                        pos,
                        band_max,
                        &endpoints,
                        &mut ep_y_a,
                    );
                }
            }

            let mut ep_y_b = ep_y.clone();
            let min_ep_y = w_bottom + EDGE_AVOID_MARGIN_PX - port_offset;
            let mut cost_b = 0.0_f32;
            if let Some(pos_u) = col_ep_indices[from_col].iter().position(|&x| x == u) {
                cost_b += shift_column_endpoint_down(
                    &col_ep_indices[from_col],
                    pos_u,
                    min_ep_y,
                    &endpoints,
                    &mut ep_y_b,
                );
            }
            if let Some(pos_v) = col_ep_indices[to_col].iter().position(|&x| x == v) {
                cost_b += shift_column_endpoint_down(
                    &col_ep_indices[to_col],
                    pos_v,
                    min_ep_y,
                    &endpoints,
                    &mut ep_y_b,
                );
            }

            ep_y = if cost_a <= cost_b { ep_y_a } else { ep_y_b };
        }

        if ep_y
            .iter()
            .zip(&prev_y)
            .all(|(a, b)| (a - b).abs() <= f32::EPSILON)
        {
            break;
        }
    }

    let mut node_updates: Vec<(usize, NodePosition)> = Vec::new();
    let mut group_updates: Vec<(usize, NodePosition)> = Vec::new();
    for (col, ep_indices) in col_ep_indices.iter().enumerate() {
        let x = col_x[col];
        for &ep_idx in ep_indices {
            let pos = NodePosition { x, y: ep_y[ep_idx] };
            match endpoints[ep_idx].kind {
                AlignEndpointKind::Node(idx) => node_updates.push((idx, pos)),
                AlignEndpointKind::Group(idx) => group_updates.push((idx, pos)),
            }
        }
    }

    for (idx, pos) in node_updates {
        graph.nodes[idx].position = pos;
    }
    for (idx, pos) in group_updates {
        graph.node_groups[idx].position = pos;
    }
    for group in &graph.node_groups {
        layout_group_members(group, &mut graph.nodes);
    }

    let nodes_changed = graph
        .nodes
        .iter()
        .zip(&prev_node_positions)
        .any(|(n, prev)| {
            (n.position.x - prev.x).abs() > f32::EPSILON
                || (n.position.y - prev.y).abs() > f32::EPSILON
        });
    let groups_changed = graph
        .node_groups
        .iter()
        .zip(&prev_group_positions)
        .any(|(g, prev)| {
            (g.position.x - prev.x).abs() > f32::EPSILON
                || (g.position.y - prev.y).abs() > f32::EPSILON
        });
    nodes_changed || groups_changed
}

/// Computes a non-overlapping layered layout for `graph`:
/// `Input` nodes in column 0, intermediate endpoints (standalone nodes and groups)
/// in topological columns `1..=max_mid_col`, and `Output` nodes in column `max_mid_col + 1`
/// (ADR 0045, ADR 0065, ADR 0120).
pub fn compute_auto_align_positions(graph: &AudioGraphConfig) -> BTreeMap<String, NodePosition> {
    let mut aligned = graph.clone();
    apply_auto_align_layout(&mut aligned);
    let mut result = BTreeMap::new();
    for node in &aligned.nodes {
        result.insert(node.id.clone(), node.position);
    }
    for group in &aligned.node_groups {
        result.insert(group.id.clone(), group.position);
    }
    result
}

/// Places or moves an input or output channel's graph node at the given canvas coordinates
/// and marks the configuration dirty for persistence (ADR 0019).
pub fn place_or_move_channel_node_at(
    bridge: &mut GuiEngineBridge,
    device_id: &str,
    is_input: bool,
    position: NodePosition,
) -> Result<String, EngineError> {
    if bridge.config().graph.is_none() {
        bridge.ensure_graph()?;
    }
    let node_id = if is_input {
        format!("in-{device_id}")
    } else {
        format!("out-{device_id}")
    };
    let exists = bridge
        .config()
        .graph
        .as_ref()
        .is_some_and(|g| g.nodes.iter().any(|n| n.id == node_id));
    if exists {
        bridge.move_graph_node(&node_id, position)?;
        bridge.save_config_now()?;
    } else {
        let label = if is_input {
            bridge
                .config()
                .inputs
                .iter()
                .find(|d| d.id == device_id)
                .map(|d| d.name.clone())
        } else {
            bridge
                .config()
                .outputs
                .iter()
                .find(|d| d.id == device_id)
                .map(|d| d.name.clone())
        };
        bridge.add_graph_node(GraphNodeConfig {
            id: node_id.clone(),
            kind: if is_input {
                GraphNodeKind::Input
            } else {
                GraphNodeKind::Output
            },
            label,
            device_id: Some(device_id.to_string()),
            enabled: true,
            bypass: false,
            position,
            params: BTreeMap::new(),
        })?;
    }
    Ok(node_id)
}
