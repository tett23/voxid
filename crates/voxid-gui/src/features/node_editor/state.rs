//! State of the node editor: the selection, the drags, the wiring, and the render cache of the
//! graph (root ADR 0240).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use gpui::{Bounds, FocusHandle, Pixels};
use voxid::config::{AudioGraphConfig, GraphPortRef, NodeGroupConfig, NodePosition};

use super::{
    DspParamDragState, EndpointDragTarget, GraphRenderCache, GraphView, NodeGraphCacheKey, RectF32,
    compute_group_bounds, endpoint_canvas_rect, endpoint_position, is_canvas_empty_click,
    is_node_in_any_group, layout_group_members, snap_endpoint_position,
};

/// Area of an element, written when it is painted.
type PaintedBounds = Rc<RefCell<Option<Bounds<Pixels>>>>;

static NO_NODES: BTreeSet<String> = BTreeSet::new();

/// What is selected in the graph (root ADR 0246).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GraphSelection {
    #[default]
    None,
    Nodes(NodeSelection),
    Edge {
        from: GraphPortRef,
        to: GraphPortRef,
    },
    Group(String),
}

/// Selected nodes, never empty, and the one of them that is inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSelection {
    ids: BTreeSet<String>,
    /// Always in `ids`. `None` after a marquee over several nodes, which inspects none of them.
    inspected: Option<String>,
}

impl NodeSelection {
    fn single(id: &str) -> Self {
        Self {
            ids: BTreeSet::from([id.to_string()]),
            inspected: Some(id.to_string()),
        }
    }

    /// Selects `ids`, and inspects the first one if `inspected` is not among them. Returns
    /// [`GraphSelection::None`] without `ids`.
    fn inspecting(ids: BTreeSet<String>, inspected: &str) -> GraphSelection {
        let Some(inspected) = ids.get(inspected).or_else(|| ids.first()).cloned() else {
            return GraphSelection::None;
        };
        GraphSelection::Nodes(Self {
            ids,
            inspected: Some(inspected),
        })
    }

    #[must_use]
    pub const fn ids(&self) -> &BTreeSet<String> {
        &self.ids
    }

    #[must_use]
    pub fn inspected(&self) -> Option<&str> {
        self.inspected.as_deref()
    }
}

/// State of the editor that is not part of the graph.
///
/// The context menus and the configuration at the start of a drag belong to `VoxidApp`.
pub struct NodeEditorState {
    graph_canvas_origin: Rc<Cell<(f32, f32)>>,
    canvas_bounds: Rc<Cell<(f32, f32)>>,
    dragging_endpoint: Option<(EndpointDragTarget, f32, f32)>,
    dragging_endpoint_raw: Option<NodePosition>,
    frozen_group_bounds: Option<(String, RectF32)>,
    panning_canvas: Option<(f32, f32)>,
    pan_start_pos: Option<(f32, f32)>,
    active_snap_guides: (Option<f32>, Option<f32>),
    pending_wire_from: Option<GraphPortRef>,
    next_node_seq: u32,
    drag_preview_graph: Option<AudioGraphConfig>,
    selection: GraphSelection,
    marquee_select: Option<((f32, f32), (f32, f32))>,
    group_rename_input: Option<(String, String, FocusHandle)>,
    graph_revision: u64,
    graph_render_cache: RefCell<Option<(NodeGraphCacheKey, Rc<GraphRenderCache>)>>,
    dragging_dsp_param: Option<DspParamDragState>,
    dsp_slider_bounds_map: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    binaural_pad_bounds: PaintedBounds,
    inline_binaural_pad_bounds: PaintedBounds,
    binaural_dragging_node: Option<(String, bool)>,
    binaural_elev_bounds: PaintedBounds,
    inline_binaural_elev_bounds: PaintedBounds,
    binaural_elev_dragging_node: Option<(String, bool)>,
    #[cfg(test)]
    graph_cache_rebuild_count_for_test: Cell<usize>,
    #[cfg(test)]
    painted_edges_for_test: PaintedEdges,
}

#[cfg(test)]
type PaintedEdges = Rc<RefCell<Vec<(u32, f32)>>>;

