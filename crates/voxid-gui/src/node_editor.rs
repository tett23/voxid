//! GPUI node editor canvas and inspector controls
//! (docs/adr/0011-node-editor-audio-graph.md).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f32::consts::PI;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, PathBuilder,
    Pixels, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, quad,
    rgb, size,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioGraphConfig, BINAURAL_MAX_DISTANCE_M, BINAURAL_MAX_ELEVATION_DEG, BINAURAL_MIN_DISTANCE_M,
    BINAURAL_MIN_ELEVATION_DEG, BUILT_IN_VOICE_PRESETS, BinauralDirectionPreset, BinauralMode,
    BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    NodeGroupConfig, NodeGroupKind, NodePosition, VoiceConversionLatencyMode, VoiceIsolationPreset,
    VoiceTuningMode, binaural_preset_target_azimuth, classify_node_group,
    effective_binaural_azimuth_deg, wrap_azimuth_deg,
};
use voxid::engine::EngineError;
use voxid::ui_state::{
    ChannelId, GraphSelectionTarget, NodeEditorEmptyState, node_editor_empty_state,
};

use crate::app::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_PANEL, BG_TRACK, BG_WINDOW,
    BORDER_SUBTLE, ControlVisualKind, ControlVisualPalette, ControlVisualStyle, DraggedAsset,
    DraggedChannel, DspParamDragState, TEXT_MUTED, TEXT_ON_ACCENT, TEXT_PRIMARY, VoxidApp,
    WCAG_TARGET_MIN_PX, ZoomControlIds, apply_interactive_feedback, control_visual_palette,
    empty_state_card, normalize_layout_scale, on_off_toggle, on_off_toggle_label,
    on_off_toggle_scaled, pill_button, pill_button_danger, pill_button_disabled,
    pill_button_menu_item, pill_button_scaled, pill_button_with_icon, render_close_icon,
    render_zoom_controls, small_icon_toggle, small_toggle, small_toggle_scaled,
    with_abbreviated_tooltip, with_truncated_tooltip,
};
use crate::bridge::GuiEngineBridge;
use crate::icons::{ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind, render_svg_icon};

const NODE_WIDTH: f32 = 176.0;
const NODE_HEADER_HEIGHT: f32 = 30.0;
const PORT_ROW_HEIGHT: f32 = 24.0;
const NODE_GRID_SNAP_PX: f32 = 16.0;
const CANVAS_GRID_STEP_PX: f32 = 32.0;
pub const CANVAS_GRID_MAX_LINES_PER_AXIS: usize = 40;
pub(crate) const CANVAS_CLICK_DRAG_THRESHOLD_PX: f32 = 4.0;

/// Computes a grid spacing that keeps rendered grid lines at or below
/// [`CANVAS_GRID_MAX_LINES_PER_AXIS`] on each axis (ADR 0181).
#[must_use]
pub fn compute_canvas_grid_step(bw: f32, bh: f32, zoom: f32) -> f32 {
    let safe_zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    let mut step = (CANVAS_GRID_STEP_PX * safe_zoom).max(12.0);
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
const GROUP_DROP_EDGE_TOLERANCE_PX: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct EndpointZoomLayout {
    scale: f32,
    header_pad_x: f32,
    header_pad_y: f32,
    header_gap: f32,
    title_font_size: f32,
    badge_pad_x: f32,
    badge_pad_bottom: f32,
    badge_font_size: f32,
    ports_row_pad: f32,
    ports_row_gap: f32,
    port_chip_min_h: f32,
    port_chip_pad_x: f32,
    port_chip_pad_y: f32,
    port_chip_gap: f32,
    port_chip_font_size: f32,
    port_chip_icon_size: f32,
    group_port_offset_x: f32,
}

impl EndpointZoomLayout {
    fn from_zoom(zoom: f32) -> Self {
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
            ports_row_pad: 4.0 * scale,
            ports_row_gap: 4.0 * scale,
            port_chip_min_h: WCAG_TARGET_MIN_PX * scale,
            port_chip_pad_x: 4.0 * scale,
            port_chip_pad_y: 2.0 * scale,
            port_chip_gap: 4.0 * scale,
            port_chip_font_size: 14.0 * scale,
            port_chip_icon_size: ICON_SIZE_XS_PX * scale,
            group_port_offset_x: 4.0 * scale,
        }
    }
}

fn screen_to_world_point(
    screen_pos: (f32, f32),
    canvas_origin: (f32, f32),
    pan: (f32, f32),
    zoom: f32,
) -> (f32, f32) {
    let z = zoom.max(0.1);
    (
        (screen_pos.0 - canvas_origin.0) / z - pan.0,
        (screen_pos.1 - canvas_origin.1) / z - pan.1,
    )
}

pub(crate) fn is_canvas_empty_click(start: (f32, f32), end: (f32, f32)) -> bool {
    if !start.0.is_finite() || !start.1.is_finite() || !end.0.is_finite() || !end.1.is_finite() {
        return false;
    }
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    dx.hypot(dy) <= CANVAS_CLICK_DRAG_THRESHOLD_PX
}

const GROUP_PAD_X: f32 = 18.0;
const GROUP_PAD_TOP: f32 = 66.0;
const GROUP_PAD_BOTTOM: f32 = 16.0;
const GROUP_MIN_WIDTH: f32 = 260.0;
const GROUP_EMPTY_WIDTH: f32 = GROUP_MIN_WIDTH;
const GROUP_EMPTY_HEIGHT: f32 = 110.0;
const GROUP_STACK_GAP_Y: f32 = 14.0;

const AUTO_ALIGN_START_X: f32 = 32.0;
const AUTO_ALIGN_START_Y: f32 = 32.0;
const AUTO_ALIGN_COL_PITCH_X: f32 = NODE_WIDTH + 64.0;
const AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX: f32 = 64.0;
const AUTO_ALIGN_MIN_VERTICAL_GAP_PX: f32 = CANVAS_GRID_STEP_PX;

const NODE_CARD_BORDER_Y: f32 = 2.0;
const NODE_CARD_HEADER_HEIGHT: f32 = 38.0;
const NODE_PARAM_BADGE_HEIGHT: f32 = 20.0;
const NODE_PORTS_PADDING_Y: f32 = 8.0;
const PORT_ROW_GAP_Y: f32 = 4.0;
const NODE_CARD_HEIGHT_MARGIN: f32 = 4.0;
const NODE_ALIGN_THRESHOLD_PX: f32 = 10.0;
const EDGE_HIT_THRESHOLD_PX: f32 = 10.0;
const EDGE_CONTEXT_MENU_WIDTH: f32 = 140.0;
const EDGE_CONTEXT_MENU_HEIGHT: f32 = 44.0;
const NODE_CONTEXT_MENU_WIDTH: f32 = 156.0;
const NODE_CONTEXT_MENU_HEIGHT: f32 = 216.0;
const GROUP_CONTEXT_MENU_WIDTH: f32 = 156.0;
const GROUP_CONTEXT_MENU_HEIGHT: f32 = 148.0;

pub const DSP_SLIDER_HEIGHT_PX: f32 = WCAG_TARGET_MIN_PX; // 24.0 px
pub const DSP_SLIDER_TRACK_HEIGHT_PX: f32 = 6.0;
pub const DSP_SLIDER_THUMB_WIDTH_PX: f32 = 10.0;
pub const DSP_SLIDER_THUMB_HEIGHT_PX: f32 = 14.0;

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

