//! `inspector` `impl VoxidApp` methods for the node editor (root ADR 0178).

use super::*;

impl crate::app::VoxidApp {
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
        let member_group_id = graph
            .node_groups
            .iter()
            .find(|g| g.node_ids.iter().any(|id| id == &node.id))
            .map(|g| g.id.clone());
        let compatible_groups: Vec<(String, String, bool)> = graph
            .node_groups
            .iter()
            .filter(|g| Some(&g.id) != member_group_id.as_ref())
            .filter(|g| {
                matches!(
                    evaluate_group_drop_compatibility_with_groups(
                        graph,
                        g,
                        &node,
                        &self.desired_config.groups,
                    ),
                    DropTargetEvaluation::Compatible(_)
                )
            })
            .map(|g| (g.id.clone(), g.name.clone(), member_group_id.is_some()))
            .collect();
        let node_id_for_pos = node.id.clone();
        let node_id_for_grp = node.id.clone();
        let pos_row = div().flex().flex_wrap().items_center().gap_1().children(
            [
                ("insp-node-move-left", "Left", -20.0_f32, 0.0_f32),
                ("insp-node-move-right", "Right", 20.0_f32, 0.0_f32),
                ("insp-node-move-up", "Up", 0.0_f32, -20.0_f32),
                ("insp-node-move-down", "Down", 0.0_f32, 20.0_f32),
            ]
            .into_iter()
            .map(|(id, label, dx, dy)| {
                let nid_mv = node_id_for_pos.clone();
                small_toggle(id, label, false)
                    .debug_selector(move || id.to_string())
                    .aria_label(format!("Move Node {label}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.nudge_node_position_with_undo(&nid_mv, dx, dy);
                        cx.notify();
                    }))
            }),
        );
        let group_buttons: Vec<_> = compatible_groups
            .into_iter()
            .map(|(gid, gname, moving)| {
                let nid_g = node_id_for_grp.clone();
                let btn_id = format!("insp-node-add-to-group-{gid}");
                let dbg = btn_id.clone();
                let label = if moving {
                    format!("Move to Group: {gname}")
                } else {
                    format!("Add to Group: {gname}")
                };
                small_toggle(btn_id, label, false)
                    .debug_selector(move || dbg.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.add_node_to_group_with_undo(&gid, &nid_g);
                        cx.notify();
                    }))
            })
            .collect();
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
                .bottom(px(12.0))
                .w(px(268.0))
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
                            crate::app::with_truncated_tooltip(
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
                                .child(crate::app::with_abbreviated_tooltip(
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
                                    d.child(crate::app::with_abbreviated_tooltip(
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
                                        "Close Inspector",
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
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child("Position / Group"),
                                )
                                .child(pos_row)
                                .when(!group_buttons.is_empty(), |col| {
                                    col.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .children(group_buttons),
                                    )
                                }),
                        )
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

    /// Renders the single canonical floating inspector panel for a selected graph edge
    /// (root ADR 0201).
    pub(crate) fn render_inline_graph_edge_panel(
        &self,
        from: &GraphPortRef,
        to: &GraphPortRef,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("inline-graph-param-panel")
            .debug_selector(|| "inline-graph-param-panel".to_string())
            .absolute()
            .top(px(12.0))
            .right(px(12.0))
            .w(px(268.0))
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
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Edge"),
                    )
                    .child(
                        small_icon_toggle(
                            "inline-graph-param-close",
                            render_close_icon(TEXT_MUTED),
                            "Close Inspector",
                            false,
                        )
                        .debug_selector(|| "inline-graph-param-close".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.graph_selection = None;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                        "{}.{} -> {}.{}",
                        from.node_id, from.port, to.node_id, to.port
                    )))
                    .child(
                        pill_button("inline-insp-del-edge", "Disconnect Edge", false)
                            .debug_selector(|| "inline-insp-del-edge".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.delete_selected_graph_target();
                                cx.notify();
                            })),
                    ),
            )
    }

    /// Renders the single canonical floating inspector panel for a selected node group
    /// (root ADR 0201).
    pub(crate) fn render_inline_graph_group_panel(
        &self,
        group_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let graph = self
            .bridge
            .as_ref()
            .and_then(|b| b.config().graph.as_ref())?;
        let group = graph.node_groups.iter().find(|g| g.id == group_id)?.clone();
        let gid_en = group.id.clone();
        let gid_rename = group.id.clone();
        let gid_ungroup = group.id.clone();
        let enabled = group.enabled;
        let member_count = group.node_ids.len();

        Some(
            div()
                .id("inline-graph-param-panel")
                .debug_selector(|| "inline-graph-param-panel".to_string())
                .absolute()
                .top(px(12.0))
                .right(px(12.0))
                .w(px(268.0))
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
                        .child(
                            div()
                                .id("inline-group-title")
                                .flex_1()
                                .min_w(px(0.0))
                                .text_xs()
                                .text_color(rgb(TEXT_PRIMARY))
                                .truncate()
                                .child(format!("Group: {}", group.name)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(on_off_toggle("inline-group-en", enabled).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.set_node_group_enabled_with_undo(&gid_en, !enabled);
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    small_icon_toggle(
                                        "inline-graph-param-close",
                                        render_close_icon(TEXT_MUTED),
                                        "Close Inspector",
                                        false,
                                    )
                                    .debug_selector(|| "inline-graph-param-close".to_string())
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.selected_graph_group = None;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
                .child(
                    div()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!("{member_count} member node(s)")),
                        )
                        .child(
                            div().flex().flex_wrap().items_center().gap_1().children(
                                [
                                    ("insp-group-move-left", "Left", -20.0_f32, 0.0_f32),
                                    ("insp-group-move-right", "Right", 20.0_f32, 0.0_f32),
                                    ("insp-group-move-up", "Up", 0.0_f32, -20.0_f32),
                                    ("insp-group-move-down", "Down", 0.0_f32, 20.0_f32),
                                ]
                                .into_iter()
                                .map(|(id, label, dx, dy)| {
                                    let gid_mv = group.id.clone();
                                    small_toggle(id, label, false)
                                        .debug_selector(move || id.to_string())
                                        .aria_label(format!("Move Group {label}"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let _ = this
                                                .nudge_group_position_with_undo(&gid_mv, dx, dy);
                                            cx.notify();
                                        }))
                                }),
                            ),
                        )
                        .child(
                            pill_button("inline-group-rename", "Rename Group", false)
                                .debug_selector(|| "inline-group-rename".to_string())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.begin_group_rename(&gid_rename, window, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill_button_danger("inline-group-ungroup", "Ungroup")
                                .debug_selector(|| "inline-group-ungroup".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.ungroup_node_group_with_undo(&gid_ungroup);
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    pub(super) fn render_node_params_controls(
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

    pub(super) fn render_voice_isolation_controls(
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

    pub(super) fn render_voice_profile_controls(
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
                    row_el = row_el.child(crate::app::with_abbreviated_tooltip(
                        pill_button(full_id.clone(), label, active)
                            .flex_1()
                            .min_w(px(WCAG_TARGET_MIN_PX))
                            .min_h(px(WCAG_TARGET_MIN_PX))
                            .py(px(2.0))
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
                    row_el = row_el.child(crate::app::with_abbreviated_tooltip(
                        pill_button(full_id.clone(), "Mic 0°", yaw_deg.abs() < 0.5)
                            .flex_1()
                            .min_w(px(WCAG_TARGET_MIN_PX))
                            .min_h(px(WCAG_TARGET_MIN_PX))
                            .py(px(2.0))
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

    pub(super) fn apply_binaural_pad_drag(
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

    pub(super) fn apply_binaural_elev_drag(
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

    pub(super) fn finish_binaural_drag(&mut self) {
        self.binaural_dragging_node = None;
        self.binaural_elev_dragging_node = None;
        let _ = self.finish_config_drag();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_dsp_param_row(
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
    pub(super) fn render_dsp_param_row_with_prefix(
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
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(display.clone()),
                    )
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
            .child({
                let weak_inc = cx.entity().downgrade();
                let nid_inc = node_id.to_string();
                let weak_dec = cx.entity().downgrade();
                let nid_dec = node_id.to_string();
                let slider_el = div()
                    .id(SharedString::from(slider_id.clone()))
                    .debug_selector(move || dbg_s.clone())
                    .role(gpui::Role::Slider)
                    .accessibility_id(SharedString::from(slider_id))
                    .aria_label(display)
                    .aria_numeric_value(value)
                    .aria_min_numeric_value(min)
                    .aria_max_numeric_value(max)
                    .aria_numeric_value_step(step)
                    .on_a11y_action(gpui::AccessibleAction::Increment, move |_, _, cx| {
                        if let Some(app) = weak_inc.upgrade() {
                            app.update(cx, |this, cx| {
                                let next = clamp_dsp_node_param(kind, key, value + step);
                                this.set_graph_node_param_with_undo(
                                    &nid_inc,
                                    key,
                                    toml::Value::Float(next),
                                );
                                cx.notify();
                            });
                        }
                    })
                    .on_a11y_action(gpui::AccessibleAction::Decrement, move |_, _, cx| {
                        if let Some(app) = weak_dec.upgrade() {
                            app.update(cx, |this, cx| {
                                let next = clamp_dsp_node_param(kind, key, value - step);
                                this.set_graph_node_param_with_undo(
                                    &nid_dec,
                                    key,
                                    toml::Value::Float(next),
                                );
                                cx.notify();
                            });
                        }
                    });
                crate::ui::apply_focus_ring(slider_el, true, true)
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
                    )
            })
    }
}
