//! `interaction` `impl VoxidApp` methods for the node editor (root ADR 0178).

use super::*;

impl crate::app::VoxidApp {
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
        if let Some(mut graph) = self
            .drag_preview_graph
            .clone()
            .or_else(|| self.desired_config.graph.clone())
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
            let moved_ok = if snapped.x.is_finite() && snapped.y.is_finite() {
                match &target {
                    EndpointDragTarget::Node(node_id) => {
                        if let Some(node) = graph.nodes.iter_mut().find(|n| &n.id == node_id) {
                            node.position = snapped;
                            true
                        } else {
                            false
                        }
                    }
                    EndpointDragTarget::Group(group_id) => {
                        if let Some(group) =
                            graph.node_groups.iter_mut().find(|g| &g.id == group_id)
                        {
                            group.position = snapped;
                            let group_cloned = group.clone();
                            layout_group_members(&group_cloned, &mut graph.nodes);
                            true
                        } else {
                            false
                        }
                    }
                }
            } else {
                false
            };
            if moved_ok {
                self.drag_preview_graph = Some(graph);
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

    pub(super) fn commit_graph_drop_mutation(
        &mut self,
        _prev: AudioGraphConfig,
        next: AudioGraphConfig,
        mutation_res: Result<(), String>,
    ) {
        match mutation_res {
            Ok(()) => {
                let should_clear_pending = self
                    .pending_wire_from
                    .as_ref()
                    .is_some_and(|p| is_node_in_any_group(&p.node_id, &next.node_groups));
                if self
                    .dispatch_with_undo(crate::state_actions::StateAction::SetGraph { graph: next })
                {
                    if should_clear_pending {
                        self.pending_wire_from = None;
                    }
                } else {
                    self.bump_graph_revision();
                    self.project_desired_config_into_state();
                }
            }
            Err(err) => {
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
        let preview_graph = self.drag_preview_graph.take();
        if let Some(prev_cfg) = self.drag_start_config_snapshot.take()
            && let Some(prev) = prev_cfg.graph
            && let Some(curr) = preview_graph.or_else(|| self.current_graph_snapshot())
        {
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
                        if !self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph {
                            graph: curr,
                        }) {
                            self.bump_graph_revision();
                            self.project_desired_config_into_state();
                        } else {
                            let _ = self.dispatch_effect(crate::app::BridgeEffect::SaveConfigNow);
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
                        match evaluate_drop_target_group_at_with_groups(
                            &curr,
                            Some(&prev),
                            nid,
                            pointer_world,
                            zoom,
                            &self.desired_config.groups,
                        ) {
                            Some(DropTargetEvaluation::Compatible(other_gid)) => {
                                let is_endpoint_node =
                                    curr.nodes.iter().find(|n| &n.id == nid).is_some_and(|n| {
                                        matches!(
                                            n.kind,
                                            GraphNodeKind::Input | GraphNodeKind::Output
                                        )
                                    });
                                if is_endpoint_node {
                                    if !self.add_node_to_group_with_undo(&other_gid, nid) {
                                        self.bump_graph_revision();
                                        self.project_desired_config_into_state();
                                    }
                                } else {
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
                                } else if curr.nodes.iter().find(|n| &n.id == nid).is_some_and(
                                    |n| {
                                        matches!(
                                            n.kind,
                                            GraphNodeKind::Input | GraphNodeKind::Output
                                        )
                                    },
                                ) {
                                    if !self.remove_node_from_group_with_undo(&gid, nid) {
                                        self.bump_graph_revision();
                                        self.project_desired_config_into_state();
                                    }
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
                        match evaluate_drop_target_group_at_with_groups(
                            &curr,
                            Some(&prev),
                            nid,
                            pointer_world,
                            zoom,
                            &self.desired_config.groups,
                        ) {
                            Some(DropTargetEvaluation::Compatible(target_gid)) => {
                                let is_endpoint_node =
                                    curr.nodes.iter().find(|n| &n.id == nid).is_some_and(|n| {
                                        matches!(
                                            n.kind,
                                            GraphNodeKind::Input | GraphNodeKind::Output
                                        )
                                    });
                                if is_endpoint_node {
                                    if !self.add_node_to_group_with_undo(&target_gid, nid) {
                                        self.bump_graph_revision();
                                        self.project_desired_config_into_state();
                                    }
                                } else {
                                    let mut next = curr.clone();
                                    let res = insert_node_into_group(&mut next, &target_gid, nid);
                                    self.commit_graph_drop_mutation(prev, next, res);
                                }
                            }
                            Some(DropTargetEvaluation::Incompatible { reason, .. }) => {
                                self.commit_graph_drop_mutation(prev, curr, Err(reason));
                            }
                            None if moved => {
                                if !self.dispatch_with_undo(
                                    crate::state_actions::StateAction::SetGraph { graph: curr },
                                ) {
                                    self.bump_graph_revision();
                                    self.project_desired_config_into_state();
                                } else {
                                    let _ = self
                                        .dispatch_effect(crate::app::BridgeEffect::SaveConfigNow);
                                }
                            }
                            None => {}
                        }
                    }
                }
                None => {
                    if moved {
                        if !self.dispatch_with_undo(crate::state_actions::StateAction::SetGraph {
                            graph: curr,
                        }) {
                            self.bump_graph_revision();
                            self.project_desired_config_into_state();
                        } else {
                            let _ = self.dispatch_effect(crate::app::BridgeEffect::SaveConfigNow);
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
        let id = voxid::group_sync::next_unique_group_id(&self.desired_config, "grp-");
        let name = voxid::group_sync::next_unique_group_name(&self.desired_config, "Group");
        let created_id = id.clone();
        let ok = self.apply_graph_mutation_with_undo(|graph| {
            graph.node_groups.push(NodeGroupConfig {
                id,
                name,
                node_ids: Vec::new(),
                enabled: true,
                bypass: false,
                position,
            });
            Ok(())
        });
        if ok {
            self.selected_graph_nodes.clear();
            self.state.graph_selection = None;
            self.selected_graph_group = Some(created_id);
        }
        ok
    }

    pub fn create_node_group_from_selection(&mut self, name: Option<&str>) -> bool {
        if self.selected_graph_nodes.is_empty() {
            return false;
        }
        let Some(prev_graph) = self.current_graph_snapshot() else {
            return false;
        };
        let selected: BTreeSet<String> = self.selected_graph_nodes.iter().cloned().collect();
        let custom_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Classify selected nodes to determine whether to create a ChannelGroup-backed endpoint
        // group or a DSP-only Series node group (root ADR 0196).
        let mut selection_kind: Option<voxid::config::NodeGroupKind> = None;
        let mut endpoint_device_ids: Vec<String> = Vec::new();
        for nid in &selected {
            let Some(node) = prev_graph.nodes.iter().find(|n| &n.id == nid) else {
                self.last_error = Some(format!("graph node `{nid}` not found"));
                return false;
            };
            let cat = match node.kind {
                GraphNodeKind::Input => voxid::config::NodeGroupKind::InputEndpoint,
                GraphNodeKind::Output => voxid::config::NodeGroupKind::OutputEndpoint,
                GraphNodeKind::Splitter | GraphNodeKind::Mixer => {
                    self.last_error = Some(format!(
                        "node `{}` ({}) cannot be grouped",
                        node.id,
                        node.kind.display_name()
                    ));
                    return false;
                }
                _ => {
                    let (ins, outs) = node.kind.ports();
                    if ins.len() != 1 || outs.len() != 1 {
                        self.last_error = Some(format!(
                            "node `{}` ({}) cannot be grouped",
                            node.id,
                            node.kind.display_name()
                        ));
                        return false;
                    }
                    voxid::config::NodeGroupKind::Series
                }
            };
            if let Some(existing) = selection_kind
                && existing != cat
            {
                self.last_error = Some(format!(
                    "cannot mix {existing:?} and {cat:?} nodes in the same group"
                ));
                return false;
            }
            selection_kind = Some(cat);
            if matches!(
                cat,
                voxid::config::NodeGroupKind::InputEndpoint
                    | voxid::config::NodeGroupKind::OutputEndpoint
            ) && let Some(ref did) = node.device_id
                && !endpoint_device_ids.contains(did)
            {
                endpoint_device_ids.push(did.clone());
            }
        }

        if let Some(
            ep_kind @ (voxid::config::NodeGroupKind::InputEndpoint
            | voxid::config::NodeGroupKind::OutputEndpoint),
        ) = selection_kind
        {
            let cg_kind = if ep_kind == voxid::config::NodeGroupKind::OutputEndpoint {
                voxid::config::GroupKind::Output
            } else {
                voxid::config::GroupKind::Dca
            };
            let id = voxid::group_sync::next_unique_group_id(
                &self.desired_config,
                voxid::group_sync::group_id_prefix_for_kind(cg_kind),
            );
            let group_name = custom_name.unwrap_or_else(|| {
                voxid::group_sync::next_unique_group_name(
                    &self.desired_config,
                    voxid::group_sync::group_name_prefix_for_kind(cg_kind),
                )
            });
            let mut next_cfg = match crate::state_actions::reduce(
                &self.desired_config,
                crate::state_actions::StateAction::CreateChannelGroup {
                    id: id.clone(),
                    name: group_name,
                    kind: cg_kind,
                    member_ids: endpoint_device_ids,
                },
            ) {
                Ok(cfg) => cfg,
                Err(err) => {
                    self.last_error = Some(err.to_string());
                    return false;
                }
            };
            if let Some(ref mut g) = next_cfg.graph
                && let Some(group) = g.node_groups.iter().find(|grp| grp.id == id).cloned()
            {
                layout_group_members(&group, &mut g.nodes);
            }
            if self.commit_config_snapshot(next_cfg, true).is_err() {
                return false;
            }
            self.selected_graph_nodes.clear();
            self.state.graph_selection = None;
            self.selected_graph_group = Some(id);
            if let Some(snap) = self.current_graph_snapshot() {
                self.clear_pending_wire_if_grouped(&snap);
            }
            return true;
        }

        let id = voxid::group_sync::next_unique_group_id(&self.desired_config, "grp-");
        let group_name = custom_name.unwrap_or_else(|| {
            voxid::group_sync::next_unique_group_name(&self.desired_config, "Group")
        });
        let created_id = id.clone();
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

            graph.node_groups.push(NodeGroupConfig {
                id: id.clone(),
                name: group_name,
                node_ids,
                enabled: true,
                bypass: false,
                position,
            });
            super::layout::rewire_group_edges(graph, &id)?;
            if let Some(group) = graph.node_groups.iter().find(|g| g.id == id).cloned() {
                layout_group_members(&group, &mut graph.nodes);
            }
            Ok(())
        });
        if ok {
            self.selected_graph_nodes.clear();
            self.state.graph_selection = None;
            self.selected_graph_group = Some(created_id);
            if let Some(snap) = self.current_graph_snapshot() {
                self.clear_pending_wire_if_grouped(&snap);
            }
        }
        ok
    }

    pub(super) fn clear_pending_wire_if_grouped(&mut self, graph: &AudioGraphConfig) {
        if let Some(pending) = &self.pending_wire_from
            && is_node_in_any_group(&pending.node_id, &graph.node_groups)
        {
            self.pending_wire_from = None;
        }
    }

    pub fn add_node_to_group_with_undo(&mut self, group_id: &str, node_id: &str) -> bool {
        let Some(prev_graph) = self.current_graph_snapshot() else {
            return false;
        };
        let Some(group) = prev_graph
            .node_groups
            .iter()
            .find(|g| g.id == group_id)
            .cloned()
        else {
            self.last_error = Some(format!("node group `{group_id}` not found"));
            return false;
        };
        let Some(node) = prev_graph.nodes.iter().find(|n| n.id == node_id).cloned() else {
            self.last_error = Some(format!("graph node `{node_id}` not found"));
            return false;
        };
        if let DropTargetEvaluation::Incompatible { reason, .. } =
            evaluate_group_drop_compatibility_with_groups(
                &prev_graph,
                &group,
                &node,
                &self.desired_config.groups,
            )
        {
            self.last_error = Some(reason);
            return false;
        }

        if matches!(node.kind, GraphNodeKind::Input | GraphNodeKind::Output) {
            if let Err(err) =
                voxid::group_sync::validate_group_sync_invariants(&self.desired_config)
            {
                self.last_error = Some(err.to_string());
                return false;
            }
            let Some(device_id) = node.device_id.clone() else {
                self.last_error = Some(format!(
                    "endpoint node `{node_id}` has no associated device_id"
                ));
                return false;
            };
            let is_output = node.kind == GraphNodeKind::Output;
            let already_in_sidebar = self.desired_config.groups.iter().any(|g| g.id == group_id);

            let mut next_cfg = if already_in_sidebar {
                match crate::state_actions::reduce(
                    &self.desired_config,
                    crate::state_actions::StateAction::AssignDeviceToGroup {
                        device_id,
                        group_id: Some(group_id.to_string()),
                    },
                ) {
                    Ok(cfg) => cfg,
                    Err(err) => {
                        self.last_error = Some(err.to_string());
                        return false;
                    }
                }
            } else {
                // Promote a DSP Empty frame into a ChannelGroup-backed endpoint group (root ADR 0196).
                let mut promoted = self.desired_config.clone();
                let cg_kind = if is_output {
                    voxid::config::GroupKind::Output
                } else {
                    voxid::config::GroupKind::Dca
                };
                for existing in &mut promoted.groups {
                    if existing.kind.is_output() == is_output {
                        existing.member_ids.retain(|m| m != &device_id);
                    }
                }
                let mut cg =
                    voxid::config::ChannelGroup::new(group.id.clone(), group.name.clone(), cg_kind);
                cg.member_ids.push(device_id);
                cg.enabled = group.enabled;
                cg.mute = false;
                promoted.groups.push(cg);
                if let Err(err) =
                    voxid::group_sync::sync_endpoint_groups_from_channel_groups(&mut promoted)
                {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                if let Err(err) = promoted.validate() {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                promoted = promoted.normalized();
                if let Err(err) = voxid::group_sync::validate_group_sync_invariants(&promoted) {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                promoted
            };

            if let Some(ref mut g) = next_cfg.graph
                && let Some(grp) = g.node_groups.iter().find(|gr| gr.id == group_id).cloned()
            {
                layout_group_members(&grp, &mut g.nodes);
            }
            if self.commit_config_snapshot(next_cfg, true).is_err() {
                return false;
            }
            if let Some(snap) = self.current_graph_snapshot() {
                self.clear_pending_wire_if_grouped(&snap);
            }
            return true;
        }

        let gid = group_id.to_string();
        let nid = node_id.to_string();
        let ok = self.apply_graph_mutation_with_undo(|graph| {
            let old_gids: Vec<String> = graph
                .node_groups
                .iter()
                .filter(|g| g.id != gid && g.node_ids.iter().any(|id| id == &nid))
                .map(|g| g.id.clone())
                .collect();
            for old_gid in old_gids {
                if let Some(old_grp) = graph.node_groups.iter_mut().find(|g| g.id == old_gid) {
                    old_grp.node_ids.retain(|id| id != &nid);
                }
                super::layout::rewire_group_edges(graph, &old_gid)?;
                if let Some(old_grp) = graph.node_groups.iter().find(|g| g.id == old_gid).cloned() {
                    layout_group_members(&old_grp, &mut graph.nodes);
                }
            }
            insert_node_into_group(graph, &gid, &nid)
        });
        if ok && let Some(snap) = self.current_graph_snapshot() {
            self.clear_pending_wire_if_grouped(&snap);
        }
        ok
    }

    /// Pans the node editor canvas by `(dx, dy)` world px (or resets to `(0, 0)`), clamped and persisted (root ADR 0200, SC 2.5.7).
    pub fn pan_graph_step(&mut self, dx: f32, dy: f32, reset: bool) {
        if reset {
            self.graph_pan = (0.0, 0.0);
        } else {
            self.graph_pan = (
                voxid::config::UiLayoutConfig::clamp_graph_pan(self.graph_pan.0 + dx),
                voxid::config::UiLayoutConfig::clamp_graph_pan(self.graph_pan.1 + dy),
            );
        }
        self.persist_ui_layout();
    }

    /// Moves a graph node by `(dx, dy)` world px with a single Undo snapshot (or moves parent group / member order when grouped) (root ADR 0200, SC 2.5.7).
    pub fn nudge_node_position_with_undo(&mut self, node_id: &str, dx: f32, dy: f32) -> bool {
        let nid = node_id.to_string();
        self.apply_graph_mutation_with_undo(|graph| {
            let parent_gid = graph
                .node_groups
                .iter()
                .find(|g| g.node_ids.iter().any(|id| id == &nid))
                .map(|g| g.id.clone());
            if let Some(gid) = parent_gid {
                let mut reordered = false;
                if dx == 0.0
                    && dy != 0.0
                    && let Some(grp) = graph.node_groups.iter_mut().find(|g| g.id == gid)
                    && grp.node_ids.len() > 1
                    && let Some(pos) = grp.node_ids.iter().position(|id| id == &nid)
                {
                    if dy < 0.0 && pos > 0 {
                        grp.node_ids.swap(pos, pos - 1);
                        reordered = true;
                    } else if dy > 0.0 && pos + 1 < grp.node_ids.len() {
                        grp.node_ids.swap(pos, pos + 1);
                        reordered = true;
                    }
                }
                if !reordered && let Some(grp) = graph.node_groups.iter_mut().find(|g| g.id == gid)
                {
                    grp.position.x += dx;
                    grp.position.y += dy;
                }
                if let Some(grp) = graph.node_groups.iter().find(|g| g.id == gid).cloned() {
                    layout_group_members(&grp, &mut graph.nodes);
                }
                Ok(())
            } else {
                let node = graph
                    .nodes
                    .iter_mut()
                    .find(|n| n.id == nid)
                    .ok_or_else(|| format!("graph node `{nid}` not found"))?;
                node.position.x += dx;
                node.position.y += dy;
                Ok(())
            }
        })
    }

    /// Moves a node group frame and its members by `(dx, dy)` world px with a single Undo snapshot (root ADR 0200, SC 2.5.7).
    pub fn nudge_group_position_with_undo(&mut self, group_id: &str, dx: f32, dy: f32) -> bool {
        let gid = group_id.to_string();
        self.apply_graph_mutation_with_undo(|graph| {
            let grp_clone = {
                let grp = graph
                    .node_groups
                    .iter_mut()
                    .find(|g| g.id == gid)
                    .ok_or_else(|| format!("node group `{gid}` not found"))?;
                grp.position.x += dx;
                grp.position.y += dy;
                grp.clone()
            };
            layout_group_members(&grp_clone, &mut graph.nodes);
            Ok(())
        })
    }

    pub fn remove_node_from_group_with_undo(&mut self, group_id: &str, node_id: &str) -> bool {
        let is_sidebar_group = self.desired_config.groups.iter().any(|g| g.id == group_id);
        if is_sidebar_group {
            let Some(prev_graph) = self.current_graph_snapshot() else {
                return false;
            };
            let Some(node) = prev_graph.nodes.iter().find(|n| n.id == node_id) else {
                self.last_error = Some(format!("graph node `{node_id}` not found"));
                return false;
            };
            let Some(device_id) = node.device_id.clone() else {
                self.last_error = Some(format!(
                    "endpoint node `{node_id}` has no associated device_id"
                ));
                return false;
            };
            // Preserve the ChannelGroup and the empty canvas frame even when removing the last node.
            let mut next_cfg = match crate::state_actions::reduce(
                &self.desired_config,
                crate::state_actions::StateAction::AssignDeviceToGroup {
                    device_id,
                    group_id: None,
                },
            ) {
                Ok(cfg) => cfg,
                Err(err) => {
                    self.last_error = Some(err.to_string());
                    return false;
                }
            };
            if let Some(ref mut g) = next_cfg.graph
                && let Some(grp) = g.node_groups.iter().find(|gr| gr.id == group_id).cloned()
            {
                layout_group_members(&grp, &mut g.nodes);
            }
            return self.commit_config_snapshot(next_cfg, true).is_ok();
        }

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
        if self.desired_config.groups.iter().any(|g| g.id == gid) {
            return self.dispatch_with_undo(
                crate::state_actions::StateAction::RenameChannelGroup {
                    id: gid,
                    new_name: trimmed,
                },
            );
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
        let ok = if self.desired_config.groups.iter().any(|g| g.id == gid) {
            self.dispatch_with_undo(crate::state_actions::StateAction::DeleteChannelGroup {
                id: gid,
            })
        } else {
            self.apply_graph_mutation_with_undo(|graph| {
                let before = graph.node_groups.len();
                graph.node_groups.retain(|g| g.id != gid);
                if graph.node_groups.len() == before {
                    return Err(format!("node group `{gid}` not found"));
                }
                graph
                    .edges
                    .retain(|e| e.from.node_id != gid && e.to.node_id != gid);
                Ok(())
            })
        };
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

    pub fn drop_asset_on_node_editor(&mut self, dragged: &DraggedAsset, position: NodePosition) {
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
                let (source_kind, auto_play) =
                    voxid::asset_catalog::resolve_drop_source_kind(entry.category, None);
                if source_kind == voxid::config::InputSourceKind::LoopAudio {
                    self.file_loop_playing.insert(input_id, auto_play);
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
}