fn rewire_group_edges(graph: &mut AudioGraphConfig, group_id: &str) -> Result<(), String> {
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

fn insert_node_into_group(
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
enum DropTargetEvaluation {
    Compatible(String),
    Incompatible { group_id: String, reason: String },
}

fn node_group_category(kind: GraphNodeKind) -> Option<NodeGroupKind> {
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

fn derive_group_kind(group: &NodeGroupConfig, nodes: &[GraphNodeConfig]) -> NodeGroupKind {
    let node_map: BTreeMap<&str, &GraphNodeConfig> =
        nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    classify_node_group(group, &node_map).unwrap_or(NodeGroupKind::Empty)
}

fn evaluate_group_drop_compatibility(
    graph: &AudioGraphConfig,
    group: &NodeGroupConfig,
    node: &GraphNodeConfig,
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

fn rects_intersect(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 + a.2 >= b.0 && a.0 <= b.0 + b.2 && a.1 + a.3 >= b.1 && a.1 <= b.1 + b.3
}

fn point_in_rect(px: f32, py: f32, rect: (f32, f32, f32, f32)) -> bool {
    px >= rect.0 && px <= rect.0 + rect.2 && py >= rect.1 && py <= rect.1 + rect.3
}

fn node_world_rect(node: &GraphNodeConfig, in_group: bool) -> (f32, f32, f32, f32) {
    (
        node.position.x,
        node.position.y,
        NODE_WIDTH,
        node_card_height_for_group_state(node, in_group),
    )
}

fn evaluate_drop_target_group_at(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
    pointer_world: Option<(f32, f32)>,
    zoom: f32,
) -> Option<DropTargetEvaluation> {
    let node = graph.nodes.iter().find(|n| n.id == node_id)?;

    let existing_group_id = graph
        .node_groups
        .iter()
        .find(|g| g.node_ids.iter().any(|id| id == node_id))
        .map(|g| g.id.as_str());

    let target_group = if let Some((px_w, py_w)) = pointer_world {
        let tol = GROUP_DROP_EDGE_TOLERANCE_PX / zoom.max(0.1);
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

    Some(evaluate_group_drop_compatibility(graph, target_group, node))
}

#[allow(dead_code)]
fn find_drop_target_group_id_at(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
    pointer_world: Option<(f32, f32)>,
    zoom: f32,
) -> Option<String> {
    match evaluate_drop_target_group_at(graph, prev_graph, node_id, pointer_world, zoom) {
        Some(DropTargetEvaluation::Compatible(id)) => Some(id),
        Some(DropTargetEvaluation::Incompatible { .. }) | None => None,
    }
}

#[allow(dead_code)]
fn find_drop_target_group_id(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
) -> Option<String> {
    find_drop_target_group_id_at(graph, prev_graph, node_id, None, 1.0)
}

fn rendered_group_bounds(
    group: &NodeGroupConfig,
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    dragging_node_id: Option<&str>,
) -> Option<(f32, f32, f32, f32)> {
    if let (Some(nid), Some(prev)) = (dragging_node_id, prev_graph)
        && group.node_ids.iter().any(|id| id == nid)
        && let Some(prev_group) = prev.node_groups.iter().find(|g| g.id == group.id)
    {
        return compute_group_bounds(prev_group, &prev.nodes);
    }
    compute_group_bounds(group, &graph.nodes)
}

fn group_frame_border_color(
    drop_eval: Option<&DropTargetEvaluation>,
    is_group_selected: bool,
    group: &NodeGroupConfig,
) -> u32 {
    if let Some(eval) = drop_eval {
        match eval {
            DropTargetEvaluation::Compatible(id) if id == &group.id => return ACCENT_GREEN,
            DropTargetEvaluation::Incompatible { group_id, .. } if group_id == &group.id => {
                return ACCENT_RED;
            }
            _ => {}
        }
    }
    if is_group_selected {
        ACCENT_AMBER
    } else if !group.enabled {
        TEXT_MUTED
    } else if group.bypass {
        ACCENT_AMBER
    } else {
        ACCENT_BLUE
    }
}

fn reorder_group_members_by_y(graph: &mut AudioGraphConfig, group_id: &str) -> Result<(), String> {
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

fn next_node_group_id(groups: &[NodeGroupConfig]) -> String {
    let mut n = 1usize;
    loop {
        let candidate = format!("grp-{n}");
        if !groups.iter().any(|g| g.id == candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Clamps context menu coordinates `(raw_x, raw_y)` to stay inside the canvas bounds.
pub fn clamp_context_menu_position(
    raw_x: f32,
    raw_y: f32,
    canvas_w: f32,
    canvas_h: f32,
    menu_w: f32,
    menu_h: f32,
) -> (f32, f32) {
    let max_x = (canvas_w - menu_w - 4.0).max(4.0);
    let max_y = (canvas_h - menu_h - 4.0).max(4.0);
    let x = if raw_x.is_finite() {
        raw_x.clamp(4.0, max_x)
    } else {
        4.0
    };
    let y = if raw_y.is_finite() {
        raw_y.clamp(4.0, max_y)
    } else {
        4.0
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

fn default_intermediate_node_params(kind: GraphNodeKind) -> BTreeMap<String, toml::Value> {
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

fn make_intermediate_node(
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

fn endpoint_position(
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

const EDGE_AVOID_MARGIN_PX: f32 = 16.0;

#[derive(Debug, Clone, PartialEq)]
pub struct EdgeObstacleRect {
    pub id: String,
    pub rect: (f32, f32, f32, f32), // (x, y, width, height) in canvas-local px
}

pub(crate) type BezierQuad = ((f32, f32), (f32, f32), (f32, f32), (f32, f32));
type RectF32 = (f32, f32, f32, f32);
pub(crate) type EdgeExclusionMap = BTreeMap<(String, String), Vec<String>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeGraphCacheKey {
    pub graph_revision: u64,
    pub zoom_bits: u32,
    pub pan_x_bits: u32,
    pub pan_y_bits: u32,
}

impl NodeGraphCacheKey {
    pub(crate) fn new(graph_revision: u64, zoom: f32, pan: (f32, f32)) -> Self {
        Self {
            graph_revision,
            zoom_bits: zoom.to_bits(),
            pan_x_bits: pan.0.to_bits(),
            pan_y_bits: pan.1.to_bits(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GraphRenderCache {
    #[allow(dead_code)]
    pub endpoint_rects: BTreeMap<String, (f32, f32, f32)>,
    #[allow(dead_code)]
    pub edge_obstacles: Vec<EdgeObstacleRect>,
    #[allow(dead_code)]
    pub edge_exclusions: EdgeExclusionMap,
    pub routed_edges: BTreeMap<(String, String), Vec<BezierQuad>>,
}

impl GraphRenderCache {
    pub(crate) fn build(graph: &AudioGraphConfig, pan: (f32, f32), zoom: f32) -> Self {
        let mut endpoint_rects: BTreeMap<String, (f32, f32, f32)> = graph
            .nodes
            .iter()
            .map(|n| {
                (
                    n.id.clone(),
                    (
                        (n.position.x + pan.0) * zoom,
                        (n.position.y + pan.1) * zoom,
                        NODE_WIDTH * zoom,
                    ),
                )
            })
            .collect();
        for group in &graph.node_groups {
            if let Some((gx_w, gy_w, gw_w, _)) = compute_group_bounds(group, &graph.nodes) {
                endpoint_rects.insert(
                    group.id.clone(),
                    ((gx_w + pan.0) * zoom, (gy_w + pan.1) * zoom, gw_w * zoom),
                );
            }
        }
        let (edge_obstacles, edge_exclusions) =
            build_edge_obstacles_and_exclusions(graph, pan, zoom);
        let mut routed_edges = BTreeMap::new();
        for edge in &graph.edges {
            let (Some(&(fx, fy, fw)), Some(&(tx, ty, _))) = (
                endpoint_rects.get(&edge.from.node_id),
                endpoint_rects.get(&edge.to.node_id),
            ) else {
                continue;
            };
            let key = (edge.from.node_id.clone(), edge.to.node_id.clone());
            let excluded_refs: Vec<&str> = edge_exclusions
                .get(&key)
                .map(|ids| ids.iter().map(String::as_str).collect())
                .unwrap_or_default();
            let segments = edge_routed_segments(
                (fx, fy),
                fw,
                (tx, ty),
                zoom,
                &edge_obstacles,
                &excluded_refs,
            );
            routed_edges.insert(key, segments);
        }
        Self {
            endpoint_rects,
            edge_obstacles,
            edge_exclusions,
            routed_edges,
        }
    }
}

pub(crate) fn hit_test_edge_with_cache(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    cache: &GraphRenderCache,
) -> Option<(GraphEdgeConfig, (f32, f32))> {
    let mut best_dist_sq = EDGE_HIT_THRESHOLD_PX * EDGE_HIT_THRESHOLD_PX;
    let mut best: Option<(GraphEdgeConfig, (f32, f32))> = None;

    for edge in edges {
        let key = (edge.from.node_id.clone(), edge.to.node_id.clone());
        let Some(segments) = cache.routed_edges.get(&key) else {
            continue;
        };
        if segments.is_empty() {
            continue;
        }
        let mut min_d2 = f32::MAX;
        for &(p0, p1, p2, p3) in segments {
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

pub fn edge_bezier_geometry_with_width(
    from: (f32, f32),
    from_width_screen: f32,
    to: (f32, f32),
    zoom: f32,
) -> BezierQuad {
    let start = (
        from.0 + from_width_screen,
        from.1 + (NODE_HEADER_HEIGHT + 12.0) * zoom,
    );
    let end = (to.0, to.1 + (NODE_HEADER_HEIGHT + 12.0) * zoom);
    let dx = ((end.0 - start.0).abs() * 0.5).max(40.0 * zoom);
    let ctrl1 = (start.0 + dx, start.1);
    let ctrl2 = (end.0 - dx, end.1);
    (start, ctrl1, ctrl2, end)
}

#[cfg_attr(not(test), allow(dead_code))]
fn edge_bezier_geometry(from: (f32, f32), to: (f32, f32), zoom: f32) -> BezierQuad {
    edge_bezier_geometry_with_width(from, NODE_WIDTH * zoom, to, zoom)
}

fn eval_cubic_bezier(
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

fn segment_intersects_rect(a: (f32, f32), b: (f32, f32), rect: (f32, f32, f32, f32)) -> bool {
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

fn quad_intersects_rect(quad: BezierQuad, rect: (f32, f32, f32, f32)) -> bool {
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

fn horizontal_tangent_quad(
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
    zoom: f32,
    obstacles: &[EdgeObstacleRect],
    excluded_ids: &[&str],
) -> Vec<BezierQuad> {
    let default_quad = edge_bezier_geometry_with_width(from, from_width_screen, to, zoom);
    let margin = EDGE_AVOID_MARGIN_PX * zoom;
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
    let min_offset = 40.0 * zoom;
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
    zoom: f32,
) -> Option<(GraphEdgeConfig, (f32, f32))> {
    let widths: BTreeMap<String, (f32, f32, f32)> = node_positions
        .iter()
        .map(|(id, &(x, y, _, _))| (id.clone(), (x, y, NODE_WIDTH * zoom)))
        .collect();
    hit_test_edge_with_widths(cursor, edges, &widths, zoom)
}

pub fn hit_test_edge_with_obstacles(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    endpoint_rects: &BTreeMap<String, (f32, f32, f32)>,
    obstacles: &[EdgeObstacleRect],
    excluded_by_edge: &BTreeMap<(String, String), Vec<String>>,
    zoom: f32,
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
        let segments =
            edge_routed_segments((fx, fy), fw, (tx, ty), zoom, obstacles, &excluded_refs);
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
    zoom: f32,
) -> Option<(GraphEdgeConfig, (f32, f32))> {
    hit_test_edge_with_obstacles(cursor, edges, endpoint_rects, &[], &BTreeMap::new(), zoom)
}

fn build_edge_obstacles_and_exclusions(
    graph: &AudioGraphConfig,
    pan: (f32, f32),
    zoom: f32,
) -> (Vec<EdgeObstacleRect>, EdgeExclusionMap) {
    let mut obstacles = Vec::new();
    for node in &graph.nodes {
        if !is_node_in_any_group(&node.id, &graph.node_groups) {
            obstacles.push(EdgeObstacleRect {
                id: node.id.clone(),
                rect: (
                    (node.position.x + pan.0) * zoom,
                    (node.position.y + pan.1) * zoom,
                    NODE_WIDTH * zoom,
                    node_card_height(node) * zoom,
                ),
            });
        }
    }
    let mut group_members: BTreeMap<&str, &[String]> = BTreeMap::new();
    for group in &graph.node_groups {
        group_members.insert(group.id.as_str(), group.node_ids.as_slice());
        if let Some((gx_w, gy_w, gw_w, gh_w)) = compute_group_bounds(group, &graph.nodes) {
            obstacles.push(EdgeObstacleRect {
                id: group.id.clone(),
                rect: (
                    (gx_w + pan.0) * zoom,
                    (gy_w + pan.1) * zoom,
                    gw_w * zoom,
                    gh_w * zoom,
                ),
            });
        }
    }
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

fn ceil_to_grid(value: f32, grid: f32) -> f32 {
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

impl VoxidApp {
    fn render_graph_port_chip(
        direction: PortChipDirection,
        port_ref: GraphPortRef,
        label: &str,
        debug_id: String,
        is_highlighted: bool,
        zoom: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let layout = EndpointZoomLayout::from_zoom(zoom);
        let palette = if is_highlighted {
            let highlight_bg = match direction {
                PortChipDirection::Input => ACCENT_GREEN,
                PortChipDirection::Output => ACCENT_AMBER,
            };
            ControlVisualPalette {
                default: ControlVisualStyle {
                    bg_color: highlight_bg,
                    border_color: Some(BORDER_SUBTLE),
                    text_color: TEXT_PRIMARY,
                },
                hover: ControlVisualStyle {
                    bg_color: highlight_bg,
                    border_color: Some(TEXT_ON_ACCENT),
                    text_color: TEXT_PRIMARY,
                },
                active: ControlVisualStyle {
                    bg_color: highlight_bg,
                    border_color: Some(ACCENT_BLUE),
                    text_color: TEXT_PRIMARY,
                },
                is_disabled: false,
            }
        } else {
            control_visual_palette(ControlVisualKind::MenuItem)
        };
        let dbg = debug_id.clone();
        let chip = apply_interactive_feedback(
            div()
                .id(debug_id)
                .debug_selector(move || dbg.clone())
                .min_h(px(layout.port_chip_min_h))
                .px(px(layout.port_chip_pad_x))
                .py(px(layout.port_chip_pad_y))
                .rounded_sm()
                .border_1()
                .border_color(rgb(palette.default.border_color.unwrap_or(BORDER_SUBTLE)))
                .bg(rgb(palette.default.bg_color))
                .flex()
                .items_center()
                .gap(px(layout.port_chip_gap))
                .text_size(px(layout.port_chip_font_size))
                .text_color(rgb(palette.default.text_color))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                }),
            palette,
        );
        match direction {
            PortChipDirection::Input => chip
                .child(render_svg_icon(
                    IconKind::PortPin,
                    layout.port_chip_icon_size,
                    TEXT_PRIMARY,
                ))
                .child(label.to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.complete_wire_to(port_ref.clone());
                    cx.notify();
                })),
            PortChipDirection::Output => chip
                .child(label.to_string())
                .child(render_svg_icon(
                    IconKind::PortPin,
                    layout.port_chip_icon_size,
                    TEXT_PRIMARY,
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pending_wire_from = Some(port_ref.clone());
                    cx.notify();
                })),
        }
    }

    fn render_endpoint_header(
        &self,
        target: EndpointDragTarget,
        title: String,
        enabled: bool,
        bypass: bool,
        show_bypass: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let layout = EndpointZoomLayout::from_zoom(self.graph_zoom);
        let is_group = matches!(target, EndpointDragTarget::Group(_));
        let (id, title_id, en_id, byp_id) = match target {
            EndpointDragTarget::Node(id) => (
                id.clone(),
                format!("card-title-{id}"),
                format!("card-en-{id}"),
                format!("card-byp-{id}"),
            ),
            EndpointDragTarget::Group(id) => (
                id.clone(),
                format!("group-title-{id}"),
                format!("group-en-{id}"),
                format!("group-byp-{id}"),
            ),
        };
        let en_label = on_off_toggle_label(enabled);
        let id_en = id.clone();

        let en_btn = on_off_toggle_scaled(en_id.clone(), enabled, layout.scale)
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_group {
                    this.set_node_group_enabled_with_undo(&id_en, !enabled);
                } else {
                    this.set_graph_node_enabled_with_undo(&id_en, !enabled);
                }
                cx.notify();
            }));

        let mut controls = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(layout.header_gap))
            .child(with_abbreviated_tooltip(en_btn, en_id, en_label, cx));

        if show_bypass {
            let id_byp = id.clone();
            let byp_dbg = byp_id.clone();
            let byp_btn = small_toggle_scaled(byp_id.clone(), "BYP", bypass, layout.scale)
                .debug_selector(move || byp_dbg.clone())
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if is_group {
                        this.set_node_group_bypass_with_undo(&id_byp, !bypass);
                    } else {
                        this.set_graph_node_bypass_with_undo(&id_byp, !bypass);
                    }
                    cx.notify();
                }));
            controls = controls.child(with_abbreviated_tooltip(byp_btn, byp_id, "BYP", cx));
        }

        if is_group {
            let id_ungroup = id.clone();
            let ungroup_dbg = format!("group-ungroup-{id}");
            controls = controls.child(
                pill_button_scaled(
                    format!("group-ungroup-{id}"),
                    "Ungroup",
                    false,
                    layout.scale,
                )
                .debug_selector(move || ungroup_dbg.clone())
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ungroup_node_group_with_undo(&id_ungroup);
                    cx.notify();
                })),
            );
        }

        let mut header = div()
            .px(px(layout.header_pad_x))
            .py(px(layout.header_pad_y));
        if !is_group {
            header = header.border_b_1().border_color(rgb(BORDER_SUBTLE));
        }
        let title_dbg = title_id.clone();
        let title_el = if is_group
            && let Some((ren_id, buf, focus_handle)) = &self.group_rename_input
            && ren_id == &id
        {
            div()
                .id(SharedString::from(title_id.clone()))
                .debug_selector(move || title_dbg.clone())
                .flex_1()
                .min_w(px(0.0))
                .px_1()
                .rounded_sm()
                .bg(rgb(BG_TRACK))
                .border_1()
                .border_color(rgb(ACCENT_BLUE))
                .text_size(px(layout.title_font_size))
                .text_color(rgb(TEXT_PRIMARY))
                .track_focus(focus_handle)
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    this.handle_group_rename_key_down(event, cx);
                }))
                .child(format!("{buf}|"))
        } else {
            let mut title_div = div()
                .id(SharedString::from(title_id.clone()))
                .debug_selector(move || title_dbg.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(layout.title_font_size))
                .text_color(rgb(if enabled { TEXT_PRIMARY } else { TEXT_MUTED }))
                .child(div().truncate().child(title.clone()));
            if is_group {
                let id_title = id.clone();
                title_div = title_div.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 {
                            cx.stop_propagation();
                            this.dismiss_tooltip();
                            this.node_context_menu = None;
                            this.edge_context_menu = None;
                            this.group_context_menu = None;
                            this.select_graph_group_on_left_click(&id_title);
                            this.begin_group_rename(&id_title, window, cx);
                            cx.notify();
                        }
                    }),
                );
            }
            with_truncated_tooltip(
                title_div,
                title_id,
                title,
                layout.title_font_size,
                Rc::clone(&self.tooltip_text_bounds_map),
                cx,
            )
        };
        header
            .flex()
            .items_center()
            .justify_between()
            .gap(px(layout.header_gap))
            .child(title_el)
            .child(controls)
    }

    pub fn is_dragging_endpoint(&self) -> bool {
        self.dragging_endpoint.is_some()
    }

    pub(crate) fn handle_endpoint_drag_mouse_move(
        &mut self,
        cur_x: f32,
        cur_y: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((target, last_x, last_y)) = self.dragging_endpoint.clone() else {
            return false;
        };
        let dx = (cur_x - last_x) / self.graph_zoom;
        let dy = (cur_y - last_y) / self.graph_zoom;
        if let Some(bridge) = &mut self.bridge
            && let Some(graph) = bridge.config().graph.as_ref().cloned()
        {
            let base = self.dragging_endpoint_raw.unwrap_or_else(|| {
                endpoint_position(&graph, &target).unwrap_or(NodePosition { x: 0.0, y: 0.0 })
            });
            let raw = NodePosition {
                x: base.x + dx,
                y: base.y + dy,
            };
            self.dragging_endpoint_raw = Some(raw);
            let endpoint_id = match &target {
                EndpointDragTarget::Node(id) | EndpointDragTarget::Group(id) => id.as_str(),
            };
            let (snapped, gx, gy) = snap_endpoint_position(raw, Some(endpoint_id), &graph);
            self.active_snap_guides = (gx, gy);
            let moved_ok = match &target {
                EndpointDragTarget::Node(node_id) => {
                    bridge.move_graph_node(node_id, snapped).is_ok()
                }
                EndpointDragTarget::Group(group_id) => {
                    bridge.move_node_group(group_id, snapped).is_ok()
                }
            };
            if moved_ok {
                self.bump_graph_revision();
            }
        }
        self.dragging_endpoint = Some((target, cur_x, cur_y));
        cx.notify();
        true
    }

    pub(crate) fn select_graph_node_on_left_click(&mut self, node_id: &str, shift: bool) {
        if shift {
            if !self.selected_graph_nodes.remove(node_id) {
                self.selected_graph_nodes.insert(node_id.to_string());
            }
            if self.selected_graph_nodes.is_empty() {
                self.state.graph_selection = None;
            } else {
                self.selected_graph_group = None;
                let target_id = if self.selected_graph_nodes.contains(node_id) {
                    node_id.to_string()
                } else {
                    self.selected_graph_nodes
                        .iter()
                        .next()
                        .cloned()
                        .expect("non-empty selected_graph_nodes")
                };
                self.state.graph_selection = Some(GraphSelectionTarget::GraphNode(target_id));
            }
        } else {
            self.selected_graph_nodes.clear();
            self.selected_graph_nodes.insert(node_id.to_string());
            self.selected_graph_group = None;
            self.state.graph_selection = Some(GraphSelectionTarget::GraphNode(node_id.to_string()));
        }
    }

    pub(crate) fn select_graph_node_on_right_click(&mut self, node_id: &str) {
        self.selected_graph_group = None;
        self.state.graph_selection = Some(GraphSelectionTarget::GraphNode(node_id.to_string()));
    }

    pub(crate) fn select_graph_group_on_left_click(&mut self, group_id: &str) {
        self.selected_graph_group = Some(group_id.to_string());
        self.selected_graph_nodes.clear();
        self.state.graph_selection = None;
    }

    pub(crate) fn clear_graph_selection(&mut self) {
        self.state.graph_selection = None;
        self.selected_graph_nodes.clear();
        self.selected_graph_group = None;
        self.pending_wire_from = None;
        self.node_context_menu = None;
        self.edge_context_menu = None;
        self.group_context_menu = None;
    }

    fn commit_graph_drop_mutation(
        &mut self,
        prev: AudioGraphConfig,
        next: AudioGraphConfig,
        mutation_res: Result<(), String>,
    ) {
        let mut prev_cfg = self.desired_config.clone();
        prev_cfg.graph = Some(prev.clone());
        match mutation_res {
            Ok(()) => {
                let should_clear_pending = self
                    .pending_wire_from
                    .as_ref()
                    .is_some_and(|p| is_node_in_any_group(&p.node_id, &next.node_groups));
                self.desired_config = prev_cfg.clone();
                if self
                    .dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph: next })
                {
                    if should_clear_pending {
                        self.pending_wire_from = None;
                    }
                } else {
                    if let Some(bridge) = &mut self.bridge {
                        let _ = bridge.commit(prev_cfg.clone());
                    }
                    self.desired_config = prev_cfg;
                    self.bump_graph_revision();
                    self.project_desired_config_into_state();
                }
            }
            Err(err) => {
                if let Some(bridge) = &mut self.bridge {
                    let _ = bridge.commit(prev_cfg.clone());
                }
                self.desired_config = prev_cfg;
                self.bump_graph_revision();
                self.project_desired_config_into_state();
                self.last_error = Some(err);
            }
        }
    }

    pub(crate) fn handle_node_canvas_mouse_up(
        &mut self,
        ev: &gpui::MouseUpEvent,
        cx: &mut Context<Self>,
    ) {
        if self.pane_height_drag.is_some() || self.dragging_dsp_param.is_some() {
            return;
        }
        if let Some(((sx, sy), (ex, ey))) = self.marquee_select.take() {
            let min_x = sx.min(ex);
            let max_x = sx.max(ex);
            let min_y = sy.min(ey);
            let max_y = sy.max(ey);
            let zoom = self.graph_zoom.max(0.1);
            let pan = self.graph_pan;
            if let Some(graph) = self.current_graph_snapshot() {
                if !ev.modifiers.shift {
                    self.selected_graph_nodes.clear();
                    self.selected_graph_group = None;
                }
                for node in &graph.nodes {
                    if let Some((nx_w, ny_w, nw_w, nh_w)) = endpoint_bounds_world(&graph, &node.id)
                    {
                        let nx = (nx_w + pan.0) * zoom;
                        let ny = (ny_w + pan.1) * zoom;
                        let nw = nw_w * zoom;
                        let nh = nh_w * zoom;
                        if nx + nw >= min_x && nx <= max_x && ny + nh >= min_y && ny <= max_y {
                            self.selected_graph_nodes.insert(node.id.clone());
                        }
                    }
                }
                for group in &graph.node_groups {
                    if let Some((gx_w, gy_w, gw_w, gh_w)) = endpoint_bounds_world(&graph, &group.id)
                    {
                        let gx = (gx_w + pan.0) * zoom;
                        let gy = (gy_w + pan.1) * zoom;
                        let gw = gw_w * zoom;
                        let gh = gh_w * zoom;
                        if gx + gw >= min_x && gx <= max_x && gy + gh >= min_y && gy <= max_y {
                            self.selected_graph_group = Some(group.id.clone());
                        }
                    }
                }
                if !self.selected_graph_nodes.is_empty() {
                    self.selected_graph_group = None;
                    self.state.graph_selection = if self.selected_graph_nodes.len() == 1 {
                        self.selected_graph_nodes
                            .iter()
                            .next()
                            .cloned()
                            .map(GraphSelectionTarget::GraphNode)
                    } else {
                        None
                    };
                } else if self.selected_graph_group.is_some() {
                    self.state.graph_selection = None;
                } else if !ev.modifiers.shift {
                    self.clear_graph_selection();
                }
            }
        }
        let dragged_endpoint = self.dragging_endpoint.take().map(|(target, _, _)| target);
        self.dragging_endpoint_raw = None;
        let _ = self.drag_start_config_snapshot.take();
        if let Some(prev) = self.drag_start_graph_snapshot.take()
            && let Some(curr) = self.current_graph_snapshot()
        {
            let mut prev_cfg = self.desired_config.clone();
            prev_cfg.graph = Some(prev.clone());
            let moved = prev.nodes.iter().any(|pn| {
                curr.nodes
                    .iter()
                    .find(|cn| cn.id == pn.id)
                    .is_some_and(|cn| {
                        (cn.position.x - pn.position.x).abs() > f32::EPSILON
                            || (cn.position.y - pn.position.y).abs() > f32::EPSILON
                    })
            });
            match dragged_endpoint {
                Some(EndpointDragTarget::Group(ref gid)) => {
                    let group_moved = prev
                        .node_groups
                        .iter()
                        .find(|pg| &pg.id == gid)
                        .zip(curr.node_groups.iter().find(|cg| &cg.id == gid))
                        .is_some_and(|(pg, cg)| {
                            (cg.position.x - pg.position.x).abs() > f32::EPSILON
                                || (cg.position.y - pg.position.y).abs() > f32::EPSILON
                        });
                    if group_moved {
                        self.desired_config = prev_cfg.clone();
                        if !self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph {
                            graph: curr,
                        }) {
                            if let Some(bridge) = &mut self.bridge {
                                let _ = bridge.commit(prev_cfg.clone());
                            }
                            self.desired_config = prev_cfg;
                            self.bump_graph_revision();
                            self.project_desired_config_into_state();
                        } else if let Some(bridge) = &mut self.bridge {
                            let _ = bridge.save_config_now();
                        }
                    }
                }
                Some(EndpointDragTarget::Node(ref nid)) => {
                    let zoom = self.graph_zoom.max(0.1);
                    let ev_pos: (f32, f32) = (ev.position.x.into(), ev.position.y.into());
                    let (ox, oy) = self.graph_canvas_origin.get();
                    let (cw, ch) = self.canvas_bounds.get();
                    let pointer_world = if cw > 0.0
                        && ch > 0.0
                        && ev_pos.0 >= ox
                        && ev_pos.0 <= ox + cw
                        && ev_pos.1 >= oy
                        && ev_pos.1 <= oy + ch
                    {
                        Some(screen_to_world_point(
                            ev_pos,
                            (ox, oy),
                            self.graph_pan,
                            zoom,
                        ))
                    } else {
                        None
                    };
                    let existing_group_id = curr
                        .node_groups
                        .iter()
                        .find(|g| g.node_ids.contains(nid))
                        .map(|g| g.id.clone());
                    if let Some(gid) = existing_group_id {
                        match evaluate_drop_target_group_at(
                            &curr,
                            Some(&prev),
                            nid,
                            pointer_world,
                            zoom,
                        ) {
                            Some(DropTargetEvaluation::Compatible(other_gid)) => {
                                let mut next = curr.clone();
                                if let Some(group) =
                                    next.node_groups.iter_mut().find(|g| g.id == gid)
                                {
                                    group.node_ids.retain(|id| id != nid);
                                    let cloned_group = group.clone();
                                    layout_group_members(&cloned_group, &mut next.nodes);
                                }
                                let mutation_res =
                                    insert_node_into_group(&mut next, &other_gid, nid);
                                self.commit_graph_drop_mutation(prev, next, mutation_res);
                            }
                            Some(DropTargetEvaluation::Incompatible { reason, .. }) => {
                                self.commit_graph_drop_mutation(prev, curr, Err(reason));
                            }
                            None => {
                                let node_rect = curr
                                    .nodes
                                    .iter()
                                    .find(|n| &n.id == nid)
                                    .map(|n| node_world_rect(n, true));
                                let orig_bounds = prev
                                    .node_groups
                                    .iter()
                                    .find(|g| g.id == gid)
                                    .and_then(|g| compute_group_bounds(g, &prev.nodes));
                                let still_inside_orig = node_rect
                                    .zip(orig_bounds)
                                    .is_some_and(|(nr, ob)| rects_intersect(nr, ob));

                                if still_inside_orig {
                                    let mut next = curr.clone();
                                    let res = reorder_group_members_by_y(&mut next, &gid);
                                    self.commit_graph_drop_mutation(prev, next, res);
                                } else {
                                    let mut next = curr.clone();
                                    if let Some(group) =
                                        next.node_groups.iter_mut().find(|g| g.id == gid)
                                    {
                                        group.node_ids.retain(|id| id != nid);
                                        let cloned_group = group.clone();
                                        layout_group_members(&cloned_group, &mut next.nodes);
                                    }
                                    self.commit_graph_drop_mutation(prev, next, Ok(()));
                                }
                            }
                        }
                    } else {
                        match evaluate_drop_target_group_at(
                            &curr,
                            Some(&prev),
                            nid,
                            pointer_world,
                            zoom,
                        ) {
                            Some(DropTargetEvaluation::Compatible(target_gid)) => {
                                let mut next = curr.clone();
                                let res = insert_node_into_group(&mut next, &target_gid, nid);
                                self.commit_graph_drop_mutation(prev, next, res);
                            }
                            Some(DropTargetEvaluation::Incompatible { reason, .. }) => {
                                self.commit_graph_drop_mutation(prev, curr, Err(reason));
                            }
                            None if moved => {
                                self.desired_config = prev_cfg.clone();
                                if !self.dispatch_with_undo(
                                    crate::state_actions::StateAction::SetGraph { graph: curr },
                                ) {
                                    if let Some(bridge) = &mut self.bridge {
                                        let _ = bridge.commit(prev_cfg.clone());
                                    }
                                    self.desired_config = prev_cfg;
                                    self.bump_graph_revision();
                                    self.project_desired_config_into_state();
                                } else if let Some(bridge) = &mut self.bridge {
                                    let _ = bridge.save_config_now();
                                }
                            }
                            None => {}
                        }
                    }
                }
                None => {
                    if moved {
                        self.desired_config = prev_cfg.clone();
                        if !self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph {
                            graph: curr,
                        }) {
                            if let Some(bridge) = &mut self.bridge {
                                let _ = bridge.commit(prev_cfg.clone());
                            }
                            self.desired_config = prev_cfg;
                            self.bump_graph_revision();
                            self.project_desired_config_into_state();
                        } else if let Some(bridge) = &mut self.bridge {
                            let _ = bridge.save_config_now();
                        }
                    }
                }
            }
        }
        if let Some(start) = self.pan_start_pos.take() {
            let end: (f32, f32) = (ev.position.x.into(), ev.position.y.into());
            if is_canvas_empty_click(start, end) {
                self.clear_graph_selection();
            }
        }
        let was_panning = self.panning_canvas.take().is_some();
        self.dragging_endpoint = None;
        self.dragging_endpoint_raw = None;
        self.active_snap_guides = (None, None);
        if was_panning {
            self.persist_ui_layout();
        }
        cx.notify();
    }

    pub(crate) fn ensure_graph_initialized(&mut self) {
        if let Some(bridge) = &mut self.bridge
            && bridge.config().graph.is_none()
        {
            match bridge.ensure_graph() {
                Ok(()) => self.sync_desired_from_bridge(),
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    pub(crate) fn add_intermediate_node(&mut self, kind: GraphNodeKind) {
        self.ensure_graph_initialized();
        if self.bridge.is_none() {
            return;
        }
        let seq = self.next_node_seq;
        self.next_node_seq = self.next_node_seq.saturating_add(1);
        let offset = (seq as f32 % 5.0) * 32.0;
        let mut node = make_intermediate_node(
            kind,
            seq,
            NodePosition {
                x: 260.0 + offset,
                y: 120.0 + offset,
            },
        );
        if kind == GraphNodeKind::VoiceProfile
            && let Some(bridge) = &self.bridge
            && let Some(active_id) = bridge.active_profile_id()
            && let Some(profile) = bridge.profiles().iter().find(|p| p.id == active_id)
        {
            voxid::edit::populate_voice_profile_node_params(&mut node.params, profile);
        }
        let id = node.id.clone();
        if self.apply_graph_mutation_with_undo(move |graph| {
            graph.nodes.push(node);
            Ok(())
        }) {
            self.state.graph_selection = Some(GraphSelectionTarget::GraphNode(id));
        }
    }

    /// Inserts a new intermediate node of `kind` onto the edge `from -> to`
    /// as an atomic single-step graph replacement with Undo history integration.
    pub(crate) fn insert_node_on_edge(
        &mut self,
        from: &GraphPortRef,
        to: &GraphPortRef,
        kind: GraphNodeKind,
    ) -> bool {
        self.ensure_graph_initialized();
        let seq = self.next_node_seq;
        let Some(prev_graph) = self.current_graph_snapshot() else {
            return false;
        };
        let plan = match compute_insert_node_on_edge(&prev_graph, from, to, kind, seq) {
            Ok(plan) => plan,
            Err(err) => {
                self.last_error = Some(err);
                return false;
            }
        };
        if self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph {
            graph: plan.next_graph,
        }) {
            self.next_node_seq = seq.saturating_add(1);
            self.state.graph_selection = Some(GraphSelectionTarget::GraphNode(plan.new_node_id));
            true
        } else {
            false
        }
    }

    pub fn delete_selected_graph_target(&mut self) {
        let Some(target) = self.state.graph_selection.clone() else {
            if let Some(gid) = self.selected_graph_group.take()
                && !self.ungroup_node_group_with_undo(&gid)
            {
                self.selected_graph_group = Some(gid);
            }
            return;
        };
        if self.bridge.is_none() {
            return;
        }
        let ok = match target {
            GraphSelectionTarget::GraphNode(id) => {
                let Some(prev_graph) = self.current_graph_snapshot() else {
                    return;
                };
                match build_graph_after_node_delete_with_reconnect(&prev_graph, &id) {
                    Ok(next_graph) => {
                        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph {
                            graph: next_graph,
                        })
                    }
                    Err(err) => {
                        self.last_error = Some(err);
                        false
                    }
                }
            }
            GraphSelectionTarget::GraphEdge { from, to } => {
                self.apply_graph_mutation_with_undo(move |graph| {
                    let before = graph.edges.len();
                    graph.edges.retain(|e| !(e.from == from && e.to == to));
                    if graph.edges.len() == before {
                        return Err("graph edge not found".to_string());
                    }
                    Ok(())
                })
            }
            _ => return,
        };
        if ok {
            self.state.graph_selection = None;
        }
    }

    pub fn complete_wire_to(&mut self, to: GraphPortRef) {
        let Some(from) = self.pending_wire_from.take() else {
            return;
        };
        if self.bridge.is_none() {
            return;
        }
        let edge = GraphEdgeConfig {
            from: from.clone(),
            to: to.clone(),
            enabled: true,
        };
        if self.apply_graph_mutation_with_undo(move |graph| {
            graph.edges.push(edge);
            Ok(())
        }) {
            self.state.graph_selection = Some(GraphSelectionTarget::GraphEdge { from, to });
        }
    }

    pub(crate) fn apply_graph_mutation_with_undo(
        &mut self,
        mutate: impl FnOnce(&mut AudioGraphConfig) -> Result<(), String>,
    ) -> bool {
        let Some(prev) = self.current_graph_snapshot() else {
            return false;
        };
        let mut next = prev.clone();
        if let Err(err) = mutate(&mut next) {
            self.last_error = Some(err);
            return false;
        }
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph: next })
    }

    pub fn add_empty_group(&mut self) -> bool {
        self.ensure_graph_initialized();
        let seq = self.next_node_seq;
        self.next_node_seq = self.next_node_seq.saturating_add(1);
        let offset = (seq as f32 % 5.0) * 32.0;
        let position = NodePosition {
            x: 260.0 + offset,
            y: 120.0 + offset,
        };
        let mut created_id = None;
        let ok = self.apply_graph_mutation_with_undo(|graph| {
            let id = next_node_group_id(&graph.node_groups);
            let group_num = graph.node_groups.len() + 1;
            graph.node_groups.push(NodeGroupConfig {
                id: id.clone(),
                name: format!("Group {group_num}"),
                node_ids: Vec::new(),
                enabled: true,
                bypass: false,
                position,
            });
            created_id = Some(id);
            Ok(())
        });
        if ok {
            self.selected_graph_nodes.clear();
            self.state.graph_selection = None;
            self.selected_graph_group = created_id;
        }
        ok
    }

    pub fn create_node_group_from_selection(&mut self, name: Option<&str>) -> bool {
        if self.selected_graph_nodes.is_empty() {
            return false;
        }
        let selected: BTreeSet<String> = self.selected_graph_nodes.iter().cloned().collect();
        let custom_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut created_id = None;
        let ok = self.apply_graph_mutation_with_undo(|graph| {
            // Order selected nodes by existing serial edges when acyclic, falling back to Y coordinate.
            let mut ordered: Vec<String> = selected.iter().cloned().collect();
            let pos_map: BTreeMap<String, (f32, f32)> = graph
                .nodes
                .iter()
                .map(|n| (n.id.clone(), (n.position.x, n.position.y)))
                .collect();
            ordered.sort_by(|a, b| {
                let pa = pos_map.get(a).copied().unwrap_or((0.0, 0.0));
                let pb = pos_map.get(b).copied().unwrap_or((0.0, 0.0));
                pa.1.total_cmp(&pb.1)
                    .then_with(|| pa.0.total_cmp(&pb.0))
                    .then_with(|| a.cmp(b))
            });

            // Refine order by directed edges within the selected set if unambiguous.
            let mut indeg: BTreeMap<String, usize> =
                ordered.iter().map(|id| (id.clone(), 0)).collect();
            let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for edge in &graph.edges {
                if selected.contains(&edge.from.node_id) && selected.contains(&edge.to.node_id) {
                    adj.entry(edge.from.node_id.clone())
                        .or_default()
                        .push(edge.to.node_id.clone());
                    if let Some(d) = indeg.get_mut(&edge.to.node_id) {
                        *d += 1;
                    }
                }
            }
            let mut ready: Vec<String> = ordered
                .iter()
                .filter(|id| indeg.get(*id).copied().unwrap_or(0) == 0)
                .cloned()
                .collect();
            let mut topo_ordered = Vec::with_capacity(ordered.len());
            while !ready.is_empty() {
                let curr = ready.remove(0);
                topo_ordered.push(curr.clone());
                if let Some(nexts) = adj.get(&curr) {
                    for next in nexts {
                        if let Some(d) = indeg.get_mut(next) {
                            *d -= 1;
                            if *d == 0 {
                                ready.push(next.clone());
                            }
                        }
                    }
                }
            }
            let node_ids = if topo_ordered.len() == ordered.len() {
                topo_ordered
            } else {
                ordered
            };

            let min_x = node_ids
                .iter()
                .filter_map(|id| pos_map.get(id).map(|p| p.0))
                .fold(f32::INFINITY, f32::min);
            let min_y = node_ids
                .iter()
                .filter_map(|id| pos_map.get(id).map(|p| p.1))
                .fold(f32::INFINITY, f32::min);
            let position = NodePosition {
                x: if min_x.is_finite() {
                    min_x - GROUP_PAD_X
                } else {
                    260.0
                },
                y: if min_y.is_finite() {
                    min_y - GROUP_PAD_TOP
                } else {
                    120.0
                },
            };

            let id = next_node_group_id(&graph.node_groups);
            let group_num = graph.node_groups.len() + 1;
            let group_name = custom_name.unwrap_or_else(|| format!("Group {group_num}"));
            graph.node_groups.push(NodeGroupConfig {
                id: id.clone(),
                name: group_name,
                node_ids,
                enabled: true,
                bypass: false,
                position,
            });
            rewire_group_edges(graph, &id)?;
            if let Some(group) = graph.node_groups.iter().find(|g| g.id == id).cloned() {
                layout_group_members(&group, &mut graph.nodes);
            }
            created_id = Some(id);
            Ok(())
        });
        if ok {
            self.selected_graph_nodes.clear();
            self.state.graph_selection = None;
            self.selected_graph_group = created_id;
            if let Some(snap) = self.current_graph_snapshot() {
                self.clear_pending_wire_if_grouped(&snap);
            }
        }
        ok
    }

    fn clear_pending_wire_if_grouped(&mut self, graph: &AudioGraphConfig) {
        if let Some(pending) = &self.pending_wire_from
            && is_node_in_any_group(&pending.node_id, &graph.node_groups)
        {
            self.pending_wire_from = None;
        }
    }

    pub fn add_node_to_group_with_undo(&mut self, group_id: &str, node_id: &str) -> bool {
        let gid = group_id.to_string();
        let nid = node_id.to_string();
        let ok =
            self.apply_graph_mutation_with_undo(|graph| insert_node_into_group(graph, &gid, &nid));
        if ok && let Some(snap) = self.current_graph_snapshot() {
            self.clear_pending_wire_if_grouped(&snap);
        }
        ok
    }

    pub fn remove_node_from_group_with_undo(&mut self, group_id: &str, node_id: &str) -> bool {
        let gid = group_id.to_string();
        let nid = node_id.to_string();
        self.apply_graph_mutation_with_undo(|graph| {
            let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == gid) else {
                return Err(format!("node group `{gid}` not found"));
            };
            group.node_ids.retain(|id| id != &nid);
            let cloned_group = group.clone();
            layout_group_members(&cloned_group, &mut graph.nodes);
            Ok(())
        })
    }

    pub fn set_node_group_enabled_with_undo(&mut self, group_id: &str, enabled: bool) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetNodeGroupEnabled {
            group_id: group_id.to_string(),
            enabled,
        })
    }

    pub fn set_node_group_bypass_with_undo(&mut self, group_id: &str, bypass: bool) -> bool {
        self.dispatch_with_undo(crate::state_actions::StateAction::SetNodeGroupBypass {
            group_id: group_id.to_string(),
            bypass,
        })
    }

    pub fn rename_node_group_with_undo(&mut self, group_id: &str, new_name: &str) -> bool {
        let gid = group_id.to_string();
        let trimmed = new_name.trim().to_string();
        if trimmed.is_empty() {
            return false;
        }
        self.apply_graph_mutation_with_undo(|graph| {
            let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == gid) else {
                return Err(format!("node group `{gid}` not found"));
            };
            group.name = trimmed;
            Ok(())
        })
    }

    pub fn ungroup_node_group_with_undo(&mut self, group_id: &str) -> bool {
        let gid = group_id.to_string();
        let ok = self.apply_graph_mutation_with_undo(|graph| {
            let before = graph.node_groups.len();
            graph.node_groups.retain(|g| g.id != gid);
            if graph.node_groups.len() == before {
                return Err(format!("node group `{gid}` not found"));
            }
            graph
                .edges
                .retain(|e| e.from.node_id != gid && e.to.node_id != gid);
            Ok(())
        });
        if ok && self.selected_graph_group.as_deref() == Some(group_id) {
            self.selected_graph_group = None;
        }
        ok
    }

    pub(crate) fn canvas_drop_position(&self, window: &Window) -> NodePosition {
        let mouse = window.mouse_position();
        let mx: f32 = mouse.x.into();
        let my: f32 = mouse.y.into();
        let (ox, oy) = self.graph_canvas_origin.get();
        let zoom = self.graph_zoom.max(0.1);
        NodePosition {
            x: (mx - ox) / zoom - self.graph_pan.0,
            y: (my - oy) / zoom - self.graph_pan.1,
        }
    }

    pub(crate) fn drop_channel_on_node_editor(
        &mut self,
        channel_id: ChannelId,
        position: NodePosition,
    ) {
        let prev = self.desired_config.clone();
        let res = {
            let Some(bridge) = &mut self.bridge else {
                return;
            };
            let Some((device_id, is_input)) = bridge
                .resolve_channel_device(channel_id)
                .map(|(id, is_in)| (id.to_string(), is_in))
            else {
                return;
            };
            let snapped = bridge
                .config()
                .graph
                .as_ref()
                .map(|g| snap_endpoint_position(position, None, g).0)
                .unwrap_or(position);
            place_or_move_channel_node_at(bridge, &device_id, is_input, snapped)
        };
        match res {
            Ok(node_id) => {
                self.sync_desired_from_bridge();
                if prev != self.desired_config {
                    self.push_config_undo(prev);
                }
                self.last_error = None;
                self.state.graph_selection = Some(GraphSelectionTarget::GraphNode(node_id));
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub(crate) fn drop_asset_on_node_editor(
        &mut self,
        dragged: &DraggedAsset,
        position: NodePosition,
    ) {
        let entry = AudioAssetEntry {
            id: dragged.asset_id.clone(),
            name: dragged.name.clone(),
            path: dragged.path.clone(),
            category: dragged.category,
            is_manual: false,
        };
        let prev = self.desired_config.clone();
        let outcome = {
            let Some(bridge) = &mut self.bridge else {
                return;
            };
            let snapped = bridge
                .config()
                .graph
                .as_ref()
                .map(|g| snap_endpoint_position(position, None, g).0)
                .unwrap_or(position);
            bridge
                .add_file_audio_input_from_asset(&entry, None, None)
                .map(|input_id| {
                    let node_res = place_or_move_channel_node_at(bridge, &input_id, true, snapped);
                    (input_id, node_res)
                })
        };
        match outcome {
            Ok((input_id, node_res)) => {
                if entry.category == voxid::config::AudioAssetCategory::Bgm {
                    self.file_loop_playing.insert(input_id, true);
                }
                self.sync_desired_from_bridge();
                match node_res {
                    Ok(node_id) => {
                        if prev != self.desired_config {
                            self.push_config_undo(prev);
                        }
                        self.last_error = None;
                        self.state.graph_selection = Some(GraphSelectionTarget::GraphNode(node_id));
                    }
                    Err(err) => self.last_error = Some(err.to_string()),
                }
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub(crate) fn render_node_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_NODE_EDITOR);
        let graph: AudioGraphConfig = self
            .bridge
            .as_ref()
            .and_then(|b| b.config().graph.clone())
            .unwrap_or_default();

        let zoom = self.graph_zoom;
        let pan = self.graph_pan;
        let selected = self.state.graph_selection.clone();
        let pending_from = self.pending_wire_from.clone();

        // Build toolbar for adding intermediate nodes, zoom/pan, and deleting selection.
        let mut add_bar = div().flex().items_center().gap_1().flex_wrap();
        for kind in [
            GraphNodeKind::GainPan,
            GraphNodeKind::Delay,
            GraphNodeKind::NoiseGate,
            GraphNodeKind::NoiseSuppressor,
            GraphNodeKind::Equalizer,
            GraphNodeKind::Compressor,
            GraphNodeKind::Limiter,
            GraphNodeKind::VoiceConversion,
            GraphNodeKind::VoiceProfile,
            GraphNodeKind::BinauralPanner,
            GraphNodeKind::Reverb,
            GraphNodeKind::VoiceIsolation,
            GraphNodeKind::Splitter,
            GraphNodeKind::Mixer,
        ] {
            let btn_id = format!("add-node-{}", kind_slug(kind));
            let dbg_id = btn_id.clone();
            add_bar = add_bar.child(
                pill_button_with_icon(
                    btn_id,
                    render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                    kind.display_name(),
                    false,
                )
                .debug_selector(move || dbg_id.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.add_intermediate_node(kind);
                    cx.notify();
                })),
            );
        }

        add_bar = add_bar.child(
            pill_button_with_icon(
                "add-empty-group",
                render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                "Group",
                false,
            )
            .debug_selector(|| "add-empty-group".to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.add_empty_group();
                cx.notify();
            })),
        );

        let has_graph_sel = matches!(
            selected,
            Some(GraphSelectionTarget::GraphNode(_)) | Some(GraphSelectionTarget::GraphEdge { .. })
        ) || self.selected_graph_group.is_some();
        let selected_count = self.selected_graph_nodes.len();

        let sub_toolbar =
            div()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_PANEL))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(add_bar)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(pending_from.is_some(), |d| {
                            d.child(pill_button("cancel-wire", "Cancel Wire", true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.pending_wire_from = None;
                                    cx.notify();
                                }),
                            ))
                        })
                        .when(selected_count > 0, |d| {
                            d.child(
                                pill_button(
                                    "group-selected-nodes",
                                    format!("Group ({selected_count})"),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.create_node_group_from_selection(None);
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .when(has_graph_sel, |d| {
                            d.child(pill_button("delete-graph-sel", "Delete", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.delete_selected_graph_target();
                                    cx.notify();
                                }),
                            ))
                        })
                        .child(
                            pill_button("graph-undo", "Undo", !self.undo_stack.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.undo_graph() {
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            pill_button("graph-redo", "Redo", !self.redo_stack.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.redo_graph() {
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(pill_button("auto-align", "Auto Align", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.auto_align_graph() {
                                    cx.notify();
                                }
                            }),
                        ))
                        .child(
                            pill_button("chain-export-open", "Export", false)
                                .px(px(6.0))
                                .debug_selector(|| "chain-export-open".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_chain_export_modal();
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button("chain-import-open", "Import", false)
                                .px(px(6.0))
                                .debug_selector(|| "chain-import-open".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_chain_import_modal();
                                    cx.notify();
                                })),
                        )
                        .child(render_zoom_controls(
                            ZoomControlIds {
                                zoom_out: "zoom-out",
                                label: "zoom-level-label",
                                zoom_in: "zoom-in",
                                reset: "zoom-reset",
                            },
                            zoom,
                            cx,
                            |this, _, cx| {
                                this.graph_zoom = (this.graph_zoom - 0.1).clamp(0.5, 2.0);
                                this.persist_ui_layout();
                                cx.notify();
                            },
                            |this, _, cx| {
                                this.graph_zoom = (this.graph_zoom + 0.1).clamp(0.5, 2.0);
                                this.persist_ui_layout();
                                cx.notify();
                            },
                            |this, _, cx| {
                                this.graph_zoom = 1.0;
                                this.graph_pan = (0.0, 0.0);
                                this.persist_ui_layout();
                                cx.notify();
                            },
                        )),
                );

        // Reuse cached node screen rects, obstacles, exclusions, and routed edges (ADR 0181).
        let render_cache = self.get_or_build_graph_render_cache(&graph, pan, zoom);
        let edges_shared: Rc<Vec<GraphEdgeConfig>> = Rc::new(graph.edges.clone());
        let edges_for_canvas = Rc::clone(&edges_shared);
        let render_cache_for_canvas = Rc::clone(&render_cache);
        let selected_for_canvas = selected.clone();
        let canvas_origin_cell = self.graph_canvas_origin.clone();
        let canvas_bounds_cell = self.canvas_bounds.clone();
        let snap_guides = self.active_snap_guides;
        let marquee_for_canvas = self.marquee_select;

        let bg_and_edges_canvas = canvas(
            |_bounds, _window, _cx| {},
            move |bounds, _, window, _cx| {
                // Record canvas screen origin for accurate drag-and-drop coordinates.
                let ox: f32 = bounds.origin.x.into();
                let oy: f32 = bounds.origin.y.into();
                canvas_origin_cell.set((ox, oy));
                // Draw subtle grid dots/lines capped per axis (ADR 0181).
                let bw: f32 = bounds.size.width.into();
                let bh: f32 = bounds.size.height.into();
                canvas_bounds_cell.set((bw, bh));
                let step = compute_canvas_grid_step(bw, bh, zoom);
                let mut gx = ox;
                let mut gx_count = 0_usize;
                while gx < ox + bw && gx_count < CANVAS_GRID_MAX_LINES_PER_AXIS {
                    window.paint_quad(quad(
                        gpui::Bounds {
                            origin: point(px(gx), bounds.origin.y),
                            size: size(px(1.0), bounds.size.height),
                        },
                        px(0.0),
                        rgb(0x1a1e27),
                        px(0.0),
                        rgb(0x1a1e27),
                        gpui::BorderStyle::Solid,
                    ));
                    gx += step;
                    gx_count += 1;
                }
                let mut gy = oy;
                let mut gy_count = 0_usize;
                while gy < oy + bh && gy_count < CANVAS_GRID_MAX_LINES_PER_AXIS {
                    window.paint_quad(quad(
                        gpui::Bounds {
                            origin: point(bounds.origin.x, px(gy)),
                            size: size(bounds.size.width, px(1.0)),
                        },
                        px(0.0),
                        rgb(0x1a1e27),
                        px(0.0),
                        rgb(0x1a1e27),
                        gpui::BorderStyle::Solid,
                    ));
                    gy += step;
                    gy_count += 1;
                }

                // Draw alignment snap guide lines when dragging a node
                if let Some(gx_world) = snap_guides.0 {
                    let gx_screen = ox + (gx_world + pan.0) * zoom;
                    window.paint_quad(quad(
                        gpui::Bounds {
                            origin: point(px(gx_screen), bounds.origin.y),
                            size: size(px(1.0), bounds.size.height),
                        },
                        px(0.0),
                        rgb(ACCENT_AMBER),
                        px(0.0),
                        rgb(ACCENT_AMBER),
                        gpui::BorderStyle::Solid,
                    ));
                }
                if let Some(gy_world) = snap_guides.1 {
                    let gy_screen = oy + (gy_world + pan.1) * zoom;
                    window.paint_quad(quad(
                        gpui::Bounds {
                            origin: point(bounds.origin.x, px(gy_screen)),
                            size: size(bounds.size.width, px(1.0)),
                        },
                        px(0.0),
                        rgb(ACCENT_AMBER),
                        px(0.0),
                        rgb(ACCENT_AMBER),
                        gpui::BorderStyle::Solid,
                    ));
                }

                // Draw directed edges from cached bezier segments (ADR 0181).
                for edge in edges_for_canvas.iter() {
                    let key = (edge.from.node_id.clone(), edge.to.node_id.clone());
                    let Some(segments) = render_cache_for_canvas.routed_edges.get(&key) else {
                        continue;
                    };
                    let Some(first_seg) = segments.first() else {
                        continue;
                    };

                    let is_sel = matches!(
                        &selected_for_canvas,
                        Some(GraphSelectionTarget::GraphEdge { from, to })
                            if from == &edge.from && to == &edge.to
                    );
                    let color = if is_sel {
                        ACCENT_AMBER
                    } else if edge.enabled {
                        ACCENT_BLUE
                    } else {
                        TEXT_MUTED
                    };

                    let mut pb = PathBuilder::stroke(px(if is_sel { 3.0 } else { 2.0 }));
                    pb.move_to(point(
                        bounds.origin.x + px(first_seg.0.0),
                        bounds.origin.y + px(first_seg.0.1),
                    ));
                    for &(_, p1, p2, p3) in segments {
                        let ctrl1 = point(bounds.origin.x + px(p1.0), bounds.origin.y + px(p1.1));
                        let ctrl2 = point(bounds.origin.x + px(p2.0), bounds.origin.y + px(p2.1));
                        let end = point(bounds.origin.x + px(p3.0), bounds.origin.y + px(p3.1));
                        pb.cubic_bezier_to(end, ctrl1, ctrl2);
                    }
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, rgb(color));
                    }
                }

                if let Some(((sx, sy), (cx_pos, cy_pos))) = marquee_for_canvas {
                    let rx = sx.min(cx_pos);
                    let ry = sy.min(cy_pos);
                    let rw = (cx_pos - sx).abs().max(1.0);
                    let rh = (cy_pos - sy).abs().max(1.0);
                    window.paint_quad(quad(
                        gpui::Bounds {
                            origin: point(bounds.origin.x + px(rx), bounds.origin.y + px(ry)),
                            size: size(px(rw), px(rh)),
                        },
                        px(2.0),
                        gpui::rgba(0x4a9eff22),
                        px(1.0),
                        rgb(ACCENT_BLUE),
                        gpui::BorderStyle::Solid,
                    ));
                }
            },
        )
        .size_full();

        let edges_for_left_hit = Rc::clone(&edges_shared);
        let render_cache_for_left_hit = Rc::clone(&render_cache);
        let edges_for_right_hit = edges_shared;
        let render_cache_for_right_hit = render_cache;

        let mut canvas_area = div()
            .id("node-editor-canvas")
            .debug_selector(|| "node-editor-canvas".to_string())
            .relative()
            .flex_1()
            .overflow_hidden()
            .bg(rgb(BG_WINDOW))
            .drag_over::<DraggedChannel>(|style, _, _, _| {
                style.border_1().border_color(rgb(ACCENT_BLUE))
            })
            .on_drop(cx.listener(|this, dragged: &DraggedChannel, window, cx| {
                let pos = this.canvas_drop_position(window);
                this.drop_channel_on_node_editor(dragged.channel_id, pos);
                cx.notify();
            }))
            .drag_over::<DraggedAsset>(|style, _, _, _| {
                style.border_1().border_color(rgb(ACCENT_GREEN))
            })
            .on_drop(cx.listener(|this, dragged: &DraggedAsset, window, cx| {
                let pos = this.canvas_drop_position(window);
                this.drop_asset_on_node_editor(dragged, pos);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.node_context_menu = None;
                    this.edge_context_menu = None;
                    this.group_context_menu = None;
                    if this.dragging_endpoint.is_none() {
                        let px_x: f32 = ev.position.x.into();
                        let px_y: f32 = ev.position.y.into();
                        let (ox, oy) = this.graph_canvas_origin.get();
                        if let Some((edge, _)) = hit_test_edge_with_cache(
                            (px_x - ox, px_y - oy),
                            &edges_for_left_hit,
                            &render_cache_for_left_hit,
                        ) {
                            this.selected_graph_group = None;
                            this.selected_graph_nodes.clear();
                            this.state.graph_selection = Some(GraphSelectionTarget::GraphEdge {
                                from: edge.from,
                                to: edge.to,
                            });
                            cx.notify();
                            return;
                        }
                        if ev.modifiers.shift {
                            let lx = px_x - ox;
                            let ly = px_y - oy;
                            this.marquee_select = Some(((lx, ly), (lx, ly)));
                        } else {
                            this.panning_canvas = Some((px_x, px_y));
                            this.pan_start_pos = Some((px_x, px_y));
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.node_context_menu = None;
                    this.edge_context_menu = None;
                    this.group_context_menu = None;
                    let px_x: f32 = ev.position.x.into();
                    let px_y: f32 = ev.position.y.into();
                    let (ox, oy) = this.graph_canvas_origin.get();
                    let lx = px_x - ox;
                    let ly = px_y - oy;
                    if let Some((edge, _)) = hit_test_edge_with_cache(
                        (lx, ly),
                        &edges_for_right_hit,
                        &render_cache_for_right_hit,
                    ) {
                        this.state.graph_selection = Some(GraphSelectionTarget::GraphEdge {
                            from: edge.from.clone(),
                            to: edge.to.clone(),
                        });
                        let (cw, ch) = this.canvas_bounds.get();
                        let (cx_pos, cy_pos) = clamp_context_menu_position(
                            lx,
                            ly,
                            cw,
                            ch,
                            EDGE_CONTEXT_MENU_WIDTH,
                            EDGE_CONTEXT_MENU_HEIGHT,
                        );
                        this.edge_context_menu = Some((edge.from, edge.to, cx_pos, cy_pos));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    let px_x: f32 = ev.position.x.into();
                    let px_y: f32 = ev.position.y.into();
                    this.panning_canvas = Some((px_x, px_y));
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                let delta_y: f32 = ev.delta.pixel_delta(px(16.0)).y.into();
                if delta_y.abs() < 0.01 {
                    return;
                }
                let old_zoom = this.graph_zoom;
                let factor = if delta_y > 0.0 { 1.08 } else { 1.0 / 1.08 };
                let new_zoom = (old_zoom * factor).clamp(0.5, 2.0);
                if (new_zoom - old_zoom).abs() < 1e-4 {
                    return;
                }
                let (ox, oy) = this.graph_canvas_origin.get();
                let cursor_x: f32 = ev.position.x.into();
                let cursor_y: f32 = ev.position.y.into();
                let world_x = (cursor_x - ox) / old_zoom - this.graph_pan.0;
                let world_y = (cursor_y - oy) / old_zoom - this.graph_pan.1;
                this.graph_zoom = new_zoom;
                this.graph_pan = (
                    (cursor_x - ox) / new_zoom - world_x,
                    (cursor_y - oy) / new_zoom - world_y,
                );
                this.persist_ui_layout();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                if this.pane_height_drag.is_some() || this.dragging_dsp_param.is_some() {
                    return;
                }
                let cur_x: f32 = ev.position.x.into();
                let cur_y: f32 = ev.position.y.into();
                if this.dragging_endpoint.is_some() {
                    // Handled at root level so drags continue even if the canvas hitbox lags or exits bounds.
                } else if let Some((start, _)) = this.marquee_select {
                    let (ox, oy) = this.graph_canvas_origin.get();
                    this.marquee_select = Some((start, (cur_x - ox, cur_y - oy)));
                    cx.notify();
                } else if let Some((last_x, last_y)) = this.panning_canvas {
                    this.graph_pan.0 += (cur_x - last_x) / this.graph_zoom;
                    this.graph_pan.1 += (cur_y - last_y) / this.graph_zoom;
                    this.panning_canvas = Some((cur_x, cur_y));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                    this.handle_node_canvas_mouse_up(ev, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                    this.handle_node_canvas_mouse_up(ev, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    this.panning_canvas = None;
                    cx.notify();
                }),
            )
            .child(bg_and_edges_canvas);

        // Render group frames behind node cards
        let endpoint_layout = EndpointZoomLayout::from_zoom(zoom);
        let drop_target_eval = match &self.dragging_endpoint {
            Some((EndpointDragTarget::Node(nid), cur_x, cur_y)) => {
                let pointer_world = screen_to_world_point(
                    (*cur_x, *cur_y),
                    self.graph_canvas_origin.get(),
                    pan,
                    zoom,
                );
                evaluate_drop_target_group_at(
                    &graph,
                    self.drag_start_graph_snapshot.as_ref(),
                    nid,
                    Some(pointer_world),
                    zoom,
                )
            }
            _ => None,
        };
        let dragging_node_id = match &self.dragging_endpoint {
            Some((EndpointDragTarget::Node(nid), _, _)) => Some(nid.as_str()),
            _ => None,
        };
        for group in &graph.node_groups {
            let Some((gx_w, gy_w, gw_w, gh_w)) = rendered_group_bounds(
                group,
                &graph,
                self.drag_start_graph_snapshot.as_ref(),
                dragging_node_id,
            ) else {
                continue;
            };
            let gx = (gx_w + pan.0) * zoom;
            let gy = (gy_w + pan.1) * zoom;
            let gw = gw_w * zoom;
            let gh = gh_w * zoom;
            let is_group_selected = self.selected_graph_group.as_deref() == Some(group.id.as_str());
            let border_color =
                group_frame_border_color(drop_target_eval.as_ref(), is_group_selected, group);
            let group_kind = derive_group_kind(group, &graph.nodes);
            let (group_in_ports, group_out_ports) = group_kind.ports();
            let show_group_in = !group_in_ports.is_empty();
            let show_group_out = !group_out_ports.is_empty();
            let gid_sel = group.id.clone();
            let gid_ctx = group.id.clone();
            let g_enabled = group.enabled;
            let g_bypass = group.bypass;
            let group_in_ref = GraphPortRef {
                node_id: group.id.clone(),
                port: "in".to_string(),
            };
            let group_out_ref = GraphPortRef {
                node_id: group.id.clone(),
                port: "out".to_string(),
            };
            let is_group_out_pending = pending_from.as_ref() == Some(&group_out_ref);
            let port_in_dbg = format!("port-group-in-{}", group.id);
            let port_out_dbg = format!("port-group-out-{}", group.id);
            let frame_dbg = format!("node-group-frame-{}", group.id);

            canvas_area = canvas_area.child(
                div()
                    .id(frame_dbg.clone())
                    .debug_selector(move || frame_dbg.clone())
                    .absolute()
                    .left(px(gx))
                    .top(px(gy))
                    .w(px(gw))
                    .h(px(gh))
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(border_color))
                    .bg(gpui::rgba(0x1f263344))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            if this.pane_height_drag.is_some() {
                                return;
                            }
                            cx.stop_propagation();
                            this.dismiss_tooltip();
                            this.node_context_menu = None;
                            this.edge_context_menu = None;
                            this.group_context_menu = None;
                            if ev.click_count >= 2 {
                                this.select_graph_group_on_left_click(&gid_sel);
                                this.begin_group_rename(&gid_sel, window, cx);
                                cx.notify();
                                return;
                            }
                            let px_x: f32 = ev.position.x.into();
                            let px_y: f32 = ev.position.y.into();
                            this.drag_start_graph_snapshot = this.current_graph_snapshot();
                            this.drag_start_config_snapshot = Some(this.desired_config.clone());
                            let target = EndpointDragTarget::Group(gid_sel.clone());
                            this.dragging_endpoint_raw = this
                                .bridge
                                .as_ref()
                                .and_then(|b| b.config().graph.as_ref())
                                .and_then(|g| endpoint_position(g, &target));
                            this.dragging_endpoint = Some((target, px_x, px_y));
                            this.select_graph_group_on_left_click(&gid_sel);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.dismiss_tooltip();
                            this.node_context_menu = None;
                            this.edge_context_menu = None;
                            this.select_graph_group_on_left_click(&gid_ctx);
                            let (ox, oy) = this.graph_canvas_origin.get();
                            let mx: f32 = ev.position.x.into();
                            let my: f32 = ev.position.y.into();
                            let (cw, ch) = this.canvas_bounds.get();
                            let (cx_pos, cy_pos) = clamp_context_menu_position(
                                mx - ox,
                                my - oy,
                                cw,
                                ch,
                                GROUP_CONTEXT_MENU_WIDTH,
                                GROUP_CONTEXT_MENU_HEIGHT,
                            );
                            this.group_context_menu = Some((gid_ctx.clone(), cx_pos, cy_pos));
                            cx.notify();
                        }),
                    )
                    .child(self.render_endpoint_header(
                        EndpointDragTarget::Group(group.id.clone()),
                        group.name.clone(),
                        g_enabled,
                        g_bypass,
                        false,
                        cx,
                    ))
                    .when(show_group_in, |el| {
                        el.child(
                            Self::render_graph_port_chip(
                                PortChipDirection::Input,
                                group_in_ref,
                                "in",
                                port_in_dbg,
                                pending_from.is_some(),
                                zoom,
                                cx,
                            )
                            .absolute()
                            .left(px(endpoint_layout.group_port_offset_x))
                            .top(px((NODE_HEADER_HEIGHT + 2.0) * zoom)),
                        )
                    })
                    .when(show_group_out, |el| {
                        el.child(
                            Self::render_graph_port_chip(
                                PortChipDirection::Output,
                                group_out_ref,
                                "out",
                                port_out_dbg,
                                is_group_out_pending,
                                zoom,
                                cx,
                            )
                            .absolute()
                            .right(px(endpoint_layout.group_port_offset_x))
                            .top(px((NODE_HEADER_HEIGHT + 2.0) * zoom)),
                        )
                    }),
            );
        }

        // Render interactive node cards on top of the canvas
        for node in &graph.nodes {
            let nx = (node.position.x + pan.0) * zoom;
            let ny = (node.position.y + pan.1) * zoom;
            let is_selected = matches!(
                &selected,
                Some(GraphSelectionTarget::GraphNode(id)) if id == &node.id
            ) || self.selected_graph_nodes.contains(&node.id);
            let (in_ports, out_ports) = node.kind.ports();
            let in_group = is_node_in_any_group(&node.id, &graph.node_groups);
            let node_id = node.id.clone();
            let node_id_drag = node.id.clone();
            let node_id_ctx = node.id.clone();
            let title = node
                .label
                .clone()
                .unwrap_or_else(|| node.kind.display_name().to_string());

            let ports_row = (!in_group).then(|| {
                let mut ports_row = div()
                    .flex()
                    .justify_between()
                    .p(px(endpoint_layout.ports_row_pad))
                    .gap(px(endpoint_layout.ports_row_gap));

                let mut in_col = div()
                    .flex()
                    .flex_col()
                    .gap(px(endpoint_layout.ports_row_gap));
                for &port_name in in_ports {
                    let target_ref = GraphPortRef {
                        node_id: node.id.clone(),
                        port: port_name.to_string(),
                    };
                    let port_id = format!("port-in-{}-{port_name}", node.id);
                    let can_connect = pending_from.is_some();
                    in_col = in_col.child(Self::render_graph_port_chip(
                        PortChipDirection::Input,
                        target_ref,
                        port_name,
                        port_id,
                        can_connect,
                        zoom,
                        cx,
                    ));
                }

                let mut out_col = div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(endpoint_layout.ports_row_gap));
                for &port_name in out_ports {
                    let src_ref = GraphPortRef {
                        node_id: node.id.clone(),
                        port: port_name.to_string(),
                    };
                    let port_id = format!("port-out-{}-{port_name}", node.id);
                    let is_pending = pending_from.as_ref() == Some(&src_ref);
                    out_col = out_col.child(Self::render_graph_port_chip(
                        PortChipDirection::Output,
                        src_ref,
                        port_name,
                        port_id,
                        is_pending,
                        zoom,
                        cx,
                    ));
                }

                ports_row = ports_row.child(in_col).child(out_col);
                ports_row
            });

            let param_badge = dsp_node_param_summary_for_graph(node, &graph);
            let card_debug_id = format!("graph-node-{}", node.id);
            let badge_debug_id = format!("node-param-badge-{}", node.id);
            let card = div()
                .id(card_debug_id.clone())
                .debug_selector(move || card_debug_id.clone())
                .absolute()
                .left(px(nx))
                .top(px(ny))
                .w(px(NODE_WIDTH * zoom))
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(rgb(if is_selected {
                    ACCENT_BLUE
                } else {
                    BORDER_SUBTLE
                }))
                .bg(rgb(BG_CARD))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_tooltip();
                        if this.pane_height_drag.is_some() {
                            return;
                        }
                        this.node_context_menu = None;
                        this.edge_context_menu = None;
                        this.group_context_menu = None;
                        let px_x: f32 = ev.position.x.into();
                        let px_y: f32 = ev.position.y.into();
                        this.drag_start_graph_snapshot = this.current_graph_snapshot();
                        this.drag_start_config_snapshot = Some(this.desired_config.clone());
                        let target = EndpointDragTarget::Node(node_id_drag.clone());
                        this.dragging_endpoint_raw = this
                            .bridge
                            .as_ref()
                            .and_then(|b| b.config().graph.as_ref())
                            .and_then(|g| endpoint_position(g, &target));
                        this.dragging_endpoint = Some((target, px_x, px_y));
                        this.select_graph_node_on_left_click(&node_id, ev.modifiers.shift);
                        if ev.click_count >= 2 {
                            this.state.right_pane_collapsed = false;
                            this.persist_ui_layout();
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_tooltip();
                        this.edge_context_menu = None;
                        this.group_context_menu = None;
                        let (ox, oy) = this.graph_canvas_origin.get();
                        let mx: f32 = ev.position.x.into();
                        let my: f32 = ev.position.y.into();
                        this.select_graph_node_on_right_click(&node_id_ctx);
                        let (cw, ch) = this.canvas_bounds.get();
                        let (cx_pos, cy_pos) = clamp_context_menu_position(
                            mx - ox,
                            my - oy,
                            cw,
                            ch,
                            NODE_CONTEXT_MENU_WIDTH,
                            NODE_CONTEXT_MENU_HEIGHT,
                        );
                        this.node_context_menu = Some((node_id_ctx.clone(), cx_pos, cy_pos));
                        cx.notify();
                    }),
                )
                .child(self.render_endpoint_header(
                    EndpointDragTarget::Node(node.id.clone()),
                    title,
                    node.enabled,
                    node.bypass,
                    !in_group,
                    cx,
                ))
                .when_some(param_badge, |d, badge| {
                    let badge_id = badge_debug_id.clone();
                    d.child(
                        div()
                            .id(badge_id.clone())
                            .debug_selector(move || badge_id.clone())
                            .px(px(endpoint_layout.badge_pad_x))
                            .pb(px(endpoint_layout.badge_pad_bottom))
                            .truncate()
                            .text_size(px(endpoint_layout.badge_font_size))
                            .text_color(rgb(TEXT_MUTED))
                            .child(badge),
                    )
                })
                .when_some(ports_row, |d, row| d.child(row));

            canvas_area = canvas_area.child(card);
        }

        if let Some(GraphSelectionTarget::GraphNode(selected_id)) = &selected
            && let Some(panel) = self.render_inline_graph_param_panel(selected_id, cx)
        {
            canvas_area = canvas_area.child(panel);
        }

        if let Some((ctx_from, ctx_to, mx, my)) = self.edge_context_menu.clone() {
            let from_del = ctx_from.clone();
            let to_del = ctx_to.clone();
            let mut insert_list = div()
                .id("ctx-edge-insert-list")
                .max_h(px(220.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1();
            for kind in INSERTABLE_EDGE_NODE_KINDS {
                let from_ins = ctx_from.clone();
                let to_ins = ctx_to.clone();
                insert_list = insert_list.child(
                    pill_button(
                        format!("ctx-edge-insert-{}", kind_slug(kind)),
                        kind.display_name(),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.insert_node_on_edge(&from_ins, &to_ins, kind);
                        this.edge_context_menu = None;
                        cx.notify();
                    })),
                );
            }
            canvas_area = canvas_area.child(
                div()
                    .id("edge-context-menu")
                    .absolute()
                    .left(px(mx))
                    .top(px(my))
                    .w(px(EDGE_CONTEXT_MENU_WIDTH.max(180.0)))
                    .p_1()
                    .rounded_md()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .px_2()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Insert Node"),
                    )
                    .child(insert_list)
                    .child(div().h(px(1.0)).my_1().bg(rgb(BORDER_SUBTLE)))
                    .child(
                        pill_button_danger("ctx-edge-delete", "Delete Edge").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.state.graph_selection =
                                    Some(GraphSelectionTarget::GraphEdge {
                                        from: from_del.clone(),
                                        to: to_del.clone(),
                                    });
                                this.delete_selected_graph_target();
                                this.edge_context_menu = None;
                                cx.notify();
                            },
                        )),
                    ),
            );
        }

        if let Some((ctx_node_id, mx, my)) = self.node_context_menu.clone() {
            let cur_bypass = graph
                .nodes
                .iter()
                .find(|n| n.id == ctx_node_id)
                .is_some_and(|n| n.bypass);
            let cur_enabled = graph
                .nodes
                .iter()
                .find(|n| n.id == ctx_node_id)
                .is_none_or(|n| n.enabled);
            let id_del = ctx_node_id.clone();
            let id_byp = ctx_node_id.clone();
            let id_en = ctx_node_id.clone();
            let id_edit = ctx_node_id.clone();
            let member_group_id = graph
                .node_groups
                .iter()
                .find(|g| g.node_ids.contains(&ctx_node_id))
                .map(|g| g.id.clone());
            let id_rm_grp = ctx_node_id.clone();
            let can_group_sel = !self.selected_graph_nodes.is_empty();
            canvas_area = canvas_area.child(
                div()
                    .id("node-context-menu")
                    .absolute()
                    .left(px(mx))
                    .top(px(my))
                    .w(px(NODE_CONTEXT_MENU_WIDTH))
                    .p_1()
                    .rounded_md()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        pill_button_menu_item("ctx-node-edit-params", "Edit Parameters")
                            .debug_selector(|| "ctx-node-edit-params".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.graph_selection =
                                    Some(GraphSelectionTarget::GraphNode(id_edit.clone()));
                                this.state.right_pane_collapsed = false;
                                this.node_context_menu = None;
                                this.persist_ui_layout();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item(
                            "ctx-node-enable",
                            if cur_enabled {
                                "Disable Node"
                            } else {
                                "Enable Node"
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_graph_node_enabled_with_undo(&id_en, !cur_enabled);
                            this.node_context_menu = None;
                            cx.notify();
                        })),
                    )
                    .when(member_group_id.is_none(), |d| {
                        d.child(
                            pill_button_menu_item(
                                "ctx-node-bypass",
                                if cur_bypass {
                                    "Unbypass Node"
                                } else {
                                    "Bypass Node"
                                },
                            )
                            .debug_selector(|| "ctx-node-bypass".to_string())
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.set_graph_node_bypass_with_undo(&id_byp, !cur_bypass);
                                    this.node_context_menu = None;
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .when(can_group_sel, |d| {
                        d.child(
                            pill_button("ctx-node-group-sel", "Group Selected", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.create_node_group_from_selection(None);
                                    this.node_context_menu = None;
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .when_some(member_group_id, |d, gid| {
                        d.child(
                            pill_button("ctx-node-ungroup-member", "Remove from Group", false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_node_from_group_with_undo(&gid, &id_rm_grp);
                                    this.node_context_menu = None;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        pill_button_danger("ctx-node-delete", "Delete Node").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.state.graph_selection =
                                    Some(GraphSelectionTarget::GraphNode(id_del.clone()));
                                this.delete_selected_graph_target();
                                this.node_context_menu = None;
                                cx.notify();
                            },
                        )),
                    ),
            );
        }

        if let Some((ctx_group_id, mx, my)) = self.group_context_menu.clone()
            && let Some(group) = graph.node_groups.iter().find(|g| g.id == ctx_group_id)
        {
            let cur_enabled = group.enabled;
            let id_edit = ctx_group_id.clone();
            let id_rename = ctx_group_id.clone();
            let id_en = ctx_group_id.clone();
            let id_ungroup = ctx_group_id;
            canvas_area = canvas_area.child(
                div()
                    .id("group-context-menu")
                    .debug_selector(|| "group-context-menu".to_string())
                    .absolute()
                    .left(px(mx))
                    .top(px(my))
                    .w(px(GROUP_CONTEXT_MENU_WIDTH))
                    .p_1()
                    .rounded_md()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        pill_button_menu_item("ctx-group-edit", "Edit Group")
                            .debug_selector(|| "ctx-group-edit".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_graph_group_on_left_click(&id_edit);
                                this.state.right_pane_collapsed = false;
                                this.group_context_menu = None;
                                this.persist_ui_layout();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item("ctx-group-rename", "Rename Group")
                            .debug_selector(|| "ctx-group-rename".to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.group_context_menu = None;
                                this.begin_group_rename(&id_rename, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item(
                            "ctx-group-enable",
                            if cur_enabled {
                                "Disable Group"
                            } else {
                                "Enable Group"
                            },
                        )
                        .debug_selector(|| "ctx-group-enable".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_node_group_enabled_with_undo(&id_en, !cur_enabled);
                            this.group_context_menu = None;
                            cx.notify();
                        })),
                    )
                    .child(
                        pill_button_danger("ctx-group-ungroup", "Ungroup")
                            .debug_selector(|| "ctx-group-ungroup".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ungroup_node_group_with_undo(&id_ungroup);
                                this.group_context_menu = None;
                                cx.notify();
                            })),
                    ),
            );
        }

        if node_editor_empty_state(&graph) == NodeEditorEmptyState::NoNodes {
            canvas_area = canvas_area.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .child(
                        empty_state_card(
                            "No nodes in audio graph",
                            "Add an input or output device, or insert an intermediate processing node from the bar above.",
                        )
                        .child(self.render_io_picker_buttons("ne-empty", cx)),
                    ),
            );
        }

        let _ = PORT_ROW_HEIGHT;
        div()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .h_full()
            .flex()
            .flex_col()
            .child(sub_toolbar)
            .child(canvas_area)
            .when_some(self.state.graph_selection.as_ref(), |col, graph_target| {
                col.child(
                    div()
                        .id("node-inline-inspector")
                        .debug_selector(|| "node-inline-inspector".to_string())
                        .max_h(px(220.0))
                        .p_2()
                        .border_t_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .bg(rgb(BG_CARD))
                        .overflow_y_scroll()
                        .child(self.render_graph_inspector(graph_target, cx)),
                )
            })
    }

    pub(crate) fn render_inline_graph_param_panel(
        &self,
        node_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let graph = self
            .bridge
            .as_ref()
            .and_then(|b| b.config().graph.as_ref())?;
        let node = graph.nodes.iter().find(|n| n.id == node_id).cloned()?;
        let in_group = is_node_in_any_group(&node.id, &graph.node_groups);
        let nid_en = node.id.clone();
        let nid_byp = node.id.clone();
        let enabled = node.enabled;
        let bypass = node.bypass;
        let title = node
            .label
            .clone()
            .unwrap_or_else(|| node.kind.display_name().to_string());

        Some(
            div()
                .id("inline-graph-param-panel")
                .debug_selector(|| "inline-graph-param-panel".to_string())
                .absolute()
                .top(px(12.0))
                .right(px(12.0))
                .w(px(268.0))
                .max_h(px(360.0))
                .flex()
                .flex_col()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_PANEL))
                .shadow_md()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .border_b_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child({
                            let inline_title = format!("{} ({})", title, node.kind.display_name());
                            let inline_title_id = format!("inline-node-title-{}", node.id);
                            with_truncated_tooltip(
                                div()
                                    .id(SharedString::from(inline_title_id.clone()))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(div().truncate().child(inline_title.clone())),
                                inline_title_id,
                                inline_title,
                                12.0,
                                Rc::clone(&self.tooltip_text_bounds_map),
                                cx,
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(with_abbreviated_tooltip(
                                    on_off_toggle("inline-node-en", enabled).on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.set_graph_node_enabled_with_undo(
                                                &nid_en, !enabled,
                                            );
                                            cx.notify();
                                        },
                                    )),
                                    "inline-node-en",
                                    on_off_toggle_label(enabled),
                                    cx,
                                ))
                                .when(!in_group, |d| {
                                    d.child(with_abbreviated_tooltip(
                                        small_toggle("inline-node-byp", "BYP", bypass)
                                            .debug_selector(|| "inline-node-byp".to_string())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_graph_node_bypass_with_undo(
                                                    &nid_byp, !bypass,
                                                );
                                                cx.notify();
                                            })),
                                        "inline-node-byp",
                                        "BYP",
                                        cx,
                                    ))
                                })
                                .child(
                                    small_icon_toggle(
                                        "inline-graph-param-close",
                                        render_close_icon(TEXT_MUTED),
                                        false,
                                    )
                                    .debug_selector(|| "inline-graph-param-close".to_string())
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.state.graph_selection = None;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("inline-graph-param-scroll")
                        .debug_selector(|| "inline-graph-param-scroll".to_string())
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(self.render_node_params_controls(&node, "inline-", cx))
                        .child(
                            pill_button("inline-insp-del-node", "Delete Node", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.delete_selected_graph_target();
                                    cx.notify();
                                }),
                            ),
                        ),
                ),
        )
    }

    pub(crate) fn render_graph_inspector(
        &self,
        target: &GraphSelectionTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut content = div().flex().flex_col().gap_2();
        match target {
            GraphSelectionTarget::GraphNode(node_id) => {
                let graph = self.bridge.as_ref().and_then(|b| b.config().graph.as_ref());
                let node = graph
                    .and_then(|g| g.nodes.iter().find(|n| &n.id == node_id))
                    .cloned();
                if let Some(node) = node {
                    let in_group =
                        graph.is_some_and(|g| is_node_in_any_group(&node.id, &g.node_groups));
                    let nid_en = node.id.clone();
                    let nid_byp = node.id.clone();
                    let enabled = node.enabled;
                    let bypass = node.bypass;

                    content =
                        content
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(div().text_sm().text_color(rgb(TEXT_PRIMARY)).child(
                                        format!("{}: {}", node.kind.display_name(), node.id),
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(with_abbreviated_tooltip(
                                                on_off_toggle("node-en", enabled).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.set_graph_node_enabled_with_undo(
                                                            &nid_en, !enabled,
                                                        );
                                                        cx.notify();
                                                    }),
                                                ),
                                                "node-en",
                                                on_off_toggle_label(enabled),
                                                cx,
                                            ))
                                            .when(!in_group, |d| {
                                                d.child(with_abbreviated_tooltip(
                                                small_toggle("node-byp", "BYP", bypass)
                                                    .debug_selector(|| "node-byp".to_string())
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.set_graph_node_bypass_with_undo(
                                                                &nid_byp, !bypass,
                                                            );
                                                            cx.notify();
                                                        },
                                                    )),
                                                "node-byp",
                                                "BYP",
                                                cx,
                                            ))
                                            }),
                                    ),
                            )
                            .child(self.render_node_params_controls(&node, "", cx))
                            .child(pill_button("insp-del-node", "Delete Node", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.delete_selected_graph_target();
                                    cx.notify();
                                }),
                            ));
                } else {
                    content = content.child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Node not found"),
                    );
                }
            }
            GraphSelectionTarget::GraphEdge { from, to } => {
                content = content
                    .child(div().text_sm().text_color(rgb(TEXT_PRIMARY)).child(format!(
                        "Edge: {}.{} -> {}.{}",
                        from.node_id, from.port, to.node_id, to.port
                    )))
                    .child(
                        pill_button("insp-del-edge", "Disconnect Edge", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.delete_selected_graph_target();
                                cx.notify();
                            }),
                        ),
                    );
            }
            _ => {}
        }

        let _ = ACCENT_RED;
        content
    }

    fn render_node_params_controls(
        &self,
        node: &GraphNodeConfig,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut box_el = div().flex().flex_col().gap_1();
        match node.kind {
            GraphNodeKind::GainPan => {
                let specs = [
                    ("Gain", "gain_db", 0.0, 3.0, "dB", 1),
                    ("Pan", "pan", 0.0, 0.25, "", 2),
                ];
                for (label, key, default, step, unit, decimals) in specs {
                    let val = node_param_f64(node, key, default);
                    let display = if unit.is_empty() {
                        format!("{label}: {val:.decimals$}")
                    } else {
                        format!("{label}: {val:.decimals$} {unit}")
                    };
                    box_el = box_el.child(self.render_dsp_param_row(
                        &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
                    ));
                }
            }
            GraphNodeKind::Delay => {
                let val = node_param_f64(node, "delay_ms", 0.0);
                let display = format!("Delay: {val:.0} ms");
                box_el = box_el.child(self.render_dsp_param_row(
                    &node.id, node.kind, id_prefix, "delay_ms", display, val, 10.0, 0.0, cx,
                ));
            }
            GraphNodeKind::Compressor => {
                let specs = [
                    ("Threshold", "threshold_db", -18.0, 3.0, "dB", 0),
                    ("Ratio", "ratio", 4.0, 0.5, ":1", 1),
                    ("Attack", "attack_ms", 10.0, 5.0, "ms", 1),
                    ("Release", "release_ms", 100.0, 25.0, "ms", 0),
                    ("Makeup", "makeup_db", 0.0, 1.0, "dB", 1),
                ];
                for (label, key, default, step, unit, decimals) in specs {
                    let val = node_param_f64(node, key, default);
                    let display = format!("{label}: {val:.decimals$} {unit}");
                    box_el = box_el.child(self.render_dsp_param_row(
                        &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
                    ));
                }
            }
            GraphNodeKind::Limiter => {
                let specs = [
                    ("Ceiling", "ceiling_db", -1.0, 0.5, "dB", 1),
                    ("Release", "release_ms", 50.0, 10.0, "ms", 0),
                ];
                for (label, key, default, step, unit, decimals) in specs {
                    let val = node_param_f64(node, key, default);
                    let display = format!("{label}: {val:.decimals$} {unit}");
                    box_el = box_el.child(self.render_dsp_param_row(
                        &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
                    ));
                }
            }
            GraphNodeKind::NoiseGate => {
                let specs = [
                    ("Threshold", "threshold_db", -40.0, 5.0, "dB", 0),
                    ("Attack", "attack_ms", 2.0, 1.0, "ms", 1),
                    ("Release", "release_ms", 100.0, 25.0, "ms", 0),
                ];
                for (label, key, default, step, unit, decimals) in specs {
                    let val = node_param_f64(node, key, default);
                    let display = format!("{label}: {val:.decimals$} {unit}");
                    box_el = box_el.child(self.render_dsp_param_row(
                        &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
                    ));
                }
            }
            GraphNodeKind::Equalizer => {
                let specs = [
                    ("Low", "low_gain_db", 0.0, 1.0, "dB", 1),
                    ("Mid", "mid_gain_db", 0.0, 1.0, "dB", 1),
                    ("High", "high_gain_db", 0.0, 1.0, "dB", 1),
                ];
                for (label, key, default, step, unit, decimals) in specs {
                    let val = node_param_f64(node, key, default);
                    let display = format!("{label}: {val:+.decimals$} {unit}");
                    box_el = box_el.child(self.render_dsp_param_row(
                        &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
                    ));
                }
            }
            GraphNodeKind::NoiseSuppressor => {
                let specs = [
                    ("Strength", "strength", 0.7, 0.1, "", 2),
                    ("Threshold", "threshold_db", -35.0, 5.0, "dB", 0),
                ];
                for (label, key, default, step, unit, decimals) in specs {
                    let val = node_param_f64(node, key, default);
                    let display = if unit.is_empty() {
                        format!("{label}: {val:.decimals$}")
                    } else {
                        format!("{label}: {val:.decimals$} {unit}")
                    };
                    box_el = box_el.child(self.render_dsp_param_row(
                        &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
                    ));
                }
            }
            GraphNodeKind::VoiceConversion => {
                box_el = box_el.child(self.render_voice_conversion_controls(
                    node,
                    id_prefix,
                    "Calibrate 3s",
                    cx,
                ));
            }
            GraphNodeKind::VoiceProfile => {
                box_el = box_el.child(self.render_voice_profile_controls(node, id_prefix, cx));
            }
            GraphNodeKind::Input => {
                if let Some(dev_id) = node.device_id.as_deref()
                    && let Some(bridge) = self.bridge.as_ref()
                    && let Some((idx, inp)) = bridge
                        .config()
                        .inputs
                        .iter()
                        .enumerate()
                        .find(|(_, d)| d.id == dev_id)
                {
                    let cid = ChannelId(idx as u32);
                    let current_mode = self
                        .state
                        .channel(cid)
                        .map_or(inp.channel_mode, |c| c.channel_mode);
                    let prefix = format!("{id_prefix}in-chmode-");
                    box_el = box_el.child(self.render_input_channel_mode_row(
                        cid,
                        current_mode,
                        &prefix,
                        cx,
                    ));
                }
            }
            GraphNodeKind::BinauralPanner => {
                box_el = box_el.child(self.render_binaural_controls(node, id_prefix, cx));
            }
            GraphNodeKind::Reverb => {
                let specs = [
                    ("Room Size", "room_size", 0.5, 0.05, "", 2),
                    ("Damping", "damping", 0.5, 0.05, "", 2),
                    ("Pre-Delay", "pre_delay_ms", 10.0, 5.0, "ms", 0),
                    ("Low Cut", "low_cut_hz", 80.0, 10.0, "Hz", 0),
                    ("Width", "stereo_width", 1.0, 0.05, "", 2),
                    ("Mix", "mix_pct", 25.0, 5.0, "%", 0),
                ];
                for (label, key, default, step, unit, decimals) in specs {
                    let val = node_param_f64(node, key, default);
                    let display = if unit.is_empty() {
                        format!("{label}: {val:.decimals$}")
                    } else {
                        format!("{label}: {val:.decimals$} {unit}")
                    };
                    box_el = box_el.child(self.render_dsp_param_row(
                        &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
                    ));
                }
            }
            GraphNodeKind::VoiceIsolation => {
                box_el = box_el.child(self.render_voice_isolation_controls(node, id_prefix, cx));
            }
            _ => {}
        }
        box_el
    }

    fn render_voice_isolation_controls(
        &self,
        node: &GraphNodeConfig,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current_preset = node_voice_isolation_preset(node);
        let ns_enabled = node_param_bool(node, "ns_enabled", current_preset.defaults().ns_enabled);
        let aec_enabled =
            node_param_bool(node, "aec_enabled", current_preset.defaults().aec_enabled);
        let ref_connected = self
            .bridge
            .as_ref()
            .and_then(|b| b.config().graph.as_ref())
            .is_some_and(|g| node_has_ref_in_edge(g, &node.id));
        let cur_delay = node_param_f64(node, "aec_delay_ms", 0.0);

        let mut presets_row = div().flex().flex_wrap().items_center().gap_1();
        for preset in VoiceIsolationPreset::ALL {
            let active = current_preset == preset;
            let btn_id = format!("{id_prefix}vi-preset-{}-{}", node.id, preset.as_str());
            let dbg_id = btn_id.clone();
            let nid = node.id.clone();
            presets_row = presets_row.child(
                small_toggle(btn_id, preset.display_name(), active)
                    .debug_selector(move || dbg_id.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ =
                            this.apply_voice_isolation_preset_with_undo(&nid, preset, cur_delay);
                        cx.notify();
                    })),
            );
        }

        let ns_toggle_id = format!("{id_prefix}vi-ns-enabled-{}", node.id);
        let ns_dbg_id = ns_toggle_id.clone();
        let nid_ns = node.id.clone();
        let aec_toggle_id = format!("{id_prefix}vi-aec-enabled-{}", node.id);
        let aec_dbg_id = aec_toggle_id.clone();
        let nid_aec = node.id.clone();

        let toggles_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                small_toggle(ns_toggle_id, "Noise Suppression", ns_enabled)
                    .debug_selector(move || ns_dbg_id.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dispatch_with_undo(
                            crate::state_actions::StateAction::SetGraphNodeParam {
                                node_id: nid_ns.clone(),
                                key: "ns_enabled".to_string(),
                                value: toml::Value::Boolean(!ns_enabled),
                            },
                        );
                        cx.notify();
                    })),
            )
            .child(
                small_toggle(aec_toggle_id, "Echo Cancel (AEC)", aec_enabled)
                    .debug_selector(move || aec_dbg_id.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dispatch_with_undo(
                            crate::state_actions::StateAction::SetGraphNodeParam {
                                node_id: nid_aec.clone(),
                                key: "aec_enabled".to_string(),
                                value: toml::Value::Boolean(!aec_enabled),
                            },
                        );
                        cx.notify();
                    })),
            );

        let mut col = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child("Preset"))
            .child(presets_row)
            .child(toggles_row);

        if !ref_connected {
            let hint_id = format!("{id_prefix}vi-ref-hint-{}", node.id);
            let hint_dbg = hint_id.clone();
            col = col.child(
                div()
                    .id(hint_id)
                    .debug_selector(move || hint_dbg.clone())
                    .text_xs()
                    .text_color(rgb(ACCENT_AMBER))
                    .child("スピーカー音を消すには System Audio 等を ref_in へ接続"),
            );
        }

        let defaults = VoiceIsolationPreset::Standard.defaults();
        let specs = [
            (
                "NS Strength",
                "ns_strength",
                f64::from(defaults.ns_strength),
                0.05,
                "",
                2,
            ),
            (
                "AEC Strength",
                "aec_strength",
                f64::from(defaults.aec_strength),
                0.05,
                "",
                2,
            ),
            (
                "RES",
                "residual_echo_suppression",
                f64::from(defaults.residual_echo_suppression),
                0.05,
                "",
                2,
            ),
            ("Delay (ms)", "aec_delay_ms", 0.0, 5.0, "ms", 0),
            (
                "Voice Gate (dB)",
                "voice_gate_threshold_db",
                f64::from(defaults.voice_gate_threshold_db),
                2.0,
                "dB",
                0,
            ),
        ];
        for (label, key, default, step, unit, decimals) in specs {
            let val = node_param_f64(node, key, default);
            let display = if unit.is_empty() {
                format!("{label}: {val:.decimals$}")
            } else {
                format!("{label}: {val:.decimals$} {unit}")
            };
            col = col.child(self.render_dsp_param_row(
                &node.id, node.kind, id_prefix, key, display, val, step, default, cx,
            ));
        }

        let latency_id = format!("{id_prefix}vi-latency-{}", node.id);
        let latency_dbg = latency_id.clone();
        col.child(
            div()
                .id(latency_id)
                .debug_selector(move || latency_dbg.clone())
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child("Algorithmic Latency: 10.0 ms (480 frames @ 48 kHz)"),
        )
    }

    /// Applies a [`VoiceIsolationPreset`] atomically via `StateAction::SetGraph`
    /// as a single Undo step (root ADR 0193 §4).
    pub fn apply_voice_isolation_preset_with_undo(
        &mut self,
        node_id: &str,
        preset: VoiceIsolationPreset,
        aec_delay_ms: f64,
    ) -> bool {
        let Some(mut graph) = self.current_graph_snapshot() else {
            return false;
        };
        let Some(node) = graph.nodes.iter_mut().find(|n| n.id == node_id) else {
            return false;
        };
        if node.kind != GraphNodeKind::VoiceIsolation {
            return false;
        }
        node.params = preset.to_params_map(aec_delay_ms);
        self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph })
    }

    fn render_voice_profile_controls(
        &self,
        node: &GraphNodeConfig,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_id = node
            .params
            .get("profile_id")
            .and_then(toml::Value::as_str)
            .map(ToString::to_string);
        let summary = dsp_node_param_summary(node).unwrap_or_else(|| "(none)".to_string());
        let profiles = self
            .bridge
            .as_ref()
            .map(|b| b.profiles().to_vec())
            .unwrap_or_default();

        let mut presets_row = div().flex().flex_wrap().items_center().gap_1();
        for &preset in BUILT_IN_VOICE_PRESETS {
            let preset_id = preset.id();
            let active = selected_id.as_deref() == Some(preset_id);
            let btn_id = format!("{id_prefix}vp-preset-{}-{preset_id}", node.id);
            let dbg_id = btn_id.clone();
            let nid = node.id.clone();
            presets_row = presets_row.child(
                small_toggle(btn_id, preset.display_name(), active)
                    .debug_selector(move || dbg_id.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let profile = this.bridge.as_mut().and_then(|b| {
                            b.profiles()
                                .iter()
                                .find(|p| p.id == preset_id)
                                .cloned()
                                .or_else(|| b.ensure_preset_profile(preset).ok())
                        });
                        if let Some(profile) = profile {
                            let _ = this.set_voice_profile_node_with_undo(&nid, &profile);
                        }
                        cx.notify();
                    })),
            );
        }

        let custom_profiles: Vec<_> = profiles
            .into_iter()
            .filter(|p| !BUILT_IN_VOICE_PRESETS.iter().any(|b| b.id() == p.id))
            .collect();

        let mut col = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(format!("Profile: {summary}")),
            )
            .child(presets_row);

        if !custom_profiles.is_empty() {
            let mut custom_row = div().flex().flex_wrap().items_center().gap_1();
            for prof in custom_profiles {
                let active = selected_id.as_deref() == Some(prof.id.as_str());
                let btn_id = format!("{id_prefix}vp-profile-{}-{}", node.id, prof.id);
                let dbg_id = btn_id.clone();
                let nid = node.id.clone();
                let label = prof.name.clone();
                custom_row = custom_row.child(
                    small_toggle(btn_id, label, active)
                        .debug_selector(move || dbg_id.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.set_voice_profile_node_with_undo(&nid, &prof);
                            cx.notify();
                        })),
                );
            }
            col = col.child(custom_row);
        }

        col
    }

    pub(crate) fn render_voice_conversion_controls(
        &self,
        node: &GraphNodeConfig,
        id_prefix: &str,
        calibrate_label: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut box_el = div().flex().flex_col().gap_1();
        let current_mode = node_voice_mode(node);
        let mode_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child("Mode"))
            .child(
                div().flex().gap_1().children(
                    [
                        (VoiceTuningMode::Manual, "Manual", "vc-mode-manual"),
                        (VoiceTuningMode::Sampled, "Sampled", "vc-mode-sampled"),
                        (VoiceTuningMode::LiveDynamic, "Live", "vc-mode-live"),
                    ]
                    .into_iter()
                    .map(|(mode, label, btn_id)| {
                        let nid = node.id.clone();
                        let active = current_mode == mode;
                        let full_id = format!("{id_prefix}{btn_id}");
                        let dbg_id = full_id.clone();
                        pill_button(full_id, label, active)
                            .debug_selector(move || dbg_id.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch_with_undo(
                                    crate::state_actions::StateAction::SetGraphNodeParam {
                                        node_id: nid.clone(),
                                        key: "voice_tuning_mode".to_string(),
                                        value: toml::Value::String(mode.as_str().to_string()),
                                    },
                                );
                                cx.notify();
                            }))
                    }),
                ),
            );
        box_el = box_el.child(mode_row);

        let current_latency = node_voice_latency_mode(node);
        let latency_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child("Latency"))
            .child(
                div().flex().gap_1().children(
                    [
                        (
                            VoiceConversionLatencyMode::Standard,
                            "Std 512",
                            "vc-latency-standard",
                        ),
                        (
                            VoiceConversionLatencyMode::LowLatency,
                            "Low 256",
                            "vc-latency-low-latency",
                        ),
                    ]
                    .into_iter()
                    .map(|(mode, label, btn_id)| {
                        let nid = node.id.clone();
                        let active = current_latency == mode;
                        let full_id = format!("{id_prefix}{btn_id}");
                        let dbg_id = full_id.clone();
                        pill_button(full_id, label, active)
                            .debug_selector(move || dbg_id.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch_with_undo(
                                    crate::state_actions::StateAction::SetGraphNodeParam {
                                        node_id: nid.clone(),
                                        key: "latency_mode".to_string(),
                                        value: toml::Value::String(mode.as_str().to_string()),
                                    },
                                );
                                cx.notify();
                            }))
                    }),
                ),
            );
        box_el = box_el.child(latency_row);

        let specs = [
            ("Pitch", "pitch_semitones", 0.0, 0.5, "st", 1, true),
            ("Formant", "formant_shift_st", 0.0, 0.5, "st", 1, true),
            ("Width", "stereo_width_pct", 100.0, 10.0, "%", 0, false),
            ("Mix", "mix_pct", 100.0, 10.0, "%", 0, false),
            ("Breathiness", "breathiness_pct", 0.0, 5.0, "%", 0, false),
            ("Tilt", "spectral_tilt_db", 0.0, 0.5, "dB", 1, true),
        ];
        for (label, key, default, step, unit, decimals, signed) in specs {
            let val = node_param_f64(node, key, default);
            let display = if signed {
                format!("{label}: {val:+.decimals$} {unit}")
            } else {
                format!("{label}: {val:.decimals$} {unit}")
            };
            box_el = box_el.child(self.render_dsp_param_row_with_prefix(
                &node.id, node.kind, key, display, val, step, default, id_prefix, cx,
            ));
        }

        let is_calibrating = self.is_voice_calibration_in_progress();
        let is_calibrating_this_node =
            self.voice_calibration_node_id.as_deref() == Some(node.id.as_str());
        let baseline_f0 = node_param_f64(node, "baseline_f0_hz", 0.0);
        let live_label = if is_calibrating_this_node {
            "Calibrating baseline...".to_string()
        } else if baseline_f0 > 0.0 {
            format!("Baseline: {baseline_f0:.1} Hz | Mode: {current_mode}")
        } else {
            format!("Live Adaptation: {current_mode}")
        };
        let cal_nid = node.id.clone();
        let cal_id = format!("{id_prefix}vc-calibrate-sample");
        let cal_dbg = cal_id.clone();
        let cal_button = if is_calibrating {
            pill_button_disabled(cal_id, "Calibrating...").debug_selector(move || cal_dbg.clone())
        } else {
            pill_button(cal_id, calibrate_label, false)
                .debug_selector(move || cal_dbg.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.start_voice_calibration(cal_nid.clone());
                    cx.notify();
                }))
        };
        box_el = box_el.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(live_label),
                )
                .child(div().flex_shrink_0().child(cal_button)),
        );
        box_el
    }

    pub(crate) fn render_binaural_controls(
        &self,
        node: &GraphNodeConfig,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut box_el = div().flex().flex_col().gap_1();
        let current_mode = node_binaural_mode(node);
        let az_deg = node_param_f64(node, "azimuth_deg", 0.0) as f32;
        let elev_deg = node_param_f64(node, "elevation_deg", 0.0) as f32;
        let dist_m = node_param_f64(node, "distance_m", 1.0) as f32;
        let yaw_deg = node_param_f64(node, "reference_yaw_deg", 0.0) as f32;
        let eff_deg = effective_binaural_azimuth_deg(az_deg, yaw_deg);
        let active_dir = BinauralDirectionPreset::from_effective_azimuth(eff_deg);

        // 1. Mode toggle (ITD+ILD / HRTF)
        let mode_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child("Mode"))
            .child(
                div().flex().gap_1().children(
                    [
                        (BinauralMode::ItdIld, "ITD+ILD", "bin-mode-itd"),
                        (BinauralMode::Hrtf, "HRTF", "bin-mode-hrtf"),
                    ]
                    .into_iter()
                    .map(|(mode, label, btn_id)| {
                        let nid = node.id.clone();
                        let active = current_mode == mode;
                        let full_id = format!("{id_prefix}{btn_id}");
                        let dbg_id = full_id.clone();
                        pill_button(full_id, label, active)
                            .min_h(px(24.0))
                            .py_0()
                            .px_2()
                            .text_xs()
                            .debug_selector(move || dbg_id.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_graph_node_param_with_undo(
                                    &nid,
                                    "binaural_mode",
                                    toml::Value::String(mode.as_str().to_string()),
                                );
                                cx.notify();
                            }))
                    }),
                ),
            );
        box_el = box_el.child(mode_row);

        let current_latency = node_voice_latency_mode(node);
        let latency_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child("Latency"))
            .child(
                div().flex().gap_1().children(
                    [
                        (
                            VoiceConversionLatencyMode::Standard,
                            "Std 512",
                            "vc-latency-standard",
                        ),
                        (
                            VoiceConversionLatencyMode::LowLatency,
                            "Low 256",
                            "vc-latency-low-latency",
                        ),
                    ]
                    .into_iter()
                    .map(|(mode, label, btn_id)| {
                        let nid = node.id.clone();
                        let active = current_latency == mode;
                        let full_id = format!("{id_prefix}{btn_id}");
                        let dbg_id = full_id.clone();
                        pill_button(full_id, label, active)
                            .debug_selector(move || dbg_id.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch_with_undo(
                                    crate::state_actions::StateAction::SetGraphNodeParam {
                                        node_id: nid.clone(),
                                        key: "latency_mode".to_string(),
                                        value: toml::Value::String(mode.as_str().to_string()),
                                    },
                                );
                                cx.notify();
                            }))
                    }),
                ),
            );
        box_el = box_el.child(latency_row);

        // 2. Mic-relative direction label + Set Mic Front button
        let set_front_nid = node.id.clone();
        let set_front_id = format!("{id_prefix}bin-set-mic-front");
        let set_front_dbg = set_front_id.clone();
        box_el = box_el.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(format!("Mic Dir: {} ({eff_deg:+.0}°)", active_dir.label())),
                )
                .child(
                    pill_button(set_front_id, "Set Mic Front", false)
                        .min_h(px(24.0))
                        .py_0()
                        .px_2()
                        .text_xs()
                        .debug_selector(move || set_front_dbg.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_graph_node_param_with_undo(
                                &set_front_nid,
                                "reference_yaw_deg",
                                toml::Value::Float(f64::from(az_deg)),
                            );
                            cx.notify();
                        })),
                ),
        );

        // 3. 8-way direction compass (3x3 grid with Mic 0° in center)
        let compass_rows = [
            [
                Some((BinauralDirectionPreset::FrontLeft, "FL", "bin-dir-fl")),
                Some((BinauralDirectionPreset::Front, "Front", "bin-dir-front")),
                Some((BinauralDirectionPreset::FrontRight, "FR", "bin-dir-fr")),
            ],
            [
                Some((BinauralDirectionPreset::Left, "Left", "bin-dir-left")),
                None,
                Some((BinauralDirectionPreset::Right, "Right", "bin-dir-right")),
            ],
            [
                Some((BinauralDirectionPreset::BackLeft, "BL", "bin-dir-bl")),
                Some((BinauralDirectionPreset::Back, "Back", "bin-dir-back")),
                Some((BinauralDirectionPreset::BackRight, "BR", "bin-dir-br")),
            ],
        ];

        let mut compass = div().flex().flex_col().gap_1();
        for row_cells in compass_rows {
            let mut row_el = div().flex().items_center().justify_between().gap_1();
            for cell in row_cells {
                if let Some((preset, label, btn_id)) = cell {
                    let nid = node.id.clone();
                    let full_id = format!("{id_prefix}{btn_id}");
                    let dbg_id = full_id.clone();
                    let active = active_dir == preset;
                    row_el = row_el.child(with_abbreviated_tooltip(
                        pill_button(full_id.clone(), label, active)
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(22.0))
                            .py_0()
                            .px_1()
                            .text_xs()
                            .debug_selector(move || dbg_id.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = binaural_preset_target_azimuth(preset, yaw_deg) as f64;
                                this.set_graph_node_param_with_undo(
                                    &nid,
                                    "azimuth_deg",
                                    toml::Value::Float(target),
                                );
                                cx.notify();
                            })),
                        full_id,
                        label,
                        cx,
                    ));
                } else {
                    let nid = node.id.clone();
                    let full_id = format!("{id_prefix}bin-mic-reset");
                    let dbg_id = full_id.clone();
                    row_el = row_el.child(with_abbreviated_tooltip(
                        pill_button(full_id.clone(), "Mic 0°", yaw_deg.abs() < 0.5)
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(22.0))
                            .py_0()
                            .px_1()
                            .text_xs()
                            .debug_selector(move || dbg_id.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_graph_node_param_with_undo(
                                    &nid,
                                    "reference_yaw_deg",
                                    toml::Value::Float(0.0),
                                );
                                cx.notify();
                            })),
                        full_id,
                        "Mic 0°",
                        cx,
                    ));
                }
            }
            compass = compass.child(row_el);
        }
        box_el = box_el.child(compass);

        // 4. 2D top-down spatial pad (144x144) + vertical elevation bar (24x144)
        let is_inline = id_prefix == "inline-";
        let pad_id = format!("{id_prefix}bin-spatial-pad");
        let pad_dbg = pad_id.clone();
        let pad_nid_down = node.id.clone();
        let pad_nid_move = node.id.clone();
        let pad_bounds_paint = if is_inline {
            Rc::clone(&self.inline_binaural_pad_bounds)
        } else {
            Rc::clone(&self.binaural_pad_bounds)
        };
        let pad = div()
            .id(pad_id)
            .debug_selector(move || pad_dbg.clone())
            .flex_shrink_0()
            .w(px(144.0))
            .h(px(144.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(0x10131a))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.drag_start_graph_snapshot = this.current_graph_snapshot();
                    this.drag_start_config_snapshot = Some(this.desired_config.clone());
                    this.binaural_dragging_node = Some((pad_nid_down.clone(), is_inline));
                    this.apply_binaural_pad_drag(&pad_nid_down, is_inline, event.position);
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if this
                        .binaural_dragging_node
                        .as_ref()
                        .map(|(id, _)| id.as_str())
                        != Some(pad_nid_move.as_str())
                    {
                        return;
                    }
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.finish_binaural_drag();
                        return;
                    }
                    let inline_drag = this
                        .binaural_dragging_node
                        .as_ref()
                        .is_some_and(|(_, i)| *i);
                    this.apply_binaural_pad_drag(&pad_nid_move, inline_drag, event.position);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_binaural_drag();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_binaural_drag();
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        *pad_bounds_paint.borrow_mut() = Some(bounds);
                    },
                    move |bounds, _, window, _cx| {
                        paint_binaural_pad(bounds, az_deg, dist_m, yaw_deg, window);
                    },
                )
                .size_full(),
            );

        let elev_id = format!("{id_prefix}bin-elev-bar");
        let elev_dbg = elev_id.clone();
        let elev_nid_down = node.id.clone();
        let elev_nid_move = node.id.clone();
        let elev_bounds_paint = if is_inline {
            Rc::clone(&self.inline_binaural_elev_bounds)
        } else {
            Rc::clone(&self.binaural_elev_bounds)
        };
        let elev_bar = div()
            .id(elev_id)
            .debug_selector(move || elev_dbg.clone())
            .flex_shrink_0()
            .w(px(24.0))
            .h(px(144.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(0x10131a))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.drag_start_graph_snapshot = this.current_graph_snapshot();
                    this.drag_start_config_snapshot = Some(this.desired_config.clone());
                    this.binaural_elev_dragging_node = Some((elev_nid_down.clone(), is_inline));
                    this.apply_binaural_elev_drag(&elev_nid_down, is_inline, event.position);
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if this
                        .binaural_elev_dragging_node
                        .as_ref()
                        .map(|(id, _)| id.as_str())
                        != Some(elev_nid_move.as_str())
                    {
                        return;
                    }
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.finish_binaural_drag();
                        return;
                    }
                    let inline_drag = this
                        .binaural_elev_dragging_node
                        .as_ref()
                        .is_some_and(|(_, i)| *i);
                    this.apply_binaural_elev_drag(&elev_nid_move, inline_drag, event.position);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_binaural_drag();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_binaural_drag();
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        *elev_bounds_paint.borrow_mut() = Some(bounds);
                    },
                    move |bounds, _, window, _cx| {
                        paint_binaural_elev_bar(bounds, elev_deg, window);
                    },
                )
                .size_full(),
            );

        box_el = box_el.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(pad)
                .child(elev_bar),
        );

        // 5. Numeric fine-tune rows
        let specs = [
            ("Azimuth", "azimuth_deg", 0.0, 15.0, "°", 0, true),
            ("Elevation", "elevation_deg", 0.0, 15.0, "°", 0, true),
            ("Distance", "distance_m", 1.0, 0.5, "m", 1, false),
            ("Mic Yaw", "reference_yaw_deg", 0.0, 15.0, "°", 0, true),
        ];
        for (label, key, default, step, unit, decimals, signed) in specs {
            let val = node_param_f64(node, key, default);
            let display = if signed {
                format!("{label}: {val:+.decimals$}{unit}")
            } else {
                format!("{label}: {val:.decimals$}{unit}")
            };
            box_el = box_el.child(self.render_dsp_param_row_with_prefix(
                &node.id, node.kind, key, display, val, step, default, id_prefix, cx,
            ));
        }

        box_el
    }

    fn apply_binaural_pad_drag(
        &mut self,
        node_id: &str,
        is_inline: bool,
        pos: gpui::Point<Pixels>,
    ) {
        let bounds_ref = if is_inline {
            &self.inline_binaural_pad_bounds
        } else {
            &self.binaural_pad_bounds
        };
        let Some(bounds) = *bounds_ref.borrow() else {
            return;
        };
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        if w <= 2.0 || h <= 2.0 {
            return;
        }
        let x0: f32 = bounds.origin.x.into();
        let y0: f32 = bounds.origin.y.into();
        let lx = f32::from(pos.x) - x0;
        let ly = f32::from(pos.y) - y0;
        let (az, dist) = binaural_pad_pos_to_polar(lx, ly, w, h);
        let _ = self.set_graph_node_param_live(
            node_id,
            "azimuth_deg",
            toml::Value::Float(f64::from(az)),
        );
        let _ = self.set_graph_node_param_live(
            node_id,
            "distance_m",
            toml::Value::Float(f64::from(dist)),
        );
    }

    fn apply_binaural_elev_drag(
        &mut self,
        node_id: &str,
        is_inline: bool,
        pos: gpui::Point<Pixels>,
    ) {
        let bounds_ref = if is_inline {
            &self.inline_binaural_elev_bounds
        } else {
            &self.binaural_elev_bounds
        };
        let Some(bounds) = *bounds_ref.borrow() else {
            return;
        };
        let h: f32 = bounds.size.height.into();
        if h <= 2.0 {
            return;
        }
        let y0: f32 = bounds.origin.y.into();
        let norm_y = ((f32::from(pos.y) - y0) / h).clamp(0.0, 1.0);
        let elev = ((1.0 - 2.0 * norm_y) * 90.0)
            .clamp(BINAURAL_MIN_ELEVATION_DEG, BINAURAL_MAX_ELEVATION_DEG);
        let _ = self.set_graph_node_param_live(
            node_id,
            "elevation_deg",
            toml::Value::Float(f64::from(elev)),
        );
    }

    fn finish_binaural_drag(&mut self) {
        self.binaural_dragging_node = None;
        self.binaural_elev_dragging_node = None;
        let _ = self.drag_start_graph_snapshot.take();
        let _ = self.finish_config_drag();
    }

    #[allow(clippy::too_many_arguments)]
    fn render_dsp_param_row(
        &self,
        node_id: &str,
        kind: GraphNodeKind,
        id_prefix: &str,
        key: &'static str,
        display: String,
        value: f64,
        step: f64,
        default: f64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_dsp_param_row_with_prefix(
            node_id, kind, key, display, value, step, default, id_prefix, cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_dsp_param_row_with_prefix(
        &self,
        node_id: &str,
        kind: GraphNodeKind,
        key: &'static str,
        display: String,
        value: f64,
        step: f64,
        default: f64,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let nid_m = node_id.to_string();
        let nid_p = node_id.to_string();
        let nid_r = node_id.to_string();
        let nid_s = node_id.to_string();
        let id_m = format!("{id_prefix}dsp-{key}-minus");
        let id_p = format!("{id_prefix}dsp-{key}-plus");
        let id_r = format!("{id_prefix}dsp-{key}-reset");
        let slider_id = format!("{id_prefix}dsp-{key}-slider");

        let dbg_m = id_m.clone();
        let dbg_p = id_p.clone();
        let dbg_r = id_r.clone();
        let dbg_s = slider_id.clone();

        let (min, max) = dsp_node_param_range(kind, key);
        let drag_step = dsp_param_slider_step(kind, key);
        let ratio = param_value_to_ratio(value, min, max) as f32;
        let bounds_map = Rc::clone(&self.dsp_slider_bounds_map);
        let slider_id_down = slider_id.clone();
        let slider_id_paint = slider_id.clone();

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(display))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                pill_button(id_m, "-", false)
                                    .debug_selector(move || dbg_m.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = clamp_dsp_node_param(kind, key, value - step);
                                        this.set_graph_node_param_with_undo(
                                            &nid_m,
                                            key,
                                            toml::Value::Float(next),
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(id_p, "+", false)
                                    .debug_selector(move || dbg_p.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = clamp_dsp_node_param(kind, key, value + step);
                                        this.set_graph_node_param_with_undo(
                                            &nid_p,
                                            key,
                                            toml::Value::Float(next),
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(id_r, "Reset", false)
                                    .debug_selector(move || dbg_r.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = clamp_dsp_node_param(kind, key, default);
                                        this.set_graph_node_param_with_undo(
                                            &nid_r,
                                            key,
                                            toml::Value::Float(next),
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(slider_id))
                    .debug_selector(move || dbg_s.clone())
                    .w_full()
                    .h(px(DSP_SLIDER_HEIGHT_PX))
                    .min_h(px(DSP_SLIDER_HEIGHT_PX))
                    .cursor_ew_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let bounds_opt = this
                                .dsp_slider_bounds_map
                                .borrow()
                                .get(&slider_id_down)
                                .copied();
                            let Some((left_x, width)) = bounds_opt else {
                                return;
                            };
                            if width <= 1.0 {
                                return;
                            }
                            this.drag_start_graph_snapshot = this.current_graph_snapshot();
                            this.drag_start_config_snapshot = Some(this.desired_config.clone());
                            let pos_x: f32 = event.position.x.into();
                            let r = ((pos_x - left_x) / width).clamp(0.0, 1.0) as f64;
                            let (pmin, pmax) = dsp_node_param_range(kind, key);
                            let next = clamp_dsp_node_param(
                                kind,
                                key,
                                ratio_to_param_value(r, pmin, pmax, drag_step),
                            );
                            let curr_val = this
                                .current_graph_snapshot()
                                .and_then(|g| g.nodes.iter().find(|n| n.id == nid_s).cloned())
                                .map(|n| node_param_f64(&n, key, default));
                            if curr_val.is_none_or(|c| (c - next).abs() > f64::EPSILON) {
                                this.set_graph_node_param_live(
                                    &nid_s,
                                    key,
                                    toml::Value::Float(next),
                                );
                            }
                            this.dragging_dsp_param = Some(DspParamDragState {
                                slider_id: slider_id_down.clone(),
                                node_id: nid_s.clone(),
                                kind,
                                key,
                                drag_step,
                                left_x,
                                width,
                            });
                            cx.notify();
                        }),
                    )
                    .child(
                        canvas(
                            move |_, _, _| {},
                            move |bounds, _, window, _| {
                                let origin_x: f32 = bounds.origin.x.into();
                                let origin_y: f32 = bounds.origin.y.into();
                                let w: f32 = bounds.size.width.into();
                                let h: f32 = bounds.size.height.into();
                                bounds_map
                                    .borrow_mut()
                                    .insert(slider_id_paint.clone(), (origin_x, w));

                                let track_h = DSP_SLIDER_TRACK_HEIGHT_PX;
                                let track_y = origin_y + (h - track_h) * 0.5;
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(px(origin_x), px(track_y)),
                                        size(px(w), px(track_h)),
                                    ),
                                    gpui::Corners::all(px(track_h * 0.5)),
                                    rgb(BG_TRACK),
                                    gpui::Edges::all(px(1.0)),
                                    rgb(BORDER_SUBTLE),
                                    gpui::BorderStyle::Solid,
                                ));

                                let fill_w = (w * ratio).clamp(0.0, w);
                                if fill_w > 0.5 {
                                    window.paint_quad(quad(
                                        Bounds::new(
                                            point(px(origin_x), px(track_y)),
                                            size(px(fill_w), px(track_h)),
                                        ),
                                        gpui::Corners::all(px(track_h * 0.5)),
                                        rgb(ACCENT_BLUE),
                                        gpui::Edges::default(),
                                        rgb(ACCENT_BLUE),
                                        gpui::BorderStyle::Solid,
                                    ));
                                }

                                let thumb_w = DSP_SLIDER_THUMB_WIDTH_PX;
                                let thumb_h = DSP_SLIDER_THUMB_HEIGHT_PX;
                                let thumb_x = (origin_x + fill_w - thumb_w * 0.5)
                                    .clamp(origin_x, (origin_x + w - thumb_w).max(origin_x));
                                let thumb_y = origin_y + (h - thumb_h) * 0.5;
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(px(thumb_x), px(thumb_y)),
                                        size(px(thumb_w), px(thumb_h)),
                                    ),
                                    gpui::Corners::all(px(2.0)),
                                    rgb(TEXT_PRIMARY),
                                    gpui::Edges::default(),
                                    rgb(TEXT_PRIMARY),
                                    gpui::BorderStyle::Solid,
                                ));
                            },
                        )
                        .size_full(),
                    ),
            )
    }
}

