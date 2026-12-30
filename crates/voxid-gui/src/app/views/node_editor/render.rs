//! `render` `impl VoxidApp` methods for the node editor (root ADR 0178).

use super::*;

fn group_context_menu_width(bypass_only: bool, text_scale: f32, canvas_width: f32) -> f32 {
    if !bypass_only {
        return GROUP_CONTEXT_MENU_WIDTH;
    }
    let width = 196.0 * text_scale;
    if canvas_width > 0.0 {
        width.min(canvas_width)
    } else {
        width
    }
}

impl crate::app::VoxidApp {
    pub(super) fn render_graph_port_chip(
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
                    border_color: Some(highlight_bg),
                    text_color: TEXT_ON_BRIGHT,
                },
                hover: ControlVisualStyle {
                    bg_color: highlight_bg,
                    border_color: Some(TEXT_ON_ACCENT),
                    text_color: TEXT_ON_BRIGHT,
                },
                active: ControlVisualStyle {
                    bg_color: highlight_bg,
                    border_color: Some(TEXT_ON_BRIGHT),
                    text_color: TEXT_ON_BRIGHT,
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
                .min_w(px(layout.port_chip_min_w))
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
                .text_size(crate::ui::rem_from_base_px(layout.port_chip_font_size))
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
                    palette.default.text_color,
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
                    palette.default.text_color,
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.node_editor.start_wire(port_ref.clone());
                    cx.notify();
                })),
        }
    }

    fn render_card_ports(
        geometry: CardGeometry,
        border: f32,
        target: &EndpointDragTarget,
        ports: (&[&str], &[&str]),
        pending_from: Option<&GraphPortRef>,
        zoom: f32,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let (node_id, group) = match target {
            EndpointDragTarget::Node(id) => (id, false),
            EndpointDragTarget::Group(id) => (id, true),
        };
        let mut elements = Vec::new();
        for (direction, names) in [
            (PortChipDirection::Input, ports.0),
            (PortChipDirection::Output, ports.1),
        ] {
            let side = match direction {
                PortChipDirection::Input => "in",
                PortChipDirection::Output => "out",
            };
            for (row, &name) in names.iter().enumerate() {
                let ((x, y), chip_w) = geometry.port(direction, row, name);
                let left = x - geometry.rect.0 - border;
                let top = y - geometry.rect.1 - border;
                let id = if group {
                    format!("port-group-{side}-{node_id}")
                } else {
                    format!("port-{side}-{node_id}-{name}")
                };
                if geometry.compact {
                    let d = COMPACT_PORT_DIAMETER;
                    let color = match direction {
                        PortChipDirection::Input => ACCENT_GREEN,
                        PortChipDirection::Output => ACCENT_AMBER,
                    };
                    elements.push(
                        div()
                            .id(id.clone())
                            .debug_selector(move || id.clone())
                            .absolute()
                            .left(px(left - d / 2.0))
                            .top(px(top - d / 2.0))
                            .w(px(d))
                            .h(px(d))
                            .rounded_sm()
                            .bg(rgb(color))
                            .into_any_element(),
                    );
                } else {
                    let port = GraphPortRef {
                        node_id: node_id.clone(),
                        port: name.to_string(),
                    };
                    let highlighted = match direction {
                        PortChipDirection::Input => pending_from.is_some(),
                        PortChipDirection::Output => pending_from == Some(&port),
                    };
                    elements.push(
                        Self::render_graph_port_chip(
                            direction,
                            port,
                            name,
                            id,
                            highlighted,
                            zoom,
                            cx,
                        )
                        .absolute()
                        .left(px(left - chip_w / 2.0))
                        .top(px(top - geometry.port_h / 2.0))
                        .w(px(chip_w))
                        .h(px(geometry.port_h))
                        .overflow_hidden()
                        .into_any_element(),
                    );
                }
            }
        }
        elements
    }

    fn render_compact_endpoint_title(
        id: String,
        title: String,
        height: f32,
        view: GraphView,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id.clone())
            .debug_selector(move || id.clone())
            .h(px(height))
            .px(px(view.zoom_px(6.0)))
            .flex()
            .items_center()
            .overflow_hidden()
            .text_color(rgb(TEXT_PRIMARY))
            .text_size(crate::ui::rem_from_base_px(view.zoom_px(14.0).max(7.0)))
            .child(div().min_w(px(0.0)).truncate().child(title))
    }

    pub(super) fn render_endpoint_header(
        &self,
        target: EndpointDragTarget,
        title: String,
        enabled: bool,
        bypass: bool,
        show_bypass: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let layout = EndpointZoomLayout::from_zoom(self.layout.graph_zoom());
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
        let mut controls = div()
            .flex()
            .when(!is_group, |el| el.flex_wrap())
            .flex_shrink_0()
            .max_w_full()
            .items_center()
            .gap(px(layout.header_gap));

        if !is_group || !show_bypass {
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
            controls = controls.child(crate::app::with_abbreviated_tooltip(
                en_btn, en_id, en_label, cx,
            ));
        }

        if show_bypass {
            let id_byp = id.clone();
            let byp_dbg = byp_id.clone();
            let byp_btn = small_toggle_scaled(
                byp_id.clone(),
                "BYP",
                bypass || (is_group && !enabled),
                layout.scale,
            )
            .debug_selector(move || byp_dbg.clone())
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_group {
                    this.toggle_series_group_bypass_with_undo(&id_byp);
                } else {
                    this.set_graph_node_bypass_with_undo(&id_byp, !bypass);
                }
                cx.notify();
            }));
            controls = controls.child(crate::app::with_abbreviated_tooltip(
                byp_btn, byp_id, "BYP", cx,
            ));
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
            .py(px(layout.header_pad_y))
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE));
        if is_group {
            let header_debug = format!("group-header-{id}");
            header = header
                .debug_selector(move || header_debug.clone())
                .flex_shrink_0();
        } else {
            header = header.flex_wrap();
        }
        let title_dbg = title_id.clone();
        let title_el = if is_group
            && let Some((ren_id, buf, focus_handle)) = self.node_editor.group_rename()
            && ren_id == id
        {
            apply_control_height(div(), layout.scale)
                .id(SharedString::from(title_id.clone()))
                .debug_selector(move || title_dbg.clone())
                .flex_1()
                .min_w(px(0.0))
                .px_1()
                .rounded_sm()
                .bg(rgb(BG_TRACK))
                .border_1()
                .border_color(rgb(ACCENT_BLUE))
                .text_size(crate::ui::rem_from_base_px(layout.title_font_size))
                .text_color(rgb(TEXT_PRIMARY))
                .track_focus(focus_handle)
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    this.handle_group_rename_key_down(event, cx);
                }))
                .flex()
                .flex_col()
                .justify_center()
                // The header is one line high, so keep the end being typed visible.
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_start()
                        .child(format!("{buf}|")),
                )
        } else {
            let mut title_div = div()
                .id(SharedString::from(title_id.clone()))
                .debug_selector(move || title_dbg.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(crate::ui::rem_from_base_px(layout.title_font_size))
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
                            this.close_graph_context_menu();
                            this.select_graph_group_on_left_click(&id_title);
                            this.begin_group_rename(&id_title, window, cx);
                            cx.notify();
                        }
                    }),
                );
            }
            crate::app::with_truncated_tooltip(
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

    pub(crate) fn render_node_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_NODE_EDITOR);
        #[cfg(test)]
        self.node_editor_build_count_for_test.set(
            self.node_editor_build_count_for_test
                .get()
                .saturating_add(1),
        );
        let graph: AudioGraphConfig = self
            .node_editor
            .preview_graph()
            .cloned()
            .or_else(|| self.bridge.as_ref().and_then(|b| b.config().graph.clone()))
            .unwrap_or_default();

        let view = self.graph_view();
        let zoom = view.zoom();
        let selected = self.node_editor.selection().clone();
        let pending_from = self.node_editor.pending_wire().cloned();

        // Single-row compact toolbar capped at 8 always-visible controls (+3 on selection/wire) (root ADR 0201).
        let palette_open = matches!(
            self.active_context_menu(),
            Some(crate::app::ContextMenuState::AddNodePalette { .. })
        );
        let chain_menu_open = matches!(
            self.active_context_menu(),
            Some(crate::app::ContextMenuState::Overflow {
                menu_id: "node-editor-chain-menu",
                ..
            })
        );
        let view_menu_open = matches!(
            self.active_context_menu(),
            Some(crate::app::ContextMenuState::Overflow {
                menu_id: "node-editor-view-menu",
                ..
            })
        );

        let has_graph_sel =
            self.node_editor.is_inspecting() || self.node_editor.selected_group().is_some();
        let selected_count = self.node_editor.selected_nodes().len();
        let show_selection_group = pending_from.is_some() || selected_count > 0 || has_graph_sel;

        let toolbar_row = labeled_toolbar_row()
            .child(
                add_node_palette_trigger(
                    AddNodePaletteMenuSpec {
                        trigger_id: "add-node-palette-trigger",
                        menu_id: "add-node-palette-menu",
                        categories: &NodePaletteCategory::ALL,
                    },
                    palette_open,
                )
                .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                    let pos = ev.position();
                    let _ = this.toggle_add_node_palette_menu(
                        f32::from(pos.x).max(8.0),
                        f32::from(pos.y) + 18.0,
                    );
                    cx.notify();
                })),
            )
            .when(show_selection_group, |row| {
                let selection_buttons = div()
                    .max_w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .when(pending_from.is_some(), |d| {
                        d.child(
                            pill_button("cancel-wire", "Cancel Wire", true)
                                .flex_shrink_0()
                                .debug_selector(|| "cancel-wire".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.node_editor.cancel_wire();
                                    cx.notify();
                                })),
                        )
                    })
                    .when(selected_count > 0, |d| {
                        d.child(
                            pill_button(
                                "group-selected-nodes",
                                format!("Group ({selected_count})"),
                                false,
                            )
                            .flex_shrink_0()
                            .debug_selector(|| "group-selected-nodes".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.create_node_group_from_selection(None);
                                cx.notify();
                            })),
                        )
                    })
                    .when(has_graph_sel, |d| {
                        d.child(
                            pill_button("delete-graph-sel", "Delete", false)
                                .flex_shrink_0()
                                .debug_selector(|| "delete-graph-sel".to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_selected_graph_target();
                                    cx.notify();
                                })),
                        )
                    });
                row.child(toolbar_divider())
                    .child(toolbar_group("Selection:", selection_buttons))
            })
            .child(toolbar_divider())
            .child(toolbar_group(
                "History:",
                div()
                    .max_w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        pill_button("graph-undo", "Undo", !self.undo_stack.is_empty())
                            .flex_shrink_0()
                            .debug_selector(|| "graph-undo".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.undo_config() {
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        pill_button("graph-redo", "Redo", !self.redo_stack.is_empty())
                            .flex_shrink_0()
                            .debug_selector(|| "graph-redo".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.redo_config() {
                                    cx.notify();
                                }
                            })),
                    ),
            ))
            .child(toolbar_divider())
            .child(
                overflow_menu_trigger(
                    OverflowMenuSpec {
                        trigger_id: "node-editor-chain-trigger",
                        trigger_label: "Chain",
                        menu_id: "node-editor-chain-menu",
                    },
                    chain_menu_open,
                )
                .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                    let pos = ev.position();
                    let _ = this.toggle_overflow_menu(
                        "node-editor-chain-menu",
                        f32::from(pos.x).max(8.0),
                        f32::from(pos.y) + 18.0,
                    );
                    cx.notify();
                })),
            )
            .child(
                overflow_menu_trigger(
                    OverflowMenuSpec {
                        trigger_id: "node-editor-view-trigger",
                        trigger_label: "View",
                        menu_id: "node-editor-view-menu",
                    },
                    view_menu_open,
                )
                .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                    let pos = ev.position();
                    let _ = this.toggle_overflow_menu(
                        "node-editor-view-menu",
                        f32::from(pos.x).max(8.0),
                        f32::from(pos.y) + 18.0,
                    );
                    cx.notify();
                })),
            )
            .child(toolbar_divider())
            .child(toolbar_group(
                "Zoom:",
                render_zoom_controls(
                    ZoomControlIds {
                        zoom_out: "zoom-out",
                        label: "zoom-level-label",
                        zoom_in: "zoom-in",
                        reset: "zoom-reset",
                    },
                    zoom,
                    cx,
                    |this, _, cx| {
                        this.layout.step_graph_zoom(-0.1);
                        this.persist_ui_layout();
                        cx.notify();
                    },
                    |this, _, cx| {
                        this.layout.step_graph_zoom(0.1);
                        this.persist_ui_layout();
                        cx.notify();
                    },
                    |this, _, cx| {
                        this.layout.reset_graph_view();
                        this.persist_ui_layout();
                        cx.notify();
                    },
                ),
            ));

        let sub_toolbar = div()
            .id("node-editor-toolbar")
            .debug_selector(|| "node-editor-toolbar".to_string())
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_PANEL))
            .flex()
            .flex_col()
            .gap_1()
            .child(toolbar_row);

        // Reuse cached node screen rects, obstacles, exclusions, and routed edges (ADR 0181).
        let render_cache = self.get_or_build_graph_render_cache(&graph, view);
        let edges_shared: Rc<Vec<GraphEdgeConfig>> = Rc::new(graph.edges.clone());
        let edges_for_canvas = Rc::clone(&edges_shared);
        let active_edges = reachable_graph_edges(
            &graph,
            &self.desired_config.inputs,
            &self.desired_config.outputs,
        );
        let render_cache_for_canvas = Rc::clone(&render_cache);
        let selected_for_canvas = selected.clone();
        let canvas_origin_cell = Rc::clone(self.node_editor.canvas_origin());
        let canvas_bounds_cell = Rc::clone(self.node_editor.canvas_size());
        let snap_guides = self.node_editor.snap_guides();
        let marquee_for_canvas = self.node_editor.marquee();
        #[cfg(test)]
        let painted_edges = self.node_editor.painted_edges_for_test();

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
                let step = compute_canvas_grid_step(bw, bh, view.scale());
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
                    let gx_screen = ox + view.point_to_canvas((gx_world, 0.0)).0;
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
                    let gy_screen = oy + view.point_to_canvas((0.0, gy_world)).1;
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

                #[cfg(test)]
                painted_edges.borrow_mut().clear();
                // Draw directed edges from cached bezier segments (ADR 0181).
                for (edge, active) in edges_for_canvas.iter().zip(&active_edges) {
                    let key = (edge.from.clone(), edge.to.clone());
                    let Some(segments) = render_cache_for_canvas.routed_edges.get(&key) else {
                        continue;
                    };
                    let Some(first_seg) = segments.first() else {
                        continue;
                    };

                    let is_sel = matches!(
                        &selected_for_canvas,
                        GraphSelection::Edge { from, to }
                            if from == &edge.from && to == &edge.to
                    );
                    let color = graph_edge_color(*active, is_sel);

                    let width = if is_sel { 3.0 } else { 2.0 };
                    let mut pb = PathBuilder::stroke(px(width));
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
                        #[cfg(test)]
                        painted_edges.borrow_mut().push((color, width));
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
        let render_cache_for_right_hit = Rc::clone(&render_cache);

        let mut canvas_area = crate::ui::apply_focus_ring(
            div()
                .id("node-editor-canvas")
                .debug_selector(|| "node-editor-canvas".to_string())
                .accessibility_id("node-editor-canvas")
                .aria_label("Node Editor Canvas")
                .relative()
                .flex_1()
                .overflow_hidden()
                .bg(rgb(BG_WINDOW)),
            true,
            true,
        )
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
            match ev.keystroke.key.as_str() {
                "left" | "arrowleft" => {
                    this.pan_graph_step(-64.0, 0.0, false);
                    cx.notify();
                    cx.stop_propagation();
                }
                "right" | "arrowright" => {
                    this.pan_graph_step(64.0, 0.0, false);
                    cx.notify();
                    cx.stop_propagation();
                }
                "up" | "arrowup" => {
                    this.pan_graph_step(0.0, -64.0, false);
                    cx.notify();
                    cx.stop_propagation();
                }
                "down" | "arrowdown" => {
                    this.pan_graph_step(0.0, 64.0, false);
                    cx.notify();
                    cx.stop_propagation();
                }
                "home" => {
                    this.pan_graph_step(0.0, 0.0, true);
                    cx.notify();
                    cx.stop_propagation();
                }
                _ => {}
            }
        }))
        .drag_over::<DraggedChannel>(|style, _, _, _| {
            style.border_1().border_color(rgb(ACCENT_BLUE))
        })
        .on_drop(cx.listener(|this, dragged: &DraggedChannel, window, cx| {
            let pos = this.canvas_drop_position(window);
            this.drop_channel_on_node_editor(dragged.channel_id, pos);
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                this.close_graph_context_menu();
                if !this.node_editor.is_dragging_endpoint() {
                    let px_x: f32 = ev.position.x.into();
                    let px_y: f32 = ev.position.y.into();
                    let (ox, oy) = this.node_editor.canvas_origin().get();
                    if let Some((edge, _)) = hit_test_edge_with_cache(
                        (px_x - ox, px_y - oy),
                        &edges_for_left_hit,
                        &render_cache_for_left_hit,
                    ) {
                        this.node_editor.select_edge(edge.from, edge.to);
                        cx.notify();
                        return;
                    }
                    if ev.modifiers.shift {
                        let lx = px_x - ox;
                        let ly = px_y - oy;
                        this.node_editor.start_marquee((lx, ly));
                    } else {
                        this.node_editor.start_canvas_press((px_x, px_y));
                    }
                    cx.notify();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                this.close_graph_context_menu();
                let px_x: f32 = ev.position.x.into();
                let px_y: f32 = ev.position.y.into();
                let (ox, oy) = this.node_editor.canvas_origin().get();
                let lx = px_x - ox;
                let ly = px_y - oy;
                if let Some((edge, _)) = hit_test_edge_with_cache(
                    (lx, ly),
                    &edges_for_right_hit,
                    &render_cache_for_right_hit,
                ) {
                    this.node_editor
                        .select_edge(edge.from.clone(), edge.to.clone());
                    let (cw, ch) = this.node_editor.canvas_size().get();
                    let (cx_pos, cy_pos) = clamp_context_menu_position(
                        lx,
                        ly,
                        cw,
                        ch,
                        EDGE_CONTEXT_MENU_WIDTH,
                        EDGE_CONTEXT_MENU_HEIGHT,
                    );
                    let _ = this.open_edge_context_menu(edge.from, edge.to, cx_pos, cy_pos);
                    cx.notify();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                let px_x: f32 = ev.position.x.into();
                let px_y: f32 = ev.position.y.into();
                this.node_editor.start_canvas_drag((px_x, px_y));
                cx.notify();
            }),
        )
        .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
            let delta_y: f32 = ev.delta.pixel_delta(px(16.0)).y.into();
            if delta_y.abs() < 0.01 {
                return;
            }
            let old_zoom = this.layout.graph_zoom();
            let factor = if delta_y > 0.0 { 1.08 } else { 1.0 / 1.08 };
            let new_zoom = (old_zoom * factor).clamp(0.5, 2.0);
            if (new_zoom - old_zoom).abs() < 1e-4 {
                return;
            }
            let (ox, oy) = this.node_editor.canvas_origin().get();
            let cursor_x: f32 = ev.position.x.into();
            let cursor_y: f32 = ev.position.y.into();
            let next = this
                .graph_view()
                .zoomed_at((cursor_x - ox, cursor_y - oy), new_zoom);
            this.layout.show_graph_at(next.pan(), next.zoom());
            this.persist_ui_layout();
            cx.notify();
        }))
        .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
            if this.layout.pane_height_drag().is_some() || this.node_editor.dsp_drag().is_some() {
                return;
            }
            let cur_x: f32 = ev.position.x.into();
            let cur_y: f32 = ev.position.y.into();
            if this.node_editor.is_dragging_endpoint() {
                // Handled at root level so drags continue even if the canvas hitbox lags or exits bounds.
                return;
            }
            let (ox, oy) = this.node_editor.canvas_origin().get();
            if this.node_editor.drag_marquee_to((cur_x - ox, cur_y - oy)) {
                cx.notify();
            } else if let Some(moved) = this.node_editor.drag_canvas_to((cur_x, cur_y)) {
                let moved = this.graph_view().delta_to_world(moved);
                this.layout.drag_graph(moved);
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
                this.node_editor.finish_canvas_drag();
                cx.notify();
            }),
        )
        .child(bg_and_edges_canvas);

        // Render group frames behind node cards
        let endpoint_layout = EndpointZoomLayout::from_zoom(zoom);
        let drop_target_eval = match self.node_editor.dragging_endpoint() {
            Some((EndpointDragTarget::Node(nid), cur_x, cur_y)) => {
                let pointer_world =
                    view.window_to_world((*cur_x, *cur_y), self.node_editor.canvas_origin().get());
                evaluate_drop_target_group_at_with_groups(
                    &graph,
                    self.drag_start_config_snapshot
                        .as_ref()
                        .and_then(|c| c.graph.as_ref()),
                    nid,
                    Some(pointer_world),
                    view.scale(),
                    &self.desired_config.groups,
                )
            }
            _ => None,
        };
        for group in &graph.node_groups {
            let Some(geometry) = render_cache.card(&group.id) else {
                continue;
            };
            let (gx, gy, gw, gh) = geometry.rect;
            let is_group_selected = self.node_editor.selected_group() == Some(group.id.as_str());
            let group_kind = derive_group_kind(group, &graph.nodes);
            let (group_in_ports, group_out_ports) = group_kind.ports();
            let show_group_in = !group_in_ports.is_empty();
            let show_group_out = !group_out_ports.is_empty();
            let bypass_only = show_group_in && show_group_out;
            // Legacy OFF on a series group still passes its input through.
            let effective_group = (bypass_only && !group.enabled).then(|| NodeGroupConfig {
                enabled: true,
                bypass: true,
                ..group.clone()
            });
            let display_group = effective_group.as_ref().unwrap_or(group);
            let frame_border = endpoint_frame_border(
                group_frame_drop_state(drop_target_eval.as_ref(), &group.id),
                is_group_selected,
                display_group.enabled,
            );
            let group_state_badge =
                group_frame_state_badge(drop_target_eval.as_ref(), display_group);
            let gid_sel = group.id.clone();
            let gid_ctx = group.id.clone();
            let target = EndpointDragTarget::Group(group.id.clone());
            let ports = Self::render_card_ports(
                geometry,
                frame_border.width_px,
                &target,
                (group_in_ports, group_out_ports),
                pending_from.as_ref(),
                zoom,
                cx,
            );
            let header = if geometry.compact {
                let header = format!("group-header-{}", group.id);
                div()
                    .id(header.clone())
                    .debug_selector(move || header.clone())
                    .child(Self::render_compact_endpoint_title(
                        format!("group-title-{}", group.id),
                        group.name.clone(),
                        geometry.header_h,
                        view,
                    ))
                    .into_any_element()
            } else {
                self.render_endpoint_header(
                    target,
                    group.name.clone(),
                    group.enabled,
                    group.bypass,
                    bypass_only,
                    cx,
                )
                .h(px(geometry.header_h))
                .into_any_element()
            };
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
                    .aria_label(group.name.clone())
                    .aria_selected(is_group_selected)
                    .overflow_hidden()
                    .rounded_md()
                    .border(px(frame_border.width_px))
                    .border_color(rgb(frame_border.color))
                    .bg(gpui::rgba(0x1f263344))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            if this.layout.pane_height_drag().is_some() {
                                return;
                            }
                            cx.stop_propagation();
                            this.dismiss_tooltip();
                            this.close_graph_context_menu();
                            if ev.click_count >= 2 {
                                this.select_graph_group_on_left_click(&gid_sel);
                                this.begin_group_rename(&gid_sel, window, cx);
                                cx.notify();
                                return;
                            }
                            let px_x: f32 = ev.position.x.into();
                            let px_y: f32 = ev.position.y.into();
                            this.drag_start_config_snapshot = Some(this.desired_config.clone());
                            let target = EndpointDragTarget::Group(gid_sel.clone());
                            let graph = this.desired_config.graph.as_ref();
                            this.node_editor
                                .start_endpoint_drag(target, (px_x, px_y), graph);
                            this.select_graph_group_on_left_click(&gid_sel);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.dismiss_tooltip();
                            this.close_graph_context_menu();
                            this.select_graph_group_on_left_click(&gid_ctx);
                            let (ox, oy) = this.node_editor.canvas_origin().get();
                            let mx: f32 = ev.position.x.into();
                            let my: f32 = ev.position.y.into();
                            let (cw, ch) = this.node_editor.canvas_size().get();
                            let (cx_pos, cy_pos) = clamp_context_menu_position(
                                mx - ox,
                                my - oy,
                                cw,
                                ch,
                                group_context_menu_width(
                                    bypass_only,
                                    this.layout.ui_text_scale(),
                                    cw,
                                ),
                                GROUP_CONTEXT_MENU_HEIGHT,
                            );
                            let _ = this.open_group_context_menu(gid_ctx.clone(), cx_pos, cy_pos);
                            cx.notify();
                        }),
                    )
                    .child(header)
                    .when_some(group_state_badge, |el, st| {
                        let st_dbg = format!("group-state-badge-{}", group.id);
                        el.child(
                            div()
                                .id(SharedString::from(st_dbg.clone()))
                                .debug_selector(move || st_dbg.clone())
                                .w_full()
                                .flex()
                                .justify_center()
                                .pt(px(2.0 * zoom))
                                .child(badge(st.label, st.tone)),
                        )
                    })
                    .children(ports),
            );
        }

        // Render interactive node cards on top of the canvas
        for node in &graph.nodes {
            let is_selected = self.node_editor.selected_nodes().contains(&node.id);
            let (in_ports, out_ports) = node.kind.ports();
            let in_group = is_node_in_any_group(&node.id, &graph.node_groups);
            let node_id = node.id.clone();
            let node_id_drag = node.id.clone();
            let node_id_ctx = node.id.clone();
            let title = node
                .label
                .clone()
                .unwrap_or_else(|| node.kind.display_name().to_string());

            let Some(geometry) = render_cache.card(&node.id) else {
                continue;
            };
            let (nx, ny, nw, nh) = geometry.rect;
            let target = EndpointDragTarget::Node(node.id.clone());
            let param_badge = (!geometry.compact)
                .then(|| dsp_node_param_summary_for_graph(node, &graph))
                .flatten();
            let card_debug_id = format!("graph-node-{}", node.id);
            let badge_debug_id = format!("node-param-badge-{}", node.id);
            let frame_border = endpoint_frame_border(None, is_selected, node.enabled);
            let ports = if in_group {
                Vec::new()
            } else {
                Self::render_card_ports(
                    geometry,
                    frame_border.width_px,
                    &target,
                    (in_ports, out_ports),
                    pending_from.as_ref(),
                    zoom,
                    cx,
                )
            };
            let header = if geometry.compact {
                Self::render_compact_endpoint_title(
                    format!("card-title-{}", node.id),
                    title.clone(),
                    geometry.header_h,
                    view,
                )
                .into_any_element()
            } else {
                self.render_endpoint_header(
                    target,
                    title.clone(),
                    node.enabled,
                    node.bypass,
                    !in_group,
                    cx,
                )
                .h(px(geometry.header_h))
                .into_any_element()
            };
            let card = div()
                .id(card_debug_id.clone())
                .debug_selector(move || card_debug_id.clone())
                .absolute()
                .left(px(nx))
                .top(px(ny))
                .w(px(nw))
                .h(px(nh))
                .aria_label(title)
                .aria_selected(is_selected)
                .overflow_hidden()
                .rounded_md()
                .border(px(frame_border.width_px))
                .border_color(rgb(frame_border.color))
                .bg(rgb(BG_CARD))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_tooltip();
                        if this.layout.pane_height_drag().is_some() {
                            return;
                        }
                        this.close_graph_context_menu();
                        let px_x: f32 = ev.position.x.into();
                        let px_y: f32 = ev.position.y.into();
                        this.drag_start_config_snapshot = Some(this.desired_config.clone());
                        let target = EndpointDragTarget::Node(node_id_drag.clone());
                        let graph = this.desired_config.graph.as_ref();
                        this.node_editor
                            .start_endpoint_drag(target, (px_x, px_y), graph);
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
                        this.close_graph_context_menu();
                        let (ox, oy) = this.node_editor.canvas_origin().get();
                        let mx: f32 = ev.position.x.into();
                        let my: f32 = ev.position.y.into();
                        this.select_graph_node_on_right_click(&node_id_ctx);
                        let (cw, ch) = this.node_editor.canvas_size().get();
                        let menu_h = this
                            .node_editor
                            .preview_graph()
                            .or_else(|| {
                                this.bridge.as_ref().and_then(|b| b.config().graph.as_ref())
                            })
                            .map_or_else(
                                || {
                                    node_context_menu_height(
                                        false,
                                        !this.node_editor.selected_nodes().is_empty(),
                                        0,
                                    )
                                },
                                |g| {
                                    let member_gid = g
                                        .node_groups
                                        .iter()
                                        .find(|grp| grp.node_ids.contains(&node_id_ctx))
                                        .map(|grp| grp.id.as_str());
                                    let compat_count = compatible_groups_for_node_menu(
                                        g,
                                        &this.desired_config.groups,
                                        &node_id_ctx,
                                        member_gid,
                                    )
                                    .len();
                                    node_context_menu_height(
                                        member_gid.is_some(),
                                        !this.node_editor.selected_nodes().is_empty(),
                                        compat_count,
                                    )
                                },
                            );
                        let (cx_pos, cy_pos) = clamp_context_menu_position(
                            mx - ox,
                            my - oy,
                            cw,
                            ch,
                            NODE_CONTEXT_MENU_WIDTH,
                            menu_h,
                        );
                        let _ = this.open_node_context_menu(node_id_ctx.clone(), cx_pos, cy_pos);
                        cx.notify();
                    }),
                )
                .child(header)
                .when_some(param_badge, |d, param_text| {
                    d.child(
                        div()
                            .id(badge_debug_id.clone())
                            .debug_selector(move || badge_debug_id.clone())
                            .h(px(geometry.badge_h))
                            .px(px(endpoint_layout.badge_pad_x))
                            .pb(px(endpoint_layout.badge_pad_bottom))
                            .truncate()
                            .text_size(crate::ui::rem_from_base_px(endpoint_layout.badge_font_size))
                            .text_color(rgb(TEXT_MUTED))
                            .child(param_text),
                    )
                })
                .children(ports);

            canvas_area = canvas_area.child(card);
            if let Some(label) = self.node_change_label(node) {
                let id = format!("node-pending-{}", node.id);
                canvas_area = canvas_area.child(
                    div()
                        .debug_selector(move || id.clone())
                        .absolute()
                        .left(px(nx))
                        .top(px(ny + nh))
                        .text_size(crate::ui::rem_from_base_px(endpoint_layout.badge_font_size))
                        .text_color(rgb(ACCENT_AMBER))
                        .child(label),
                );
            }
        }

        // Single canonical floating inspector panel (root ADR 0201).
        match &selected {
            GraphSelection::Nodes(nodes) => {
                if let Some(selected_id) = nodes.inspected()
                    && let Some(panel) = self.render_inline_graph_param_panel(selected_id, cx)
                {
                    canvas_area = canvas_area.child(panel);
                }
            }
            GraphSelection::Edge { from, to } => {
                canvas_area = canvas_area.child(self.render_inline_graph_edge_panel(from, to, cx));
            }
            GraphSelection::Group(group_id) => {
                if let Some(panel) = self.render_inline_graph_group_panel(group_id, cx) {
                    canvas_area = canvas_area.child(panel);
                }
            }
            GraphSelection::None => {}
        }

        if let Some((ctx_from, ctx_to, raw_mx, raw_my)) = self.active_edge_context_menu() {
            let (cw, ch) = self.node_editor.canvas_size().get();
            let (mx, my) = if cw > 0.0 && ch > 0.0 {
                clamp_context_menu_position(
                    raw_mx,
                    raw_my,
                    cw,
                    ch,
                    EDGE_CONTEXT_MENU_WIDTH,
                    EDGE_CONTEXT_MENU_HEIGHT,
                )
            } else {
                (raw_mx, raw_my)
            };
            let from_del = ctx_from.clone();
            let to_del = ctx_to.clone();
            let mut insert_list = div()
                .id("ctx-edge-insert-list")
                .max_h(px(EDGE_INSERT_LIST_MAX_HEIGHT_PX))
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
                        this.close_graph_context_menu();
                        cx.notify();
                    })),
                );
            }
            let mut edge_menu = ContextMenuFrame::new("edge-context-menu", mx, my)
                .width_px(EDGE_CONTEXT_MENU_WIDTH);
            if ch > 0.0 {
                edge_menu = edge_menu.max_height_px((ch - 8.0).max(80.0));
            }
            canvas_area = canvas_area.child(
                edge_menu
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
                        pill_button_danger("ctx-edge-delete", "Delete Edge")
                            .debug_selector(|| "ctx-edge-delete".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.node_editor
                                    .select_edge(from_del.clone(), to_del.clone());
                                this.delete_selected_graph_target();
                                this.close_graph_context_menu();
                                cx.notify();
                            })),
                    ),
            );
        }

        if let Some((ctx_node_id, raw_mx, raw_my)) = self.active_node_context_menu() {
            let (cw, ch) = self.node_editor.canvas_size().get();
            let member_group_id = graph
                .node_groups
                .iter()
                .find(|g| g.node_ids.contains(&ctx_node_id))
                .map(|g| g.id.clone());
            let can_group_sel = !self.node_editor.selected_nodes().is_empty();
            let compatible_groups = compatible_groups_for_node_menu(
                &graph,
                &self.desired_config.groups,
                &ctx_node_id,
                member_group_id.as_deref(),
            );
            let menu_h = node_context_menu_height(
                member_group_id.is_some(),
                can_group_sel,
                compatible_groups.len(),
            );
            let (mx, my) = if cw > 0.0 && ch > 0.0 {
                clamp_context_menu_position(raw_mx, raw_my, cw, ch, NODE_CONTEXT_MENU_WIDTH, menu_h)
            } else {
                (raw_mx, raw_my)
            };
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
            let id_rm_grp = ctx_node_id.clone();
            let mut menu = ContextMenuFrame::new("node-context-menu", mx, my)
                .width_px(NODE_CONTEXT_MENU_WIDTH);
            if ch > 0.0 {
                menu = menu.max_height_px((ch - 8.0).max(80.0));
            }
            menu = menu
                .child(
                    pill_button_menu_item("ctx-node-edit-params", "Edit Parameters")
                        .debug_selector(|| "ctx-node-edit-params".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.node_editor.inspect_node(&id_edit);
                            this.state.right_pane_collapsed = false;
                            this.close_graph_context_menu();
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
                        this.close_graph_context_menu();
                        cx.notify();
                    })),
                );
            if member_group_id.is_none() {
                menu = menu.child(
                    pill_button_menu_item(
                        "ctx-node-bypass",
                        if cur_bypass {
                            "Unbypass Node"
                        } else {
                            "Bypass Node"
                        },
                    )
                    .debug_selector(|| "ctx-node-bypass".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_graph_node_bypass_with_undo(&id_byp, !cur_bypass);
                        this.close_graph_context_menu();
                        cx.notify();
                    })),
                );
            }
            if can_group_sel {
                menu = menu.child(
                    pill_button("ctx-node-group-sel", "Group Selected", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.create_node_group_from_selection(None);
                            this.close_graph_context_menu();
                            cx.notify();
                        }),
                    ),
                );
            }
            if let Some(gid) = member_group_id.clone() {
                menu = menu.child(
                    pill_button("ctx-node-ungroup-member", "Remove from Group", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.remove_node_from_group_with_undo(&gid, &id_rm_grp);
                            this.close_graph_context_menu();
                            cx.notify();
                        }),
                    ),
                );
            }
            for (target_gid, target_gname) in compatible_groups {
                let target_nid = ctx_node_id.clone();
                let btn_id = format!("ctx-node-add-to-group-{target_gid}");
                let dbg = btn_id.clone();
                let label = if member_group_id.is_some() {
                    format!("Move to Group: {target_gname}")
                } else {
                    format!("Add to Group: {target_gname}")
                };
                menu = menu.child(
                    pill_button_menu_item(btn_id, label)
                        .debug_selector(move || dbg.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.add_node_to_group_with_undo(&target_gid, &target_nid);
                            this.close_graph_context_menu();
                            cx.notify();
                        })),
                );
            }
            for (btn_id, label, dx, dy) in [
                ("ctx-node-move-left", "Move Left", -20.0_f32, 0.0_f32),
                ("ctx-node-move-right", "Move Right", 20.0_f32, 0.0_f32),
                ("ctx-node-move-up", "Move Up", 0.0_f32, -20.0_f32),
                ("ctx-node-move-down", "Move Down", 0.0_f32, 20.0_f32),
            ] {
                let nid_mv = ctx_node_id.clone();
                menu = menu.child(
                    pill_button_menu_item(btn_id, label)
                        .debug_selector(move || btn_id.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.nudge_node_position_with_undo(&nid_mv, dx, dy);
                            this.close_graph_context_menu();
                            cx.notify();
                        })),
                );
            }
            menu = menu.child(
                pill_button_danger("ctx-node-delete", "Delete Node")
                    .debug_selector(|| "ctx-node-delete".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.node_editor.inspect_node(&id_del);
                        this.delete_selected_graph_target();
                        this.close_graph_context_menu();
                        cx.notify();
                    })),
            );
            canvas_area = canvas_area.child(menu);
        }

        if let Some((ctx_group_id, raw_mx, raw_my)) = self.active_group_context_menu()
            && let Some(group) = graph.node_groups.iter().find(|g| g.id == ctx_group_id)
        {
            let (cw, ch) = self.node_editor.canvas_size().get();
            let (inputs, outputs) = derive_group_kind(group, &graph.nodes).ports();
            let bypass_only = !inputs.is_empty() && !outputs.is_empty();
            let menu_width = group_context_menu_width(bypass_only, self.layout.ui_text_scale(), cw);
            let (mx, my) = if cw > 0.0 && ch > 0.0 {
                clamp_context_menu_position(
                    raw_mx,
                    raw_my,
                    cw,
                    ch,
                    menu_width,
                    GROUP_CONTEXT_MENU_HEIGHT,
                )
            } else {
                (raw_mx, raw_my)
            };
            let cur_enabled = group.enabled;
            let (toggle_id, toggle_label) = if bypass_only {
                (
                    "ctx-group-bypass",
                    if !cur_enabled || group.bypass {
                        "Resume Group Processing"
                    } else {
                        "Bypass Group"
                    },
                )
            } else {
                (
                    "ctx-group-enable",
                    if cur_enabled {
                        "Disable Group"
                    } else {
                        "Enable Group"
                    },
                )
            };
            let id_edit = ctx_group_id.clone();
            let id_rename = ctx_group_id.clone();
            let id_en = ctx_group_id.clone();
            let id_mv_l = ctx_group_id.clone();
            let id_mv_r = ctx_group_id.clone();
            let id_mv_u = ctx_group_id.clone();
            let id_mv_d = ctx_group_id.clone();
            let id_ungroup = ctx_group_id;
            let mut group_menu =
                ContextMenuFrame::new("group-context-menu", mx, my).width_px(menu_width);
            if ch > 0.0 {
                group_menu = group_menu.max_height_px((ch - 8.0).max(80.0));
            }
            canvas_area = canvas_area.child(
                group_menu
                    .child(
                        pill_button_menu_item("ctx-group-edit", "Edit Group")
                            .debug_selector(|| "ctx-group-edit".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_graph_group_on_left_click(&id_edit);
                                this.close_graph_context_menu();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item("ctx-group-rename", "Rename Group")
                            .debug_selector(|| "ctx-group-rename".to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_graph_context_menu();
                                this.begin_group_rename(&id_rename, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item("ctx-group-move-left", "Move Left")
                            .debug_selector(|| "ctx-group-move-left".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = this.nudge_group_position_with_undo(&id_mv_l, -20.0, 0.0);
                                this.close_graph_context_menu();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item("ctx-group-move-right", "Move Right")
                            .debug_selector(|| "ctx-group-move-right".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = this.nudge_group_position_with_undo(&id_mv_r, 20.0, 0.0);
                                this.close_graph_context_menu();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item("ctx-group-move-up", "Move Up")
                            .debug_selector(|| "ctx-group-move-up".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = this.nudge_group_position_with_undo(&id_mv_u, 0.0, -20.0);
                                this.close_graph_context_menu();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item("ctx-group-move-down", "Move Down")
                            .debug_selector(|| "ctx-group-move-down".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = this.nudge_group_position_with_undo(&id_mv_d, 0.0, 20.0);
                                this.close_graph_context_menu();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item(toggle_id, toggle_label)
                            .debug_selector(move || toggle_id.to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if bypass_only {
                                    this.toggle_series_group_bypass_with_undo(&id_en);
                                } else {
                                    this.set_node_group_enabled_with_undo(&id_en, !cur_enabled);
                                }
                                this.close_graph_context_menu();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_danger("ctx-group-ungroup", "Ungroup")
                            .debug_selector(|| "ctx-group-ungroup".to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ungroup_node_group_with_undo(&id_ungroup);
                                this.close_graph_context_menu();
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
    }

    /// Renders the categorized `+ Add Node` palette popover menu (root ADR 0201).
    pub(crate) fn render_add_node_palette_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut frame = AddNodePaletteMenuFrame::new("add-node-palette-menu", x, y);
        for category in NodePaletteCategory::ALL {
            frame = frame.category_header(category.label());
            for &kind in category.node_kinds() {
                let item_id = add_node_item_id(kind);
                frame = frame.child(
                    pill_button_menu_item(item_id, kind.display_name())
                        .debug_selector(move || item_id.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.add_intermediate_node(kind);
                            this.close_all_context_menus();
                            cx.notify();
                        })),
                );
            }
            if category.includes_empty_group() {
                frame = frame.child(
                    pill_button_menu_item(ADD_NODE_GROUP_ITEM_ID, "Group")
                        .debug_selector(|| ADD_NODE_GROUP_ITEM_ID.to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_empty_group();
                            this.close_all_context_menus();
                            cx.notify();
                        })),
                );
            }
        }
        frame
    }

    /// Renders the `Chain ▾` overflow menu for the node editor toolbar (root ADR 0201).
    pub(crate) fn render_node_editor_chain_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        OverflowMenuFrame::new("node-editor-chain-menu", x, y)
            .child(
                pill_button_menu_item("chain-export-open", "Export Chain")
                    .debug_selector(|| "chain-export-open".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_all_context_menus();
                        this.open_chain_export_modal();
                        cx.notify();
                    })),
            )
            .child(
                pill_button_menu_item("chain-import-open", "Import Chain")
                    .debug_selector(|| "chain-import-open".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_all_context_menus();
                        this.open_chain_import_modal();
                        cx.notify();
                    })),
            )
    }

    /// Renders the `View ▾` overflow menu for the node editor toolbar (root ADR 0200, ADR 0201).
    pub(crate) fn render_node_editor_view_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        OverflowMenuFrame::new("node-editor-view-menu", x, y)
            .min_width_px(260.0)
            .child(
                pill_button_menu_item("auto-align", "Auto Align")
                    .debug_selector(|| "auto-align".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.auto_align_graph();
                        this.close_all_context_menus();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .px_1()
                    .pt_1()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Canvas Pan"),
            )
            .child(
                div().flex().flex_wrap().items_center().gap_1().children(
                    [
                        ("ne-pan-left", "Left", -64.0_f32, 0.0_f32, false),
                        ("ne-pan-up", "Up", 0.0_f32, -64.0_f32, false),
                        ("ne-pan-down", "Down", 0.0_f32, 64.0_f32, false),
                        ("ne-pan-right", "Right", 64.0_f32, 0.0_f32, false),
                        ("ne-pan-reset", "Reset", 0.0_f32, 0.0_f32, true),
                    ]
                    .into_iter()
                    .map(|(id, label, dx, dy, reset)| {
                        pill_button_menu_item(id, label)
                            .debug_selector(move || id.to_string())
                            .aria_label(format!("Pan Canvas {label}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pan_graph_step(dx, dy, reset);
                                cx.notify();
                            }))
                    }),
                ),
            )
            .child(self.render_pane_split_menu_section(cx))
    }
}