impl Default for NodeEditorState {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeEditorState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            graph_canvas_origin: Rc::new(Cell::new((0.0, 0.0))),
            canvas_bounds: Rc::new(Cell::new((0.0, 0.0))),
            dragging_endpoint: None,
            dragging_endpoint_raw: None,
            frozen_group_bounds: None,
            panning_canvas: None,
            pan_start_pos: None,
            active_snap_guides: (None, None),
            pending_wire_from: None,
            next_node_seq: 1,
            drag_preview_graph: None,
            selection: GraphSelection::None,
            marquee_select: None,
            group_rename_input: None,
            graph_revision: 0,
            graph_render_cache: RefCell::new(None),
            dragging_dsp_param: None,
            dsp_slider_bounds_map: Rc::new(RefCell::new(HashMap::new())),
            binaural_pad_bounds: Rc::new(RefCell::new(None)),
            inline_binaural_pad_bounds: Rc::new(RefCell::new(None)),
            binaural_dragging_node: None,
            binaural_elev_bounds: Rc::new(RefCell::new(None)),
            inline_binaural_elev_bounds: Rc::new(RefCell::new(None)),
            binaural_elev_dragging_node: None,
            #[cfg(test)]
            graph_cache_rebuild_count_for_test: Cell::new(0),
            #[cfg(test)]
            painted_edges_for_test: PaintedEdges::default(),
        }
    }

    // Canvas

    /// Top left of the canvas in the window, written when the canvas is painted.
    #[must_use]
    pub const fn canvas_origin(&self) -> &Rc<Cell<(f32, f32)>> {
        &self.graph_canvas_origin
    }

    /// Width and height of the canvas, written when the canvas is painted.
    #[must_use]
    pub const fn canvas_size(&self) -> &Rc<Cell<(f32, f32)>> {
        &self.canvas_bounds
    }

    // Selection

    #[must_use]
    pub const fn selection(&self) -> &GraphSelection {
        &self.selection
    }

    #[must_use]
    pub const fn selected_nodes(&self) -> &BTreeSet<String> {
        match &self.selection {
            GraphSelection::Nodes(nodes) => nodes.ids(),
            _ => &NO_NODES,
        }
    }

    #[must_use]
    pub fn selected_group(&self) -> Option<&str> {
        match &self.selection {
            GraphSelection::Group(id) => Some(id),
            _ => None,
        }
    }

    /// Node that the panel shows and the `Delete` key removes.
    #[must_use]
    pub fn inspected_node(&self) -> Option<&str> {
        match &self.selection {
            GraphSelection::Nodes(nodes) => nodes.inspected(),
            _ => None,
        }
    }

    /// Whether the panel shows a node or an edge, which the `Delete` key removes.
    #[must_use]
    pub fn is_inspecting(&self) -> bool {
        matches!(self.selection, GraphSelection::Edge { .. }) || self.inspected_node().is_some()
    }

    /// Selects one node and nothing else.
    pub fn select_node(&mut self, node_id: &str) {
        self.selection = GraphSelection::Nodes(NodeSelection::single(node_id));
    }

    /// Inspects a node. Keeps the selected nodes if it is one of them, and otherwise selects only
    /// this one.
    pub fn inspect_node(&mut self, node_id: &str) {
        if self.selected_nodes().contains(node_id) {
            let ids = self.take_nodes();
            self.selection = NodeSelection::inspecting(ids, node_id);
        } else {
            self.select_node(node_id);
        }
    }

    /// Adds a node to the selected nodes, or takes it away. Inspects this one, or another one that
    /// is still selected.
    pub fn toggle_node(&mut self, node_id: &str) {
        let mut ids = self.take_nodes();
        if !ids.remove(node_id) {
            ids.insert(node_id.to_string());
        }
        self.selection = NodeSelection::inspecting(ids, node_id);
    }

    /// Selects an edge and nothing else.
    pub fn select_edge(&mut self, from: GraphPortRef, to: GraphPortRef) {
        self.selection = GraphSelection::Edge { from, to };
    }

    /// Selects a group and nothing else.
    pub fn select_group(&mut self, group_id: &str) {
        self.selection = GraphSelection::Group(group_id.to_string());
    }

    pub fn clear_selection(&mut self) {
        self.selection = GraphSelection::None;
    }

    /// Deselects what `graph` does not have. If that is the inspected node, inspects the first of
    /// the nodes that stay selected.
    pub fn retain_selection_in(&mut self, graph: Option<&AudioGraphConfig>) {
        let has_node = |id: &str| graph.is_some_and(|g| g.nodes.iter().any(|n| n.id == id));
        self.selection = match std::mem::take(&mut self.selection) {
            GraphSelection::Nodes(NodeSelection { mut ids, inspected }) => {
                ids.retain(|id| has_node(id));
                match inspected {
                    Some(inspected) => NodeSelection::inspecting(ids, &inspected),
                    None if ids.is_empty() => GraphSelection::None,
                    None => GraphSelection::Nodes(NodeSelection { ids, inspected }),
                }
            }
            GraphSelection::Edge { from, to }
                if !graph.is_some_and(|g| g.edges.iter().any(|e| e.from == from && e.to == to)) =>
            {
                GraphSelection::None
            }
            GraphSelection::Group(id)
                if !graph.is_some_and(|g| g.node_groups.iter().any(|group| group.id == id)) =>
            {
                GraphSelection::None
            }
            kept => kept,
        };
    }

    /// Takes the selected nodes, and leaves nothing selected.
    fn take_nodes(&mut self) -> BTreeSet<String> {
        match std::mem::take(&mut self.selection) {
            GraphSelection::Nodes(nodes) => nodes.ids,
            _ => BTreeSet::new(),
        }
    }

    // Marquee

    /// Two opposite corners of the marquee, relative to the canvas.
    #[must_use]
    pub const fn marquee(&self) -> Option<((f32, f32), (f32, f32))> {
        self.marquee_select
    }

    pub const fn start_marquee(&mut self, corner: (f32, f32)) {
        self.marquee_select = Some((corner, corner));
    }

    /// Moves the corner under the pointer. Returns `false` without a marquee.
    pub const fn drag_marquee_to(&mut self, corner: (f32, f32)) -> bool {
        let Some((start, _)) = self.marquee_select else {
            return false;
        };
        self.marquee_select = Some((start, corner));
        true
    }

    /// Ends the marquee and selects what it touches in `graph`, in addition to the selected nodes
    /// if `extend`. Returns `false` if there was no marquee or no graph.
    pub(crate) fn finish_marquee(
        &mut self,
        graph: Option<&AudioGraphConfig>,
        view: GraphView,
        extend: bool,
    ) -> bool {
        let (Some(((sx, sy), (ex, ey))), Some(graph)) = (self.marquee_select.take(), graph) else {
            return false;
        };
        let (min_x, max_x) = (sx.min(ex), sx.max(ex));
        let (min_y, max_y) = (sy.min(ey), sy.max(ey));
        let touches = |id: &str| {
            endpoint_canvas_rect(graph, id, view).is_some_and(|(x, y, w, h)| {
                x + w >= min_x && x <= max_x && y + h >= min_y && y <= max_y
            })
        };
        let touched = graph.nodes.iter().map(|n| &n.id).filter(|id| touches(id));
        let mut ids: BTreeSet<String> = touched.cloned().collect();
        if extend {
            ids.extend(self.selected_nodes().iter().cloned());
        }
        // Nodes win over the group around them.
        if !ids.is_empty() {
            let inspected = ids.first().filter(|_| ids.len() == 1).cloned();
            self.selection = GraphSelection::Nodes(NodeSelection { ids, inspected });
        } else if let Some(group) = graph.node_groups.iter().rfind(|g| touches(&g.id)) {
            self.select_group(&group.id);
        } else if !extend {
            self.clear_selection();
        }
        true
    }

    // Moving the canvas

    #[must_use]
    pub const fn is_panning(&self) -> bool {
        self.panning_canvas.is_some()
    }

    /// Lets the canvas follow the pointer.
    pub const fn start_canvas_drag(&mut self, pointer: (f32, f32)) {
        self.panning_canvas = Some(pointer);
    }

    /// Like [`Self::start_canvas_drag`], for a press that is a click on the empty canvas if the
    /// pointer does not move. See [`Self::finish_canvas_press`].
    pub const fn start_canvas_press(&mut self, pointer: (f32, f32)) {
        self.panning_canvas = Some(pointer);
        self.pan_start_pos = Some(pointer);
    }

    /// Returns how far the pointer moved since the last call, or `None` if the canvas does not
    /// follow it.
    pub fn drag_canvas_to(&mut self, pointer: (f32, f32)) -> Option<(f32, f32)> {
        let (last_x, last_y) = self.panning_canvas?;
        self.panning_canvas = Some(pointer);
        Some((pointer.0 - last_x, pointer.1 - last_y))
    }

    /// Ends the press on the canvas. Returns whether it was a click on the empty canvas.
    pub fn finish_canvas_press(&mut self, pointer: (f32, f32)) -> bool {
        self.pan_start_pos
            .take()
            .is_some_and(|start| is_canvas_empty_click(start, pointer))
    }

    /// Ends the drag of the canvas. Returns `false` if there was none.
    pub const fn finish_canvas_drag(&mut self) -> bool {
        self.panning_canvas.take().is_some()
    }

    // Dragging a node or a group

    /// Dragged node or group, and the last position of the pointer in the window.
    #[must_use]
    pub(crate) const fn dragging_endpoint(&self) -> Option<&(EndpointDragTarget, f32, f32)> {
        self.dragging_endpoint.as_ref()
    }

    #[must_use]
    pub const fn is_dragging_endpoint(&self) -> bool {
        self.dragging_endpoint.is_some()
    }

    /// Graph to draw during the drag, once the pointer has moved.
    #[must_use]
    pub const fn preview_graph(&self) -> Option<&AudioGraphConfig> {
        self.drag_preview_graph.as_ref()
    }

    /// Vertical and horizontal guide that the dragged node or group is aligned to.
    #[must_use]
    pub const fn snap_guides(&self) -> (Option<f32>, Option<f32>) {
        self.active_snap_guides
    }

    /// Starts to drag a node or a group from its position in `graph`.
    pub(crate) fn start_endpoint_drag(
        &mut self,
        target: EndpointDragTarget,
        pointer: (f32, f32),
        graph: Option<&AudioGraphConfig>,
    ) {
        self.drag_preview_graph = None;
        self.dragging_endpoint_raw = graph.and_then(|g| endpoint_position(g, &target));
        self.frozen_group_bounds = match (&target, graph) {
            (EndpointDragTarget::Node(id), Some(graph)) => graph
                .node_groups
                .iter()
                .find(|group| group.node_ids.contains(id))
                .and_then(|group| {
                    compute_group_bounds(group, &graph.nodes).map(|rect| (group.id.clone(), rect))
                }),
            _ => None,
        };
        self.dragging_endpoint = Some((target, pointer.0, pointer.1));
    }

    /// Moves the dragged node or group in the preview, which starts as a copy of `graph`.
    /// Returns `false` without a drag.
    pub(crate) fn drag_endpoint_to(
        &mut self,
        pointer: (f32, f32),
        view: GraphView,
        graph: Option<&AudioGraphConfig>,
    ) -> bool {
        let Some((target, last_x, last_y)) = self.dragging_endpoint.take() else {
            return false;
        };
        let (dx, dy) = view.delta_to_world((pointer.0 - last_x, pointer.1 - last_y));
        if let Some(mut graph) = self.drag_preview_graph.clone().or_else(|| graph.cloned()) {
            let base = self.dragging_endpoint_raw.unwrap_or_else(|| {
                endpoint_position(&graph, &target).unwrap_or(NodePosition { x: 0.0, y: 0.0 })
            });
            let raw = NodePosition {
                x: base.x + dx,
                y: base.y + dy,
            };
            self.dragging_endpoint_raw = Some(raw);
            let (EndpointDragTarget::Node(id) | EndpointDragTarget::Group(id)) = &target;
            let (snapped, guide_x, guide_y) = snap_endpoint_position(raw, Some(id), &graph);
            self.active_snap_guides = (guide_x, guide_y);
            if move_endpoint(&mut graph, &target, snapped) {
                self.drag_preview_graph = Some(graph);
                self.bump_graph_revision();
            }
        }
        self.dragging_endpoint = Some((target, pointer.0, pointer.1));
        true
    }

    /// Ends the drag. Returns what was dragged and the preview.
    pub(crate) fn finish_endpoint_drag(
        &mut self,
    ) -> (Option<EndpointDragTarget>, Option<AudioGraphConfig>) {
        if self.frozen_group_bounds.take().is_some() {
            self.bump_graph_revision();
        }
        self.dragging_endpoint_raw = None;
        self.active_snap_guides = (None, None);
        (
            self.dragging_endpoint.take().map(|(target, _, _)| target),
            self.drag_preview_graph.take(),
        )
    }

    // Wiring

    /// Output port that waits for the input port to connect to.
    #[must_use]
    pub const fn pending_wire(&self) -> Option<&GraphPortRef> {
        self.pending_wire_from.as_ref()
    }

    pub fn start_wire(&mut self, from: GraphPortRef) {
        self.pending_wire_from = Some(from);
    }

    /// Ends the wiring and returns the output port.
    pub const fn finish_wire(&mut self) -> Option<GraphPortRef> {
        self.pending_wire_from.take()
    }

    pub fn cancel_wire(&mut self) {
        self.pending_wire_from = None;
    }

    /// Whether the waiting port belongs to a member of a group, which has no ports of its own.
    #[must_use]
    pub fn pending_wire_is_grouped(&self, groups: &[NodeGroupConfig]) -> bool {
        self.pending_wire_from
            .as_ref()
            .is_some_and(|port| is_node_in_any_group(&port.node_id, groups))
    }

    // New nodes

    /// Number for the next new node.
    #[must_use]
    pub const fn next_node_number(&self) -> u32 {
        self.next_node_seq
    }

    /// Takes the number for a new node.
    pub const fn take_node_number(&mut self) -> u32 {
        let number = self.next_node_seq;
        self.next_node_seq = number.saturating_add(1);
        number
    }

    // Renaming a group

    /// Group, text, and focus of the name being typed.
    #[must_use]
    pub fn group_rename(&self) -> Option<(&str, &str, &FocusHandle)> {
        self.group_rename_input
            .as_ref()
            .map(|(group_id, text, focus)| (group_id.as_str(), text.as_str(), focus))
    }

    pub fn start_group_rename(&mut self, group_id: String, name: String, focus: FocusHandle) {
        self.group_rename_input = Some((group_id, name, focus));
    }

    pub fn type_group_name(&mut self, text: &str) {
        if let Some((_, name, _)) = &mut self.group_rename_input {
            name.push_str(text);
        }
    }

    pub fn delete_last_group_name_char(&mut self) {
        if let Some((_, name, _)) = &mut self.group_rename_input {
            name.pop();
        }
    }

    pub fn end_group_rename(&mut self) {
        self.group_rename_input = None;
    }

    // Render cache

    /// Makes the next [`Self::render_cache`] build again, after a change of the graph.
    pub const fn bump_graph_revision(&mut self) {
        self.graph_revision = self.graph_revision.wrapping_add(1);
    }

    /// Returns the cached geometry of the graph, and builds it only after a change of the
    /// revision or of the view (ADR 0181, root ADR 0235).
    pub(crate) fn render_cache(
        &self,
        graph: &AudioGraphConfig,
        view: GraphView,
    ) -> Rc<GraphRenderCache> {
        let key = NodeGraphCacheKey::new(
            self.graph_revision,
            view.zoom(),
            view.pan(),
            view.text_scale(),
        );
        let mut slot = self.graph_render_cache.borrow_mut();
        if let Some((cached_key, cached)) = slot.as_ref()
            && *cached_key == key
        {
            return Rc::clone(cached);
        }
        let frozen = self
            .frozen_group_bounds
            .as_ref()
            .map(|(id, rect)| (id.as_str(), *rect));
        let built = Rc::new(GraphRenderCache::build(graph, view, frozen));
        *slot = Some((key, Rc::clone(&built)));
        #[cfg(test)]
        self.graph_cache_rebuild_count_for_test.set(
            self.graph_cache_rebuild_count_for_test
                .get()
                .saturating_add(1),
        );
        built
    }

    // Sliders and pads in the inspector

    #[must_use]
    pub const fn dsp_drag(&self) -> Option<&DspParamDragState> {
        self.dragging_dsp_param.as_ref()
    }

    pub fn start_dsp_drag(&mut self, drag: DspParamDragState) {
        self.dragging_dsp_param = Some(drag);
    }

    /// Ends the drag of the slider. Returns `false` if there was none.
    pub fn finish_dsp_drag(&mut self) -> bool {
        self.dragging_dsp_param.take().is_some()
    }

    /// Left edge and width of the sliders by ID, written when they are painted.
    #[must_use]
    pub const fn dsp_slider_bounds(&self) -> &Rc<RefCell<HashMap<String, (f32, f32)>>> {
        &self.dsp_slider_bounds_map
    }

    /// Area of the direction pad, on the canvas (`is_inline`) or in the side pane.
    #[must_use]
    pub const fn binaural_pad_bounds(&self, is_inline: bool) -> &PaintedBounds {
        if is_inline {
            &self.inline_binaural_pad_bounds
        } else {
            &self.binaural_pad_bounds
        }
    }

    /// Area of the elevation bar, on the canvas (`is_inline`) or in the side pane.
    #[must_use]
    pub const fn binaural_elev_bounds(&self, is_inline: bool) -> &PaintedBounds {
        if is_inline {
            &self.inline_binaural_elev_bounds
        } else {
            &self.binaural_elev_bounds
        }
    }

    pub fn start_binaural_pad_drag(&mut self, node_id: &str, is_inline: bool) {
        self.binaural_dragging_node = Some((node_id.to_string(), is_inline));
    }

    pub fn start_binaural_elev_drag(&mut self, node_id: &str, is_inline: bool) {
        self.binaural_elev_dragging_node = Some((node_id.to_string(), is_inline));
    }

    /// Whether the dragged pad is the one on the canvas, or `None` if the pad of this node is
    /// not dragged.
    #[must_use]
    pub fn binaural_pad_drag(&self, node_id: &str) -> Option<bool> {
        drag_of(self.binaural_dragging_node.as_ref(), node_id)
    }

    /// Like [`Self::binaural_pad_drag`], for the elevation bar.
    #[must_use]
    pub fn binaural_elev_drag(&self, node_id: &str) -> Option<bool> {
        drag_of(self.binaural_elev_dragging_node.as_ref(), node_id)
    }

    /// Ends the drag of the pad and of the elevation bar.
    pub fn finish_binaural_drag(&mut self) {
        self.binaural_dragging_node = None;
        self.binaural_elev_dragging_node = None;
    }

    // Tests

    /// Shows a preview that no drag made.
    #[cfg(test)]
    pub(crate) fn show_preview_graph_for_test(&mut self, graph: AudioGraphConfig) {
        self.drag_preview_graph = Some(graph);
        self.bump_graph_revision();
    }

    /// Position of the dragged node or group before it snaps.
    #[cfg(test)]
    pub(crate) const fn unsnapped_position_for_test(&self) -> Option<NodePosition> {
        self.dragging_endpoint_raw
    }

    /// Whether a release here could still be a click on the empty canvas.
    #[cfg(test)]
    pub(crate) const fn has_canvas_press_for_test(&self) -> bool {
        self.pan_start_pos.is_some()
    }

    /// Render cache as the last frame left it.
    #[cfg(test)]
    pub(crate) fn last_render_cache_for_test(&self) -> Option<Rc<GraphRenderCache>> {
        let slot = self.graph_render_cache.borrow();
        slot.as_ref().map(|(_, cache)| Rc::clone(cache))
    }

    #[cfg(test)]
    pub(crate) fn painted_edges_for_test(&self) -> PaintedEdges {
        Rc::clone(&self.painted_edges_for_test)
    }

    #[cfg(test)]
    pub(crate) const fn cache_rebuild_count_for_test(&self) -> usize {
        self.graph_cache_rebuild_count_for_test.get()
    }
}