pub(crate) fn node_param_f64(node: &GraphNodeConfig, key: &str, default: f64) -> f64 {
    node.params
        .get(key)
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

fn node_voice_mode(node: &GraphNodeConfig) -> VoiceTuningMode {
    match node.params.get("voice_tuning_mode") {
        Some(toml::Value::String(s)) => {
            VoiceTuningMode::parse(s).unwrap_or(VoiceTuningMode::Manual)
        }
        Some(toml::Value::Float(f)) => VoiceTuningMode::from_param_f32(*f as f32),
        Some(toml::Value::Integer(i)) => VoiceTuningMode::from_param_f32(*i as f32),
        _ => VoiceTuningMode::Manual,
    }
}

fn node_voice_latency_mode(node: &GraphNodeConfig) -> VoiceConversionLatencyMode {
    match node.params.get("latency_mode") {
        Some(toml::Value::String(s)) => {
            VoiceConversionLatencyMode::parse(s).unwrap_or(VoiceConversionLatencyMode::Standard)
        }
        Some(toml::Value::Float(f)) => VoiceConversionLatencyMode::from_param_f32(*f as f32),
        Some(toml::Value::Integer(i)) => VoiceConversionLatencyMode::from_param_f32(*i as f32),
        _ => VoiceConversionLatencyMode::Standard,
    }
}

fn node_binaural_mode(node: &GraphNodeConfig) -> BinauralMode {
    match node.params.get("binaural_mode") {
        Some(toml::Value::String(s)) => BinauralMode::parse(s).unwrap_or(BinauralMode::ItdIld),
        Some(toml::Value::Float(f)) => BinauralMode::from_param_f32(*f as f32),
        Some(toml::Value::Integer(i)) => BinauralMode::from_param_f32(*i as f32),
        _ => BinauralMode::ItdIld,
    }
}

/// Converts local 2D pad coordinates `(local_x, local_y)` into `(azimuth_deg, distance_m)`.
#[must_use]
pub fn binaural_pad_pos_to_polar(
    local_x: f32,
    local_y: f32,
    width: f32,
    height: f32,
) -> (f32, f32) {
    let w = width.max(1.0);
    let h = height.max(1.0);
    let cx = w * 0.5;
    let cy = h * 0.5;
    let r_max = (0.44 * w.min(h)).max(1.0);
    let dx = local_x - cx;
    let dy = cy - local_y;
    let az = if dx == 0.0 && dy == 0.0 {
        0.0
    } else {
        wrap_azimuth_deg(dx.atan2(dy) * 180.0 / PI)
    };
    let r_norm = (dx.hypot(dy) / r_max).clamp(0.0, 1.0);
    let dist = (BINAURAL_MIN_DISTANCE_M
        * (BINAURAL_MAX_DISTANCE_M / BINAURAL_MIN_DISTANCE_M).powf(r_norm))
    .clamp(BINAURAL_MIN_DISTANCE_M, BINAURAL_MAX_DISTANCE_M);
    (az, dist)
}

/// Converts `(azimuth_deg, distance_m)` into normalized 2D pad coordinates `(norm_x, norm_y)` in `0..=1`.
#[must_use]
pub fn binaural_polar_to_pad_norm(azimuth_deg: f32, distance_m: f32) -> (f32, f32) {
    let az_rad = wrap_azimuth_deg(azimuth_deg) * (PI / 180.0);
    let d = distance_m.clamp(BINAURAL_MIN_DISTANCE_M, BINAURAL_MAX_DISTANCE_M);
    let r_norm = ((d / BINAURAL_MIN_DISTANCE_M).ln()
        / (BINAURAL_MAX_DISTANCE_M / BINAURAL_MIN_DISTANCE_M).ln())
    .clamp(0.0, 1.0);
    let nx = (0.5 + 0.44 * r_norm * az_rad.sin()).clamp(0.0, 1.0);
    let ny = (0.5 - 0.44 * r_norm * az_rad.cos()).clamp(0.0, 1.0);
    (nx, ny)
}

fn paint_binaural_pad(
    bounds: Bounds<Pixels>,
    az_deg: f32,
    dist_m: f32,
    yaw_deg: f32,
    window: &mut Window,
) {
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let cx = x0 + w * 0.5;
    let cy = y0 + h * 0.5;
    let r_max = 0.44 * w.min(h);

    // Concentric distance rings at 1 m, 5 m, 20 m
    for ring_dist in [1.0_f32, 5.0, 20.0] {
        let r_norm = ((ring_dist / BINAURAL_MIN_DISTANCE_M).ln()
            / (BINAURAL_MAX_DISTANCE_M / BINAURAL_MIN_DISTANCE_M).ln())
        .clamp(0.0, 1.0);
        let radius = r_max * r_norm;
        let mut pb = PathBuilder::stroke(px(1.0));
        const SEGMENTS: usize = 36;
        for s in 0..=SEGMENTS {
            let ang = (s as f32 / SEGMENTS as f32) * 2.0 * PI;
            let pt = point(px(cx + radius * ang.sin()), px(cy - radius * ang.cos()));
            if s == 0 {
                pb.move_to(pt);
            } else {
                pb.line_to(pt);
            }
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, rgb(0x2a3242));
        }
    }

    // Diagonal & cardinal guide lines
    for deg in [0.0_f32, 45.0, 90.0, 135.0] {
        let rad = deg * (PI / 180.0);
        let dx = r_max * rad.sin();
        let dy = r_max * rad.cos();
        let mut pb = PathBuilder::stroke(px(1.0));
        pb.move_to(point(px(cx - dx), px(cy + dy)));
        pb.line_to(point(px(cx + dx), px(cy - dy)));
        if let Ok(path) = pb.build() {
            window.paint_path(path, rgb(0x232936));
        }
    }

    // Microphone front reference ray
    let yaw_rad = wrap_azimuth_deg(yaw_deg) * (PI / 180.0);
    let mut ref_pb = PathBuilder::stroke(px(1.5));
    ref_pb.move_to(point(px(cx), px(cy)));
    ref_pb.line_to(point(
        px(cx + r_max * yaw_rad.sin()),
        px(cy - r_max * yaw_rad.cos()),
    ));
    if let Ok(path) = ref_pb.build() {
        window.paint_path(path, rgb(ACCENT_GREEN));
    }

    // Listener head center dot
    window.paint_quad(quad(
        Bounds::new(point(px(cx - 4.0), px(cy - 4.0)), size(px(8.0), px(8.0))),
        px(4.0),
        rgb(TEXT_MUTED),
        px(0.0),
        rgb(0),
        gpui::BorderStyle::Solid,
    ));

    // Source position line & dot
    let (nx, ny) = binaural_polar_to_pad_norm(az_deg, dist_m);
    let sx = x0 + nx * w;
    let sy = y0 + ny * h;
    let mut src_pb = PathBuilder::stroke(px(1.5));
    src_pb.move_to(point(px(cx), px(cy)));
    src_pb.line_to(point(px(sx), px(sy)));
    if let Ok(path) = src_pb.build() {
        window.paint_path(path, rgb(ACCENT_BLUE));
    }
    window.paint_quad(quad(
        Bounds::new(point(px(sx - 5.0), px(sy - 5.0)), size(px(10.0), px(10.0))),
        px(5.0),
        rgb(ACCENT_AMBER),
        px(1.0),
        rgb(0xffffff),
        gpui::BorderStyle::Solid,
    ));
}

