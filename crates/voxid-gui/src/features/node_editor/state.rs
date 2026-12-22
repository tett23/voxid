//! State of the node editor: the selection, the drags, the wiring, and the render cache of the
//! graph (root ADR 0240).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use gpui::{Bounds, FocusHandle, Pixels};
use voxid::config::{AudioGraphConfig, GraphPortRef, NodeGroupConfig, NodePosition};

use super::{
    DspParamDragState, EndpointDragTarget, GraphRenderCache, GraphView, NodeGraphCacheKey,
    endpoint_bounds_world, endpoint_position, is_canvas_empty_click, is_node_in_any_group,
    layout_group_members, snap_endpoint_position,
};

/// Area of an element, written when it is painted.
type PaintedBounds = Rc<RefCell<Option<Bounds<Pixels>>>>;

/// What a finished marquee left selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MarqueeSelection {
    /// The selected node, or `None` for several.
    Nodes(Option<String>),
    Group,
    Nothing,
}

/// State of the editor that is not part of the graph.
///
/// The inspector target, the context menus, and the configuration at the start of a drag belong
/// to `VoxidApp`; its adapters keep them in step with this type.
pub struct NodeEditorState {
    graph_canvas_origin: Rc<Cell<(f32, f32)>>,
    canvas_bounds: Rc<Cell<(f32, f32)>>,
    dragging_endpoint: Option<(EndpointDragTarget, f32, f32)>,
    dragging_endpoint_raw: Option<NodePosition>,
    panning_canvas: Option<(f32, f32)>,
    pan_start_pos: Option<(f32, f32)>,
    active_snap_guides: (Option<f32>, Option<f32>),
    pending_wire_from: Option<GraphPortRef>,
    next_node_seq: u32,
    drag_preview_graph: Option<AudioGraphConfig>,
    selected_graph_nodes: BTreeSet<String>,
    selected_graph_group: Option<String>,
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
}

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
            panning_canvas: None,
            pan_start_pos: None,
            active_snap_guides: (None, None),
            pending_wire_from: None,
            next_node_seq: 1,
            drag_preview_graph: None,
            selected_graph_nodes: BTreeSet::new(),
            selected_graph_group: None,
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
    pub const fn selected_nodes(&self) -> &BTreeSet<String> {
        &self.selected_graph_nodes
    }

    #[must_use]
    pub fn selected_group(&self) -> Option<&str> {
        self.selected_graph_group.as_deref()
    }

    /// Selects one node and nothing else.
    pub fn select_node(&mut self, node_id: &str) {
        self.clear_selection();
        self.selected_graph_nodes.insert(node_id.to_string());
    }

    /// Adds a node to the selected nodes, or takes it away. Returns the node to inspect: this
    /// one, or another one that is still selected.
    pub fn toggle_node(&mut self, node_id: &str) -> Option<String> {
        if !self.selected_graph_nodes.remove(node_id) {
            self.selected_graph_nodes.insert(node_id.to_string());
        }
        let inspected = self
            .selected_graph_nodes
            .get(node_id)
            .or_else(|| self.selected_graph_nodes.first())
            .cloned();
        if inspected.is_some() {
            self.selected_graph_group = None;
        }
        inspected
    }

    /// Selects a group and nothing else.
    pub fn select_group(&mut self, group_id: &str) {
        self.selected_graph_nodes.clear();
        self.selected_graph_group = Some(group_id.to_string());
    }

    /// Deselects the group and keeps the selected nodes.
    pub fn deselect_group(&mut self) {
        self.selected_graph_group = None;
    }

    pub fn clear_selection(&mut self) {
        self.selected_graph_nodes.clear();
        self.selected_graph_group = None;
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

    /// Ends the marquee and selects what it touches in `graph`, in addition to the present
    /// selection if `extend`. Returns `None` if there was no marquee or no graph.
    pub(crate) fn finish_marquee(
        &mut self,
        graph: Option<&AudioGraphConfig>,
        view: GraphView,
        extend: bool,
    ) -> Option<MarqueeSelection> {
        let ((sx, sy), (ex, ey)) = self.marquee_select.take()?;
        let graph = graph?;
        let (min_x, max_x) = (sx.min(ex), sx.max(ex));
        let (min_y, max_y) = (sy.min(ey), sy.max(ey));
        let touches = |id: &str| {
            endpoint_bounds_world(graph, id).is_some_and(|world| {
                let (x, y, w, h) = view.rect_to_canvas(world);
                x + w >= min_x && x <= max_x && y + h >= min_y && y <= max_y
            })
        };
        if !extend {
            self.clear_selection();
        }
        for node in &graph.nodes {
            if touches(&node.id) {
                self.selected_graph_nodes.insert(node.id.clone());
            }
        }
        for group in &graph.node_groups {
            if touches(&group.id) {
                self.selected_graph_group = Some(group.id.clone());
            }
        }
        // Nodes win over the group around them.
        if !self.selected_graph_nodes.is_empty() {
            self.selected_graph_group = None;
            let single = self.selected_graph_nodes.len() == 1;
            let node = self.selected_graph_nodes.first().filter(|_| single);
            Some(MarqueeSelection::Nodes(node.cloned()))
        } else if self.selected_graph_group.is_some() {
            Some(MarqueeSelection::Group)
        } else {
            Some(MarqueeSelection::Nothing)
        }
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
        let built = Rc::new(GraphRenderCache::build(graph, view));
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

    /// Selects a node and a group together, which no operation does.
    #[doc(hidden)]
    pub fn select_node_and_group_for_test(&mut self, node_id: &str, group_id: &str) {
        self.selected_graph_nodes.insert(node_id.to_string());
        self.selected_graph_group = Some(group_id.to_string());
    }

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
        assert_eq!(editor.toggle_node("b").as_deref(), Some("b"));
        assert_eq!(editor.toggle_node("a").as_deref(), Some("a"));
        assert_eq!(selection(&editor), (vec!["a", "b"], None));
        assert_eq!(editor.toggle_node("a").as_deref(), Some("b"));
        assert_eq!(editor.toggle_node("b"), None);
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
        assert_eq!(editor.finish_marquee(Some(&graph), view(), false), None);

        let mut select = |from, to, extend| {
            editor.start_marquee(from);
            assert!(editor.drag_marquee_to(to));
            let result = editor.finish_marquee(Some(&graph), view(), extend);
            assert_eq!(editor.marquee(), None);
            let (nodes, group) = selection(&editor);
            (result.unwrap(), nodes.join(","), group.map(str::to_string))
        };
        let one = MarqueeSelection::Nodes(Some("a".to_string()));
        let group = || Some("g".to_string());
        assert_eq!(
            select((10.0, 10.0), (5.0, 5.0), false),
            (one, "a".into(), None)
        );
        assert_eq!(
            select((410.0, 5.0), (420.0, 10.0), true),
            (MarqueeSelection::Nodes(None), "a,b".into(), None)
        );
        assert_eq!(
            select((810.0, 5.0), (820.0, 10.0), false),
            (MarqueeSelection::Group, String::new(), group())
        );
        assert_eq!(
            select((5000.0, 5.0), (5001.0, 10.0), true),
            (MarqueeSelection::Group, String::new(), group())
        );
        assert_eq!(
            select((5000.0, 5.0), (5001.0, 10.0), false),
            (MarqueeSelection::Nothing, String::new(), None)
        );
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