fn drag_of(drag: Option<&(String, bool)>, node_id: &str) -> Option<bool> {
    drag.and_then(|(id, is_inline)| (id == node_id).then_some(*is_inline))
}

/// Returns `false` if the position is not finite or `graph` does not have the target.
fn move_endpoint(
    graph: &mut AudioGraphConfig,
    target: &EndpointDragTarget,
    position: NodePosition,
) -> bool {
    if !(position.x.is_finite() && position.y.is_finite()) {
        return false;
    }
    match target {
        EndpointDragTarget::Node(node_id) => {
            let Some(node) = graph.nodes.iter_mut().find(|n| &n.id == node_id) else {
                return false;
            };
            node.position = position;
        }
        EndpointDragTarget::Group(group_id) => {
            let Some(group) = graph.node_groups.iter_mut().find(|g| &g.id == group_id) else {
                return false;
            };
            group.position = position;
            layout_group_members(group, &mut graph.nodes);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use voxid::config::{GraphNodeConfig, GraphNodeKind};

    use super::*;

    fn node(id: &str, x: f32, y: f32) -> GraphNodeConfig {
        GraphNodeConfig {
            id: id.to_string(),
            kind: GraphNodeKind::GainPan,
            label: None,
            device_id: None,
            enabled: true,
            bypass: false,
            position: NodePosition { x, y },
            params: Default::default(),
        }
    }

    /// Two free nodes and an empty group on the right.
    fn graph() -> AudioGraphConfig {
        AudioGraphConfig {
            nodes: vec![node("a", 0.0, 0.0), node("b", 400.0, 0.0)],
            edges: Vec::new(),
            node_groups: vec![NodeGroupConfig {
                id: "g".to_string(),
                name: "G".to_string(),
                node_ids: Vec::new(),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 800.0, y: 0.0 },
            }],
        }
    }

    fn view() -> GraphView {
        GraphView::new((0.0, 0.0), 1.0, 1.0)
    }

    fn selection(editor: &NodeEditorState) -> (Vec<&str>, Option<&str>) {
        (
            editor.selected_nodes().iter().map(String::as_str).collect(),
            editor.selected_group(),
        )
    }

    #[test]
    fn adr0240_a4_nodes_and_a_group_are_not_selected_together() {
        let mut editor = NodeEditorState::new();
        editor.select_group("g");
        for (id, inspected) in [("b", Some("b")), ("a", Some("a"))] {
            editor.toggle_node(id);
            assert_eq!(editor.inspected_node(), inspected);
        }
        assert_eq!(selection(&editor), (vec!["a", "b"], None));
        for (id, inspected) in [("a", Some("b")), ("b", None)] {
            editor.toggle_node(id);
            assert_eq!(editor.inspected_node(), inspected);
        }
        editor.select_node("a");
        editor.select_group("g");
        assert_eq!(selection(&editor), (vec![], Some("g")));
        editor.select_node("a");
        assert_eq!(selection(&editor), (vec!["a"], None));
    }

    #[test]
    fn adr0240_a4_marquee_selects_what_it_touches() {
        let graph = graph();
        let mut editor = NodeEditorState::new();
        assert!(!editor.drag_marquee_to((1.0, 1.0)));
        assert!(!editor.finish_marquee(Some(&graph), view(), false));

        let mut select = |from, to, extend| {
            editor.start_marquee(from);
            assert!(editor.drag_marquee_to(to));
            assert!(editor.finish_marquee(Some(&graph), view(), extend));
            assert_eq!(editor.marquee(), None);
            let (nodes, group) = selection(&editor);
            let inspected = editor.inspected_node().map(str::to_string);
            (inspected, nodes.join(","), group.map(str::to_string))
        };
        let group = || Some("g".to_string());
        assert_eq!(
            select((10.0, 10.0), (5.0, 5.0), false),
            (Some("a".to_string()), "a".into(), None)
        );
        assert_eq!(
            select((410.0, 5.0), (420.0, 10.0), true),
            (None, "a,b".into(), None)
        );
        assert_eq!(
            select((810.0, 5.0), (820.0, 10.0), false),
            (None, String::new(), group())
        );
        assert_eq!(
            select((5000.0, 5.0), (5001.0, 10.0), true),
            (None, String::new(), group())
        );
        assert_eq!(
            select((5000.0, 5.0), (5001.0, 10.0), false),
            (None, String::new(), None)
        );
    }

    #[test]
    fn adr0246_i5_selection_keeps_only_what_the_graph_has() {
        let port = |id: &str, port: &str| GraphPortRef {
            node_id: id.to_string(),
            port: port.to_string(),
        };
        let mut full = graph();
        full.edges.push(voxid::config::GraphEdgeConfig {
            from: port("a", "out"),
            to: port("b", "in"),
            enabled: true,
        });
        let mut without_b = full.clone();
        without_b.nodes.pop();
        without_b.edges.clear();
        without_b.node_groups.clear();
        type Select = fn(&mut NodeEditorState);
        let marquee: Select = |editor| {
            editor.start_marquee((5.0, 5.0));
            editor.drag_marquee_to((410.0, 10.0));
            assert!(editor.finish_marquee(Some(&graph()), view(), false));
        };
        let both: Select = |editor| {
            editor.select_node("a");
            editor.toggle_node("b");
        };
        let edge: Select = |editor| {
            let port = |id: &str, port: &str| GraphPortRef {
                node_id: id.to_string(),
                port: port.to_string(),
            };
            editor.select_edge(port("a", "out"), port("b", "in"));
        };
        /// The selection, the graph after it, and the inspected node and selected nodes.
        type Row<'a> = (
            Select,
            Option<&'a AudioGraphConfig>,
            Option<&'a str>,
            &'a [&'a str],
        );
        let rows: [Row; 6] = [
            (both, Some(&without_b), Some("a"), &["a"]),
            (|e| e.select_node("b"), Some(&without_b), None, &[]),
            (marquee, Some(&without_b), None, &["a"]),
            (edge, Some(&without_b), None, &[]),
            (|e| e.select_group("g"), Some(&without_b), None, &[]),
            (both, None, None, &[]),
        ];
        for (row, (select, after, inspected, nodes)) in rows.into_iter().enumerate() {
            let mut editor = NodeEditorState::new();
            select(&mut editor);
            let before = editor.selection().clone();
            editor.retain_selection_in(Some(&full));
            assert_eq!(editor.selection(), &before, "row {row}");
            editor.retain_selection_in(after);
            assert_eq!(editor.inspected_node(), inspected, "row {row}");
            assert_eq!(selection(&editor), (nodes.to_vec(), None), "row {row}");
            assert_eq!(
                editor.selection() == &GraphSelection::None,
                nodes.is_empty(),
                "row {row}"
            );
        }
    }

    #[test]
    fn adr0246_i4_inspected_node_is_selected() {
        let mut editor = NodeEditorState::new();
        editor.select_node("a");
        editor.toggle_node("b");
        editor.inspect_node("a");
        assert_eq!(editor.inspected_node(), Some("a"));
        assert_eq!(selection(&editor), (vec!["a", "b"], None));
        editor.inspect_node("c");
        assert_eq!(editor.inspected_node(), Some("c"));
        assert_eq!(selection(&editor), (vec!["c"], None));
    }

    #[test]
    fn adr0240_a4_canvas_press_is_a_click_until_the_pointer_moves() {
        let mut editor = NodeEditorState::new();
        assert_eq!(editor.drag_canvas_to((5.0, 5.0)), None);
        assert!(!editor.is_panning());
        editor.start_canvas_press((10.0, 10.0));
        assert_eq!(editor.drag_canvas_to((40.0, 5.0)), Some((30.0, -5.0)));
        assert_eq!(editor.drag_canvas_to((41.0, 5.0)), Some((1.0, 0.0)));
        assert!(!editor.finish_canvas_press((41.0, 5.0)));
        assert!(editor.finish_canvas_drag());
        assert!(!editor.finish_canvas_drag());
        editor.start_canvas_press((10.0, 10.0));
        assert!(editor.finish_canvas_press((11.0, 10.0)));
        // A drag with the middle button is never a click.
        editor.start_canvas_drag((10.0, 10.0));
        assert!(!editor.finish_canvas_press((10.0, 10.0)));
    }

    #[test]
    fn adr0240_a4_endpoint_drag_moves_only_the_preview() {
        let graph = graph();
        let mut editor = NodeEditorState::new();
        assert!(!editor.drag_endpoint_to((0.0, 0.0), view(), Some(&graph)));

        let target = EndpointDragTarget::Node("b".to_string());
        editor.start_endpoint_drag(target.clone(), (10.0, 10.0), Some(&graph));
        assert!(editor.preview_graph().is_none());
        // Two short moves add up before they snap.
        for x in [15.0, 20.0] {
            assert!(editor.drag_endpoint_to((x, 11.0), view(), Some(&graph)));
        }
        let raw = editor.unsnapped_position_for_test().unwrap();
        assert_eq!((raw.x, raw.y), (410.0, 1.0));
        assert_eq!(editor.snap_guides(), (None, Some(0.0)));
        let preview = editor.preview_graph().unwrap();
        assert_eq!(preview.nodes[1].position, NodePosition { x: 416.0, y: 0.0 });

        let (dragged, preview) = editor.finish_endpoint_drag();
        assert_eq!(dragged, Some(target));
        assert!(preview.is_some());
        assert_eq!(editor.snap_guides(), (None, None));
        assert!(!editor.is_dragging_endpoint());
        assert!(editor.preview_graph().is_none());
    }

    #[test]
    fn adr0240_a4_dragging_a_missing_node_keeps_the_graph() {
        let graph = graph();
        let mut editor = NodeEditorState::new();
        let target = EndpointDragTarget::Node("missing".to_string());
        editor.start_endpoint_drag(target, (0.0, 0.0), Some(&graph));
        let before = editor.render_cache(&graph, view());
        assert!(editor.drag_endpoint_to((9.0, 9.0), view(), Some(&graph)));
        assert!(editor.preview_graph().is_none());
        assert!(Rc::ptr_eq(&before, &editor.render_cache(&graph, view())));
    }

    #[test]
    fn adr0240_a4_wire_waits_until_it_is_finished_or_cancelled() {
        let port = GraphPortRef {
            node_id: "a".to_string(),
            port: "out".to_string(),
        };
        let mut groups = graph().node_groups;
        let mut editor = NodeEditorState::new();
        editor.start_wire(port.clone());
        assert!(!editor.pending_wire_is_grouped(&groups));
        groups[0].node_ids.push("a".to_string());
        assert!(editor.pending_wire_is_grouped(&groups));
        assert_eq!(editor.finish_wire(), Some(port.clone()));
        assert!(!editor.pending_wire_is_grouped(&groups));
        editor.start_wire(port);
        editor.cancel_wire();
        assert_eq!(editor.finish_wire(), None);
    }

    #[test]
    fn adr0240_a4_node_numbers_start_at_one() {
        let mut editor = NodeEditorState::new();
        assert_eq!(
            (editor.take_node_number(), editor.next_node_number()),
            (1, 2)
        );
    }

    #[test]
    fn adr0240_a4_inspector_drags_end_once() {
        let mut editor = NodeEditorState::new();
        assert!(!editor.finish_dsp_drag());
        editor.start_dsp_drag(DspParamDragState {
            slider_id: "s".to_string(),
            node_id: "a".to_string(),
            kind: GraphNodeKind::GainPan,
            key: "gain_db",
            drag_step: 0.5,
            left_x: 0.0,
            width: 100.0,
        });
        assert!(editor.finish_dsp_drag());
        assert!(!editor.finish_dsp_drag());

        editor.start_binaural_pad_drag("a", true);
        editor.start_binaural_elev_drag("b", false);
        assert_eq!(editor.binaural_pad_drag("a"), Some(true));
        assert_eq!(editor.binaural_pad_drag("b"), None);
        assert_eq!(editor.binaural_elev_drag("b"), Some(false));
        editor.finish_binaural_drag();
        assert_eq!(editor.binaural_pad_drag("a"), None);
        assert_eq!(editor.binaural_elev_drag("b"), None);
    }
}