fn paint_binaural_elev_bar(bounds: Bounds<Pixels>, elev_deg: f32, window: &mut Window) {
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();

    // Horizon (0°) center tick
    let mid_y = y0 + h * 0.5;
    let mut mid_pb = PathBuilder::stroke(px(1.0));
    mid_pb.move_to(point(px(x0 + 2.0), px(mid_y)));
    mid_pb.line_to(point(px(x0 + w - 2.0), px(mid_y)));
    if let Ok(path) = mid_pb.build() {
        window.paint_path(path, rgb(0x3a4356));
    }

    // Current elevation knob
    let norm_y = (0.5 - (elev_deg.clamp(-90.0, 90.0) / 180.0)).clamp(0.0, 1.0);
    let ky = y0 + norm_y * h;
    window.paint_quad(quad(
        Bounds::new(
            point(px(x0 + 3.0), px((ky - 4.0).clamp(y0 + 1.0, y0 + h - 9.0))),
            size(px((w - 6.0).max(4.0)), px(8.0)),
        ),
        px(3.0),
        rgb(ACCENT_AMBER),
        px(0.0),
        rgb(0),
        gpui::BorderStyle::Solid,
    ));
}

fn dsp_node_param_range_opt(kind: GraphNodeKind, key: &str) -> Option<(f64, f64)> {
    match (kind, key) {
        (GraphNodeKind::GainPan, "gain_db") => Some((-120.0, 24.0)),
        (GraphNodeKind::GainPan, "pan") => Some((-1.0, 1.0)),
        (GraphNodeKind::Delay, "delay_ms") => Some((0.0, 500.0)),
        (GraphNodeKind::Compressor, "threshold_db") => Some((-60.0, 0.0)),
        (GraphNodeKind::Compressor, "ratio") => Some((1.0, 20.0)),
        (GraphNodeKind::Compressor, "attack_ms") => Some((0.1, 200.0)),
        (GraphNodeKind::Compressor, "release_ms") => Some((5.0, 1000.0)),
        (GraphNodeKind::Compressor, "makeup_db") => Some((-12.0, 24.0)),
        (GraphNodeKind::Limiter, "ceiling_db") => Some((-24.0, 0.0)),
        (GraphNodeKind::Limiter, "release_ms") => Some((5.0, 500.0)),
        (GraphNodeKind::NoiseGate, "threshold_db") => Some((-90.0, 0.0)),
        (GraphNodeKind::NoiseGate, "attack_ms") => Some((0.1, 100.0)),
        (GraphNodeKind::NoiseGate, "release_ms") => Some((5.0, 1000.0)),
        (GraphNodeKind::Equalizer, "low_gain_db" | "mid_gain_db" | "high_gain_db") => {
            Some((-18.0, 18.0))
        }
        (GraphNodeKind::NoiseSuppressor, "strength") => Some((0.0, 1.0)),
        (GraphNodeKind::NoiseSuppressor, "threshold_db") => Some((-90.0, 0.0)),
        (GraphNodeKind::VoiceConversion, "pitch_semitones" | "formant_shift_st") => {
            Some((-12.0, 12.0))
        }
        (GraphNodeKind::VoiceConversion, "stereo_width_pct") => Some((0.0, 200.0)),
        (GraphNodeKind::VoiceConversion, "mix_pct" | "breathiness_pct") => Some((0.0, 100.0)),
        (GraphNodeKind::VoiceConversion, "spectral_tilt_db") => Some((-6.0, 6.0)),
        (GraphNodeKind::BinauralPanner, "azimuth_deg" | "reference_yaw_deg") => {
            Some((-180.0, 180.0))
        }
        (GraphNodeKind::BinauralPanner, "elevation_deg") => Some((-90.0, 90.0)),
        (GraphNodeKind::BinauralPanner, "distance_m") => Some((0.2, 20.0)),
        (GraphNodeKind::Reverb, "room_size" | "damping" | "stereo_width") => Some((0.0, 1.0)),
        (GraphNodeKind::Reverb, "pre_delay_ms") => Some((0.0, 200.0)),
        (GraphNodeKind::Reverb, "low_cut_hz") => Some((20.0, 500.0)),
        (GraphNodeKind::Reverb, "mix_pct") => Some((0.0, 100.0)),
        (
            GraphNodeKind::VoiceIsolation,
            "ns_strength" | "aec_strength" | "residual_echo_suppression",
        ) => Some((0.0, 1.0)),
        (GraphNodeKind::VoiceIsolation, "aec_delay_ms") => Some((0.0, 200.0)),
        (GraphNodeKind::VoiceIsolation, "voice_gate_threshold_db") => Some((-90.0, -20.0)),
        _ => None,
    }
}

/// Returns the valid `(min, max)` parameter range for a DSP node parameter (ADR 0066).
#[must_use]
pub fn dsp_node_param_range(kind: GraphNodeKind, key: &str) -> (f64, f64) {
    dsp_node_param_range_opt(kind, key).unwrap_or((0.0, 1.0))
}

/// Returns the slider drag step size for a DSP node parameter (ADR 0066).
#[must_use]
pub fn dsp_param_slider_step(kind: GraphNodeKind, key: &str) -> f64 {
    match (kind, key) {
        (GraphNodeKind::GainPan, "gain_db") => 0.5,
        (GraphNodeKind::GainPan, "pan") => 0.01,
        (GraphNodeKind::Delay, "delay_ms") => 1.0,
        (GraphNodeKind::Compressor, "threshold_db") => 1.0,
        (GraphNodeKind::Compressor, "ratio") => 0.1,
        (GraphNodeKind::Compressor, "attack_ms") => 0.1,
        (GraphNodeKind::Compressor, "release_ms") => 1.0,
        (GraphNodeKind::Compressor, "makeup_db") => 0.1,
        (GraphNodeKind::Limiter, "ceiling_db") => 0.1,
        (GraphNodeKind::Limiter, "release_ms") => 1.0,
        (GraphNodeKind::NoiseGate, "threshold_db") => 1.0,
        (GraphNodeKind::NoiseGate, "attack_ms") => 0.1,
        (GraphNodeKind::NoiseGate, "release_ms") => 1.0,
        (GraphNodeKind::Equalizer, "low_gain_db" | "mid_gain_db" | "high_gain_db") => 0.1,
        (GraphNodeKind::NoiseSuppressor, "strength") => 0.01,
        (GraphNodeKind::NoiseSuppressor, "threshold_db") => 1.0,
        (GraphNodeKind::VoiceConversion, "pitch_semitones" | "formant_shift_st") => 0.1,
        (GraphNodeKind::VoiceConversion, "stereo_width_pct" | "mix_pct" | "breathiness_pct") => 1.0,
        (GraphNodeKind::VoiceConversion, "spectral_tilt_db") => 0.1,
        (GraphNodeKind::BinauralPanner, "azimuth_deg" | "elevation_deg" | "reference_yaw_deg") => {
            1.0
        }
        (GraphNodeKind::BinauralPanner, "distance_m") => 0.1,
        (GraphNodeKind::Reverb, "room_size" | "damping" | "stereo_width") => 0.01,
        (GraphNodeKind::Reverb, "pre_delay_ms" | "mix_pct") => 1.0,
        (GraphNodeKind::Reverb, "low_cut_hz") => 5.0,
        (
            GraphNodeKind::VoiceIsolation,
            "ns_strength" | "aec_strength" | "residual_echo_suppression",
        ) => 0.01,
        (GraphNodeKind::VoiceIsolation, "aec_delay_ms" | "voice_gate_threshold_db") => 1.0,
        _ => 0.01,
    }
}

/// Converts a parameter value in `[min, max]` to a normalized ratio in `[0.0, 1.0]` (ADR 0066).
#[must_use]
pub fn param_value_to_ratio(value: f64, min: f64, max: f64) -> f64 {
    if !value.is_finite() || !min.is_finite() || !max.is_finite() || max <= min {
        return 0.0;
    }
    ((value - min) / (max - min)).clamp(0.0, 1.0)
}

/// Converts a normalized ratio in `[0.0, 1.0]` to a parameter value in `[min, max]`, snapped to `step` (ADR 0066).
#[must_use]
pub fn ratio_to_param_value(ratio: f64, min: f64, max: f64, step: f64) -> f64 {
    if !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    if max <= min || !ratio.is_finite() {
        return min;
    }
    let r = ratio.clamp(0.0, 1.0);
    let raw = min + (max - min) * r;
    let out = if step.is_finite() && step > 0.0 {
        if r <= 0.0 {
            min
        } else if r >= 1.0 {
            max
        } else {
            ((raw / step).round() * step).clamp(min, max)
        }
    } else {
        raw.clamp(min, max)
    };
    if out == 0.0 { 0.0 } else { out }
}

/// Clamps a DSP node parameter to its valid ADR 0037 / ADR 0064 / ADR 0066 range.
#[must_use]
pub fn clamp_dsp_node_param(kind: GraphNodeKind, key: &str, value: f64) -> f64 {
    let v = if value.is_finite() { value } else { 0.0 };
    if kind == GraphNodeKind::BinauralPanner && matches!(key, "azimuth_deg" | "reference_yaw_deg") {
        return f64::from(wrap_azimuth_deg(v as f32));
    }
    match dsp_node_param_range_opt(kind, key) {
        Some((min, max)) => v.clamp(min, max),
        None => v,
    }
}

/// Formats a concise parameter summary badge for DSP node cards (ADR 0037).
#[must_use]
pub fn dsp_node_param_summary(node: &GraphNodeConfig) -> Option<String> {
    match node.kind {
        GraphNodeKind::Compressor => {
            let thresh = node_param_f64(node, "threshold_db", -18.0);
            let ratio = node_param_f64(node, "ratio", 4.0);
            let ratio_str = if (ratio - ratio.round()).abs() < 0.05 {
                format!("{:.0}", ratio.round())
            } else {
                format!("{ratio:.1}")
            };
            Some(format!("{thresh:.0}dB {ratio_str}:1"))
        }
        GraphNodeKind::Limiter => {
            let ceiling = node_param_f64(node, "ceiling_db", -1.0);
            Some(format!("{ceiling:.1}dB"))
        }
        GraphNodeKind::NoiseGate => {
            let thresh = node_param_f64(node, "threshold_db", -40.0);
            Some(format!("{thresh:.0}dB"))
        }
        GraphNodeKind::Equalizer => {
            let fmt_band = |val: f64| -> String {
                let r = val.round() as i32;
                if r == 0 {
                    "0".to_string()
                } else {
                    format!("{r:+}")
                }
            };
            let low = fmt_band(node_param_f64(node, "low_gain_db", 0.0));
            let mid = fmt_band(node_param_f64(node, "mid_gain_db", 0.0));
            let high = fmt_band(node_param_f64(node, "high_gain_db", 0.0));
            Some(format!("L{low}/M{mid}/H{high}"))
        }
        GraphNodeKind::NoiseSuppressor => {
            let strength = node_param_f64(node, "strength", 0.7);
            let thresh = node_param_f64(node, "threshold_db", -35.0);
            Some(format!("{:.0}% {thresh:.0}dB", strength * 100.0))
        }
        GraphNodeKind::VoiceConversion => {
            let mode = match node_voice_mode(node) {
                VoiceTuningMode::Manual => "Manual",
                VoiceTuningMode::Sampled => "Sampled",
                VoiceTuningMode::LiveDynamic => "Live",
            };
            let pitch = node_param_f64(node, "pitch_semitones", 0.0);
            Some(format!("{mode} {pitch:+.1}st"))
        }
        GraphNodeKind::VoiceProfile => {
            let summary = node
                .params
                .get("profile_name")
                .and_then(toml::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    node.params
                        .get("profile_id")
                        .and_then(toml::Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|id| {
                            BuiltInVoicePreset::parse(id)
                                .map_or_else(|| id.to_string(), |p| p.display_name().to_string())
                        })
                })
                .unwrap_or_else(|| "(none)".to_string());
            Some(summary)
        }
        GraphNodeKind::BinauralPanner => {
            let mode_tag = match node_binaural_mode(node) {
                BinauralMode::ItdIld => "ITD",
                BinauralMode::Hrtf => "HRTF",
            };
            let az = node_param_f64(node, "azimuth_deg", 0.0) as f32;
            let yaw = node_param_f64(node, "reference_yaw_deg", 0.0) as f32;
            let dist = node_param_f64(node, "distance_m", 1.0);
            let eff = effective_binaural_azimuth_deg(az, yaw);
            let dir = BinauralDirectionPreset::from_effective_azimuth(eff).short_label();
            Some(format!("{mode_tag} {dir} {dist:.1}m"))
        }
        GraphNodeKind::Reverb => {
            let room_size = node_param_f64(node, "room_size", 0.5);
            let mix_pct = node_param_f64(node, "mix_pct", 25.0);
            Some(format!("R{:.0}% M{:.0}%", room_size * 100.0, mix_pct))
        }
        GraphNodeKind::VoiceIsolation => Some(format_voice_isolation_summary(node, false)),
        _ => None,
    }
}

/// Returns `true` if `node_id` has an enabled incoming edge targeting its `ref_in` port.
#[must_use]
pub fn node_has_ref_in_edge(graph: &AudioGraphConfig, node_id: &str) -> bool {
    graph
        .edges
        .iter()
        .any(|e| e.enabled && e.to.node_id == node_id && e.to.port == "ref_in")
}

/// Graph-aware parameter summary badge that reflects `ref_in` wiring for `VoiceIsolation`.
#[must_use]
pub fn dsp_node_param_summary_for_graph(
    node: &GraphNodeConfig,
    graph: &AudioGraphConfig,
) -> Option<String> {
    if node.kind == GraphNodeKind::VoiceIsolation {
        let ref_connected = node_has_ref_in_edge(graph, &node.id);
        return Some(format_voice_isolation_summary(node, ref_connected));
    }
    dsp_node_param_summary(node)
}

fn node_voice_isolation_preset(node: &GraphNodeConfig) -> VoiceIsolationPreset {
    match node.params.get("preset") {
        Some(toml::Value::String(s)) => {
            VoiceIsolationPreset::parse(s).unwrap_or(VoiceIsolationPreset::Standard)
        }
        Some(val) => {
            let v = match val {
                toml::Value::Integer(i) => *i as f32,
                toml::Value::Float(f) => *f as f32,
                _ => return VoiceIsolationPreset::Standard,
            };
            VoiceIsolationPreset::from_param_f32(v)
        }
        None => VoiceIsolationPreset::Standard,
    }
}

fn node_param_bool(node: &GraphNodeConfig, key: &str, default: bool) -> bool {
    match node.params.get(key) {
        Some(toml::Value::Boolean(b)) => *b,
        Some(toml::Value::Integer(0)) => false,
        Some(toml::Value::Integer(1)) => true,
        _ => default,
    }
}

fn format_voice_isolation_summary(node: &GraphNodeConfig, ref_connected: bool) -> String {
    let preset = node_voice_isolation_preset(node);
    let defaults = preset.defaults();
    let ns_enabled = node_param_bool(node, "ns_enabled", defaults.ns_enabled);
    let aec_enabled = node_param_bool(node, "aec_enabled", defaults.aec_enabled);
    let ns_pct = (node_param_f64(node, "ns_strength", f64::from(defaults.ns_strength)) * 100.0)
        .round() as i32;
    let aec_pct = (node_param_f64(node, "aec_strength", f64::from(defaults.aec_strength)) * 100.0)
        .round() as i32;
    let mut parts = vec![preset.short_label().to_string()];
    if ns_enabled {
        parts.push(format!("NS{ns_pct}%"));
    }
    if aec_enabled && ref_connected {
        parts.push(format!("AEC{aec_pct}%"));
    }
    parts.push("10ms".to_string());
    parts.join(" ")
}

fn kind_slug(kind: GraphNodeKind) -> &'static str {
    match kind {
        GraphNodeKind::Input => "input",
        GraphNodeKind::Output => "output",
        GraphNodeKind::GainPan => "gain",
        GraphNodeKind::Delay => "delay",
        GraphNodeKind::VoiceConversion => "vc",
        GraphNodeKind::VoiceProfile => "vp",
        GraphNodeKind::BinauralPanner => "binaural",
        GraphNodeKind::Reverb => "reverb",
        GraphNodeKind::VoiceIsolation => "voice-isolation",
        GraphNodeKind::NoiseGate => "gate",
        GraphNodeKind::NoiseSuppressor => "ns",
        GraphNodeKind::Equalizer => "eq",
        GraphNodeKind::Compressor => "comp",
        GraphNodeKind::Limiter => "lim",
        GraphNodeKind::Splitter => "split",
        GraphNodeKind::Mixer => "mix",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let default_quad = edge_bezier_geometry_with_width(from, from_w, to, zoom);

        let empty_res = edge_routed_segments(from, from_w, to, zoom, &[], &[]);
        assert_eq!(empty_res, vec![default_quad]);

        let far_obstacle = EdgeObstacleRect {
            id: "far-node".to_string(),
            rect: (260.0, 260.0, 176.0, 96.0),
        };
        let far_res = edge_routed_segments(from, from_w, to, zoom, &[far_obstacle], &[]);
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
        let default_quad = edge_bezier_geometry_with_width(from, from_w, to, zoom);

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
        let default_quad = edge_bezier_geometry_with_width(from, from_w, to, zoom);
        let port_y = default_quad.0.1; // 160 + 40 = 200.0

        // Obstacle centered slightly below port_y -> above_y is shorter
        let obs_rect_above = (300.0, 170.0, 220.0, 120.0); // min_y=170 -> above_y=154 (dist 92), max_y=290 -> below_y=306 (dist 212)
        let res_above = edge_routed_segments(
            from,
            from_w,
            to,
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
        let res_tie_above = edge_routed_segments(from, from_w, to, zoom, &[obs_tie_above], &[]);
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
        let res_tie_below =
            edge_routed_segments(from_top, from_w, to_top, zoom, &[obs_tie_below], &[]);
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
        let splitter = graph.nodes.iter().find(|n| n.id == "splitter-1").unwrap();
        let grp = &graph.node_groups[0];
        let (_, grp_y, _, grp_h) = compute_group_bounds(grp, &graph.nodes).unwrap();

        let port_offset = NODE_HEADER_HEIGHT + 12.0;
        let band_min = (sys.position.y + port_offset).min(splitter.position.y + port_offset)
            - EDGE_AVOID_MARGIN_PX;
        let band_max = (sys.position.y + port_offset).max(splitter.position.y + port_offset)
            + EDGE_AVOID_MARGIN_PX;
        let overlaps_group = band_min < grp_y + grp_h && band_max > grp_y;
        assert!(
            !overlaps_group,
            "skip-layer band [{band_min}, {band_max}] overlaps Group 1 [{grp_y}, {}]",
            grp_y + grp_h
        );
        assert!(
            sys.position.y < steinberg.position.y,
            "sys-audio ({}) should align above steinberg ({})",
            sys.position.y,
            steinberg.position.y
        );

        // ADR 0120 grid snap and non-overlap
        for node in &graph.nodes {
            if !is_node_in_any_group(&node.id, &graph.node_groups) {
                assert_eq!(node.position.x % NODE_GRID_SNAP_PX, 0.0);
                assert_eq!(node.position.y % NODE_GRID_SNAP_PX, 0.0);
            }
        }
        assert_eq!(grp.position.x % NODE_GRID_SNAP_PX, 0.0);
        assert_eq!(grp.position.y % NODE_GRID_SNAP_PX, 0.0);
        let col0_gap = steinberg.position.y - (sys.position.y + node_card_height(sys));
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, _| {
                this.state.graph_selection =
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()));
                this.selected_graph_nodes.insert("n-gain".to_string());
                this.selected_graph_group = Some("grp-1".to_string());
                this.pending_wire_from = Some(GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                });
                this.node_context_menu = Some(("n-gain".to_string(), 10.0, 20.0));
                this.edge_context_menu = Some((
                    GraphPortRef {
                        node_id: "n-in".to_string(),
                        port: "out".to_string(),
                    },
                    GraphPortRef {
                        node_id: "n-gain".to_string(),
                        port: "in".to_string(),
                    },
                    30.0,
                    40.0,
                ));

                this.clear_graph_selection();

                assert!(this.state.graph_selection.is_none());
                assert!(this.selected_graph_nodes.is_empty());
                assert!(this.selected_graph_group.is_none());
                assert!(this.pending_wire_from.is_none());
                assert!(this.node_context_menu.is_none());
                assert!(this.edge_context_menu.is_none());

                this.state.graph_selection = Some(GraphSelectionTarget::GraphEdge {
                    from: GraphPortRef {
                        node_id: "n-in".to_string(),
                        port: "out".to_string(),
                    },
                    to: GraphPortRef {
                        node_id: "n-gain".to_string(),
                        port: "in".to_string(),
                    },
                });
                this.clear_graph_selection();
                assert!(this.state.graph_selection.is_none());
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.state.graph_selection =
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()));
                this.selected_graph_nodes.insert("n-gain".to_string());
                this.pending_wire_from = Some(GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                });
                this.panning_canvas = Some((120.0, 120.0));
                this.pan_start_pos = Some((100.0, 100.0));

                let drag_ev = gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(px(120.0), px(120.0)),
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                };
                this.handle_node_canvas_mouse_up(&drag_ev, cx);

                assert_eq!(
                    this.state.graph_selection,
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()))
                );
                assert!(this.selected_graph_nodes.contains("n-gain"));
                assert!(this.pending_wire_from.is_some());
                assert!(this.pan_start_pos.is_none());

                this.panning_canvas = Some((100.0, 100.0));
                this.pan_start_pos = Some((100.0, 100.0));
                let click_ev = gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(px(103.0), px(102.0)),
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                };
                this.handle_node_canvas_mouse_up(&click_ev, cx);

                assert!(this.state.graph_selection.is_none());
                assert!(this.selected_graph_nodes.is_empty());
                assert!(this.pending_wire_from.is_none());
                assert!(this.pan_start_pos.is_none());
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                // Case 1: Empty marquee hit without Shift -> clears everything.
                this.state.graph_selection =
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()));
                this.selected_graph_nodes.insert("n-gain".to_string());
                this.pending_wire_from = Some(GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                });
                this.marquee_select = Some(((900.0, 900.0), (950.0, 950.0)));
                let ev_no_shift = gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(px(950.0), px(950.0)),
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                };
                this.handle_node_canvas_mouse_up(&ev_no_shift, cx);
                assert!(this.state.graph_selection.is_none());
                assert!(this.selected_graph_nodes.is_empty());
                assert!(this.pending_wire_from.is_none());

                // Case 2: Empty marquee hit WITH Shift -> preserves existing selection.
                this.state.graph_selection =
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()));
                this.selected_graph_nodes.insert("n-gain".to_string());
                this.pending_wire_from = Some(GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                });
                this.marquee_select = Some(((900.0, 900.0), (950.0, 950.0)));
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
                assert_eq!(
                    this.state.graph_selection,
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()))
                );
                assert!(this.selected_graph_nodes.contains("n-gain"));
                assert!(this.pending_wire_from.is_some());

                // Case 3: Marquee hits node "n-in" -> preserves selection.
                this.marquee_select = Some(((20.0, 20.0), (220.0, 220.0)));
                this.handle_node_canvas_mouse_up(&ev_no_shift, cx);
                assert!(this.selected_graph_nodes.contains("n-in"));
                assert!(this.state.graph_selection.is_some());
                assert!(this.pending_wire_from.is_some());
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
        let mut bridge = GuiEngineBridge::startup(cfg_path, dir.clone()).unwrap();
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
        let dir =
            std::env::temp_dir().join(format!("voxid-adr0105-{label}-{}", std::process::id()));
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-gain".to_string()), 118.0, 166.0));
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint = Some((
                    EndpointDragTarget::Node("n-gain".to_string()),
                    n_gain.position.x,
                    n_gain.position.y,
                ));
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-gain".to_string()), 118.0, 166.0));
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                // 1. Edge-intersect empty group (node center is outside grp-empty x=400, but rect right edge x=410 >= 400)
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint = Some((
                    EndpointDragTarget::Node("n-gain-empty".to_string()),
                    20.0,
                    20.0,
                ));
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
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint = Some((
                    EndpointDragTarget::Node("n-gain-nonempty".to_string()),
                    20.0,
                    200.0,
                ));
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
                    this.drag_start_graph_snapshot = this.current_graph_snapshot();
                    this.dragging_endpoint =
                        Some((EndpointDragTarget::Node(nid.to_string()), 20.0, 400.0));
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                // 1. Detach from grp-a, then Undo in 1 step
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-gain".to_string()), 118.0, 166.0));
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

                assert!(this.undo_graph());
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
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-gain".to_string()), 118.0, 166.0));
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

                assert!(this.undo_graph());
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
            group_frame_border_color(
                Some(&DropTargetEvaluation::Compatible(grp_b.id.clone())),
                false,
                &grp_b,
            ),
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, _| {
                this.selected_graph_group = Some("grp-1".to_string());
                this.select_graph_node_on_left_click("n-gain", false);
                assert!(this.selected_graph_group.is_none());
                assert!(this.selected_graph_nodes.contains("n-gain"));
                assert_eq!(
                    this.state.graph_selection,
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()))
                );

                // Shift+left click adds node and clears group selection
                this.selected_graph_nodes.clear();
                this.selected_graph_group = Some("grp-1".to_string());
                this.select_graph_node_on_left_click("n-gain", true);
                assert!(this.selected_graph_group.is_none());
                assert!(this.selected_graph_nodes.contains("n-gain"));
                assert_eq!(
                    this.state.graph_selection,
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()))
                );

                // Shift+left click removing the sole selected node clears graph_selection
                this.select_graph_node_on_left_click("n-gain", true);
                assert!(this.selected_graph_nodes.is_empty());
                assert_eq!(this.state.graph_selection, None);

                // Right click clears group selection
                this.selected_graph_group = Some("grp-1".to_string());
                this.select_graph_node_on_right_click("n-gain");
                assert!(this.selected_graph_group.is_none());
                assert_eq!(
                    this.state.graph_selection,
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()))
                );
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.graph_zoom = 1.0;
                this.graph_pan = (0.0, 0.0);
                // Marquee covering the node inside the single-member group
                this.marquee_select = Some(((110.0, 160.0), (350.0, 260.0)));
                this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
                assert!(this.selected_graph_nodes.contains("n-gain"));
                assert!(this.selected_graph_group.is_none());
                assert_eq!(
                    this.state.graph_selection,
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()))
                );

                // Marquee covering only the group header/padding without touching the node
                this.marquee_select = Some(((105.0, 105.0), (200.0, 120.0)));
                this.handle_node_canvas_mouse_up(&adr0105_mouse_up(), cx);
                assert!(this.selected_graph_nodes.is_empty());
                assert_eq!(this.selected_graph_group.as_deref(), Some("grp-1"));
                assert_eq!(this.state.graph_selection, None);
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, _| {
                this.selected_graph_nodes.insert("n-gain".to_string());
                this.state.graph_selection =
                    Some(GraphSelectionTarget::GraphNode("n-gain".to_string()));

                this.select_graph_group_on_left_click("grp-1");

                assert_eq!(this.selected_graph_group.as_deref(), Some("grp-1"));
                assert!(this.selected_graph_nodes.is_empty());
                assert_eq!(this.state.graph_selection, None);
            })
            .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0114_i4_a1_drag_single_member_node_to_adjacent_group_moves_it(
        cx: &mut gpui::TestAppContext,
    ) {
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                let prev = this.current_graph_snapshot().unwrap();
                this.drag_start_graph_snapshot = Some(prev.clone());
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-gain".to_string()), 118.0, 166.0));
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-free".to_string()), 118.0, 250.0));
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
        let mut curr = prev.clone();
        curr.nodes[0].position = NodePosition { x: 500.0, y: 300.0 };

        let expected_prev_bounds = compute_group_bounds(&group, &prev.nodes);
        let actual_bounds = rendered_group_bounds(&group, &curr, Some(&prev), Some("n-gain"));
        assert_eq!(actual_bounds, expected_prev_bounds);
    }

    #[test]
    fn adr0116_i1_a1_screen_to_world_point_inverts_canvas_transform() {
        let (wx, wy) = screen_to_world_point((300.0, 200.0), (100.0, 50.0), (20.0, 10.0), 0.5);
        assert!((wx - 380.0).abs() < 1e-4, "wx={wx}");
        assert!((wy - 290.0).abs() < 1e-4, "wy={wy}");

        for zoom in [0.5_f32, 1.0, 1.5] {
            let origin = (140.0, 44.0);
            let pan = (-35.0, 18.0);
            let world = (420.0, 310.0);
            let screen = (
                (world.0 + pan.0) * zoom + origin.0,
                (world.1 + pan.1) * zoom + origin.1,
            );
            let recovered = screen_to_world_point(screen, origin, pan, zoom);
            assert!(
                (recovered.0 - world.0).abs() < 1e-4 && (recovered.1 - world.1).abs() < 1e-4,
                "zoom={zoom} recovered={recovered:?} expected={world:?}"
            );
        }
    }

    #[test]
    fn adr0116_i2_a1_pointer_edge_contact_selects_drop_target_group() {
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
        let zoom = 0.5_f32;
        let tol = GROUP_DROP_EDGE_TOLERANCE_PX / zoom;

        // Node rect is far away at (20, 500), but pointer touches right edge tolerance of grp-b
        assert_eq!(
            find_drop_target_group_id_at(
                &graph,
                None,
                "n-free",
                Some((gx + gw + tol - 0.5, gy + gh * 0.5)),
                zoom
            ),
            Some("grp-b".to_string())
        );
        // Just outside tolerance -> None
        assert_eq!(
            find_drop_target_group_id_at(
                &graph,
                None,
                "n-free",
                Some((gx + gw + tol + 0.5, gy + gh * 0.5)),
                zoom
            ),
            None
        );
        // Grouped node whose center stays in grp-a, while pointer contacts grp-b -> Some("grp-b")
        assert_eq!(
            find_drop_target_group_id_at(
                &graph,
                Some(&graph),
                "n-grouped",
                Some((gx - tol + 0.5, gy + 20.0)),
                zoom
            ),
            Some("grp-b".to_string())
        );
        // Incompatible node -> None even when pointer is inside grp-b
        assert_eq!(
            find_drop_target_group_id_at(
                &graph,
                None,
                "n-split",
                Some((gx + gw * 0.5, gy + gh * 0.5)),
                zoom
            ),
            None
        );
    }

    #[gpui::test]
    fn adr0116_i2_a1_mouse_up_drops_into_pointer_contacted_group(cx: &mut gpui::TestAppContext) {
        let dir = adr0105_temp_dir("adr0116-i2");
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.graph_canvas_origin.set((200.0, 40.0));
                this.canvas_bounds.set((1200.0, 800.0));
                this.graph_pan = (0.0, 0.0);
                this.graph_zoom = 1.0;

                // 1. Ungrouped node rect stays outside grp-2, pointer touches grp-2 left edge (-2px)
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-free".to_string()), 220.0, 60.0));
                let ev_insert = gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(px(200.0 + 600.0 - 2.0), px(40.0 + 120.0)),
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
                this.drag_start_graph_snapshot = this.current_graph_snapshot();
                this.dragging_endpoint =
                    Some((EndpointDragTarget::Node("n-gain".to_string()), 318.0, 206.0));
                let ev_move = gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(px(200.0 + 640.0), px(40.0 + 140.0)),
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
        assert!((layout_half.port_chip_min_h - WCAG_TARGET_MIN_PX * 0.5).abs() < 1e-6);
        assert!((layout_half.port_chip_icon_size - ICON_SIZE_XS_PX * 0.5).abs() < 1e-6);
        assert!((layout_half.group_port_offset_x - 2.0).abs() < 1e-6);

        let toggle_half =
            crate::app::scaled_button_metrics(crate::app::InteractiveButtonKind::SmallToggle, 0.5);
        assert!((toggle_half.min_width_px - WCAG_TARGET_MIN_PX * 0.5).abs() < 1e-6);
        assert!((toggle_half.min_height_px - WCAG_TARGET_MIN_PX * 0.5).abs() < 1e-6);
        assert!((toggle_half.font_size_px - 7.0).abs() < 1e-6);

        let pill_half =
            crate::app::scaled_button_metrics(crate::app::InteractiveButtonKind::PillButton, 0.5);
        assert!((pill_half.min_width_px - WCAG_TARGET_MIN_PX * 0.5).abs() < 1e-6);
        assert!(pill_half.min_height_px >= WCAG_TARGET_MIN_PX * 0.5);

        for zoom in [1.0_f32, 1.5] {
            let layout = EndpointZoomLayout::from_zoom(zoom);
            assert!((layout.scale - 1.0).abs() < 1e-6);
            assert!(layout.port_chip_min_h >= WCAG_TARGET_MIN_PX);
            let toggle = crate::app::scaled_button_metrics(
                crate::app::InteractiveButtonKind::SmallToggle,
                layout.scale,
            );
            let pill = crate::app::scaled_button_metrics(
                crate::app::InteractiveButtonKind::PillButton,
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

    fn adr0119_group_frame_safe_pos(
        vcx: &mut gpui::VisualTestContext,
    ) -> gpui::Point<gpui::Pixels> {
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        window
            .update(&mut vcx, |this, _, cx| {
                this.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
                this.state.right_pane_collapsed = true;
                this.node_context_menu = Some(("n-in".to_string(), 10.0, 20.0));
                this.edge_context_menu = Some((
                    GraphPortRef {
                        node_id: "n-in".to_string(),
                        port: "out".to_string(),
                    },
                    GraphPortRef {
                        node_id: "n-gain".to_string(),
                        port: "in".to_string(),
                    },
                    30.0,
                    40.0,
                ));
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let frame_bounds = vcx
            .debug_bounds("node-group-frame-grp-1")
            .expect("node-group-frame-grp-1 bounds");
        let (ox, oy, cw, ch) = window
            .read_with(&vcx, |this, _| {
                let (ox, oy) = this.graph_canvas_origin.get();
                let (cw, ch) = this.canvas_bounds.get();
                (ox, oy, cw, ch)
            })
            .unwrap();
        // Click near bottom-right of the group frame and force a tight canvas bound if needed
        window
            .update(&mut vcx, |this, _, _| {
                this.canvas_bounds.set((
                    (f32::from(frame_bounds.origin.x) - ox + 40.0).max(200.0),
                    (f32::from(frame_bounds.origin.y) - oy + 40.0).max(200.0),
                ));
            })
            .unwrap();
        let tight_bounds = window
            .read_with(&vcx, |this, _| this.canvas_bounds.get())
            .unwrap();
        let click_pos = adr0119_group_frame_safe_pos(&mut vcx);
        vcx.simulate_mouse_move(click_pos, None, gpui::Modifiers::default());
        vcx.simulate_mouse_down(click_pos, MouseButton::Right, gpui::Modifiers::default());
        vcx.simulate_mouse_up(click_pos, MouseButton::Right, gpui::Modifiers::default());
        vcx.run_until_parked();

        window
            .read_with(&vcx, |this, _| {
                let (gid, mx, my) = this
                    .group_context_menu
                    .as_ref()
                    .expect("group_context_menu should be Some");
                assert_eq!(gid, "grp-1");
                let (expected_x, expected_y) = clamp_context_menu_position(
                    f32::from(click_pos.x) - ox,
                    f32::from(click_pos.y) - oy,
                    tight_bounds.0.max(cw.min(0.0)),
                    tight_bounds.1.max(ch.min(0.0)),
                    GROUP_CONTEXT_MENU_WIDTH,
                    GROUP_CONTEXT_MENU_HEIGHT,
                );
                assert!((mx - expected_x).abs() < 1e-3);
                assert!((my - expected_y).abs() < 1e-3);
                assert!(this.node_context_menu.is_none());
                assert!(this.edge_context_menu.is_none());
                assert_eq!(this.selected_graph_group.as_deref(), Some("grp-1"));
            })
            .unwrap();

        assert!(vcx.debug_bounds("group-context-menu").is_some());
        assert!(vcx.debug_bounds("ctx-group-edit").is_some());
        assert!(vcx.debug_bounds("ctx-group-enable").is_some());
        assert!(vcx.debug_bounds("ctx-group-ungroup").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0119_i2_group_context_menu_actions_update_state_and_close(cx: &mut gpui::TestAppContext) {
        let dir = adr0119_temp_dir("i2-actions");
        let cfg_path = dir.join("config.toml");
        voxid::fs::save_config(&cfg_path, &adr0119_test_app_config()).unwrap();
        let window = cx.open_window(gpui::size(px(1280.0), px(1000.0)), |_, cx| {
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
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

        // 1. Disable Group
        adr0119_right_click_group(&mut vcx);
        adr0119_left_click_selector(&mut vcx, "ctx-group-enable");
        window
            .read_with(&vcx, |this, _| {
                let graph = this.current_graph_snapshot().expect("graph");
                let grp = graph
                    .node_groups
                    .iter()
                    .find(|g| g.id == "grp-1")
                    .expect("grp-1");
                assert!(!grp.enabled);
                assert!(this.group_context_menu.is_none());
            })
            .unwrap();

        // 2. Edit Group
        adr0119_right_click_group(&mut vcx);
        adr0119_left_click_selector(&mut vcx, "ctx-group-edit");
        window
            .update(&mut vcx, |this, _, cx| {
                assert_eq!(this.selected_graph_group.as_deref(), Some("grp-1"));
                assert!(!this.state.right_pane_collapsed);
                assert!(this.group_context_menu.is_none());
                this.state.right_pane_collapsed = true;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        // 3. Ungroup
        adr0119_right_click_group(&mut vcx);
        adr0119_left_click_selector(&mut vcx, "ctx-group-ungroup");
        window
            .read_with(&vcx, |this, _| {
                let graph = this.current_graph_snapshot().expect("graph");
                assert!(!graph.node_groups.iter().any(|g| g.id == "grp-1"));
                assert!(this.selected_graph_group.is_none());
                assert!(this.group_context_menu.is_none());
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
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
                assert!(this.group_context_menu.is_some());
                this.clear_graph_selection();
                assert!(this.group_context_menu.is_none());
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
                assert!(this.group_context_menu.is_none());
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
                assert!(this.group_context_menu.is_none());
            })
            .unwrap();

        // node left click & right click
        adr0119_right_click_group(&mut vcx);
        adr0119_left_click_selector(&mut vcx, "graph-node-n-in");
        window
            .read_with(&vcx, |this, _| {
                assert!(this.group_context_menu.is_none());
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
                assert!(this.group_context_menu.is_none());
                assert!(this.node_context_menu.is_some());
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
                assert!(this.group_context_menu.is_none());
            })
            .unwrap();

        adr0119_right_click_group(&mut vcx);
        vcx.simulate_mouse_move(empty_pos, None, gpui::Modifiers::default());
        vcx.simulate_mouse_down(empty_pos, MouseButton::Right, gpui::Modifiers::default());
        vcx.simulate_mouse_up(empty_pos, MouseButton::Right, gpui::Modifiers::default());
        vcx.run_until_parked();
        window
            .read_with(&vcx, |this, _| {
                assert!(this.group_context_menu.is_none());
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

    fn adr0130_edge(
        from_node: &str,
        from_port: &str,
        to_node: &str,
        to_port: &str,
    ) -> GraphEdgeConfig {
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
        let err_disjoint =
            insert_node_into_group(&mut disjoint_graph, "grp-1", "n-free").unwrap_err();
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
            graph.edges.iter().any(|e| e.from.node_id == "grp-1"
                && e.from.port == "out"
                && e.to.node_id == "out1")
        );
        assert!(
            graph.edges.iter().any(|e| e.from.node_id == "grp-1"
                && e.from.port == "out"
                && e.to.node_id == "out2")
        );
    }

    fn adr0136_setup_node_editor(
        cx: &mut gpui::TestAppContext,
        label: &str,
    ) -> (
        std::path::PathBuf,
        std::path::PathBuf,
        gpui::WindowHandle<VoxidApp>,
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
            VoxidApp::new_with_config_and_runtime_dir(cx, cfg_path.clone(), dir.clone())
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
                    .group_rename_input
                    .as_ref()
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
                assert!(this.group_rename_input.is_none());
            })
            .unwrap();

        let frame_pos = adr0119_group_frame_safe_pos(&mut vcx);
        adr0136_double_click_pos(&mut vcx, frame_pos);

        window
            .read_with(&vcx, |this, _| {
                let (gid, buf, _) = this
                    .group_rename_input
                    .as_ref()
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
                assert!(this.group_context_menu.is_none());
                let (gid, buf, _) = this
                    .group_rename_input
                    .as_ref()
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
                assert!(this.group_rename_input.is_none());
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
                assert!(this.undo_graph());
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
                assert!(this.redo_graph());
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
    fn adr0136_i2_a1_enter_rejects_empty_and_whitespace_name_with_error(
        cx: &mut gpui::TestAppContext,
    ) {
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
                assert!(this.group_rename_input.is_some());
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
                assert!(this.group_rename_input.is_some());
                assert_eq!(this.undo_stack.len(), 0);
                let g = this.current_graph_snapshot().unwrap();
                let grp = g.node_groups.iter().find(|g| g.id == "grp-1").unwrap();
                assert_eq!(grp.name, "Group 1");
            })
            .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn adr0136_i4_i5_a1_escape_cancels_and_unchanged_enter_skips_undo(
        cx: &mut gpui::TestAppContext,
    ) {
        let (dir, _cfg_path, window, mut vcx) = adr0136_setup_node_editor(cx, "0136-esc");

        let frame_pos = adr0119_group_frame_safe_pos(&mut vcx);
        adr0136_double_click_pos(&mut vcx, frame_pos);

        // Edit and press Escape -> cancelled
        adr0136_type_text(&mut vcx, "X");
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();

        window
            .read_with(&vcx, |this, _| {
                assert!(this.group_rename_input.is_none());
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
                assert!(this.group_rename_input.is_none());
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
        let ok_eval =
            evaluate_drop_target_group_at(&graph, None, "in-2", Some((140.0, 140.0)), 1.0)
                .expect("should hit g-in");
        assert_eq!(
            ok_eval,
            DropTargetEvaluation::Compatible("g-in".to_string())
        );
        assert_eq!(
            group_frame_border_color(Some(&ok_eval), false, &g_in),
            ACCENT_GREEN
        );

        // GainPan dropped into InputEndpoint -> Incompatible + ACCENT_RED
        let bad_mix =
            evaluate_drop_target_group_at(&graph, None, "n-gain", Some((140.0, 140.0)), 1.0)
                .expect("should hit g-in");
        assert!(matches!(
            bad_mix,
            DropTargetEvaluation::Incompatible { ref group_id, .. } if group_id == "g-in"
        ));
        assert_eq!(
            group_frame_border_color(Some(&bad_mix), false, &g_in),
            ACCENT_RED
        );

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
}
