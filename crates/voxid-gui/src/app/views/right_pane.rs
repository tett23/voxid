//! `views/right_pane` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;

/// Computes icon and label for the right-pane toggle button in the top bar (ADR 0048, ADR 0075).
#[must_use]
pub const fn right_pane_toggle_presentation(collapsed: bool) -> (IconKind, &'static str) {
    if collapsed {
        (IconKind::ChevronRight, "Show Voice")
    } else {
        (IconKind::ChevronLeft, "Hide Voice")
    }
}

/// Resolves the active `VoiceConversion` node in `graph` for the right-pane panel.
///
/// Prefers `graph_selection` when it points to an existing `VoiceConversion` node;
/// otherwise returns the first `VoiceConversion` node in `pipeline_order` (falling
/// back to `graph.nodes` order). Returns `None` when no `VoiceConversion` node exists.
#[must_use]
pub fn resolve_active_voice_conversion_node<'a>(
    graph: &'a voxid::config::AudioGraphConfig,
    graph_selection: Option<&GraphSelectionTarget>,
    pipeline_order: &[String],
) -> Option<&'a voxid::config::GraphNodeConfig> {
    if let Some(GraphSelectionTarget::GraphNode(selected_id)) = graph_selection
        && let Some(node) = graph
            .nodes
            .iter()
            .find(|n| n.id == *selected_id && n.kind == GraphNodeKind::VoiceConversion)
    {
        return Some(node);
    }

    for stage_id in pipeline_order {
        if let Some(node) = graph
            .nodes
            .iter()
            .find(|n| n.id == *stage_id && n.kind == GraphNodeKind::VoiceConversion)
        {
            return Some(node);
        }
    }

    graph
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::VoiceConversion)
}

/// Fixed width of the expanded right pane in the three-pane layout (root ADR 0222 cached region style).
pub(in crate::app) const RIGHT_PANE_WIDTH_PX: f32 = 280.0;

impl VoxidApp {
    pub(in crate::app) fn render_right_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = plan_shell_reflow_layout(
            self.layout.last_viewport_size().0,
            self.layout.last_viewport_size().1,
        )
        .mode
            == ReflowMode::SinglePane;
        if !narrow && self.state.right_pane_collapsed {
            return div().id("right-pane-collapsed").w(px(0.0)).h_full();
        }
        let (profiles, active_profile_id) = match &self.bridge {
            Some(b) => (
                b.profiles().to_vec(),
                b.active_profile_id().map(ToString::to_string),
            ),
            None => (Vec::new(), None),
        };
        let mut presets_row = div()
            .id("right-pane-profile-presets")
            .debug_selector(|| "right-pane-profile-presets".to_string())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1();
        for &preset in BUILT_IN_VOICE_PRESETS {
            let preset_id = preset.id();
            let exists = profiles.iter().any(|p| p.id == preset_id);
            let is_active = active_profile_id.as_deref() == Some(preset_id);
            let btn_id = format!("prof-preset-{preset_id}");
            let dbg_id = btn_id.clone();
            let preset_btn = if exists {
                small_toggle(btn_id, preset.display_name(), is_active)
            } else {
                small_toggle_with_icon(
                    btn_id,
                    render_svg_icon(IconKind::Plus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                    preset.display_name(),
                    false,
                )
            };
            presets_row =
                presets_row.child(preset_btn.debug_selector(move || dbg_id.clone()).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(b) = &mut this.bridge {
                            if exists {
                                let _ = b.switch_profile(preset_id);
                            } else {
                                let _ = b.activate_preset_profile(preset);
                            }
                            this.sync_desired_from_bridge();
                            this.refresh_group_sync_conflicts_on_load();
                        }
                        cx.notify();
                    }),
                ));
        }

        let mut profiles_list = div().flex().flex_col().gap_1();
        if profiles.is_empty() {
            profiles_list = profiles_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("No voice profiles yet. Click + New to create one."),
            );
        } else {
            for prof in profiles {
                let is_active = active_profile_id.as_deref() == Some(prof.id.as_str());
                let is_renaming = self
                    .profile_rename
                    .as_ref()
                    .is_some_and(|(rid, _, _)| rid == &prof.id);
                let pid_sel = prof.id.clone();
                let pid_ren = prof.id.clone();
                let pname_ren = prof.name.clone();
                let pname_dbl = prof.name.clone();
                let pid_del = prof.id.clone();

                if is_renaming && let Some((_, buf, focus_handle)) = &self.profile_rename {
                    profiles_list = profiles_list.child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(ACCENT_BLUE))
                            .bg(rgb(BG_CARD))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                apply_control_height(div(), 1.0)
                                    .id(SharedString::from(format!("prof-ren-input-{}", prof.id)))
                                    .debug_selector({
                                        let dbg = format!("prof-ren-input-{}", prof.id);
                                        move || dbg.clone()
                                    })
                                    .px_2()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .rounded_sm()
                                    .bg(rgb(BG_TRACK))
                                    .border_1()
                                    .border_color(rgb(ACCENT_BLUE))
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .track_focus(focus_handle)
                                    .on_key_down(cx.listener(
                                        |this, event: &KeyDownEvent, _, cx| {
                                            this.handle_profile_rename_key_down(event, cx);
                                        },
                                    ))
                                    .child(format!("{buf}|")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            format!("prof-ren-save-{}", prof.id),
                                            "Save",
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.commit_profile_rename();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            format!("prof-ren-cancel-{}", prof.id),
                                            "Cancel",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.profile_rename = None;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    );
                } else {
                    profiles_list = profiles_list.child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(if is_active {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .bg(rgb(if is_active { 0x1c283d } else { BG_CARD }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child({
                                let prof_row_id = format!("prof-row-{}", prof.id);
                                let prof_name_tooltip = prof.name.clone();
                                with_truncated_tooltip(
                                    div()
                                        .id(SharedString::from(prof_row_id.clone()))
                                        .debug_selector({
                                            let dbg_id = prof_row_id.clone();
                                            move || dbg_id.clone()
                                        })
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .cursor_pointer()
                                        .text_xs()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if event.click_count() >= 2 {
                                                    this.begin_profile_rename(
                                                        pid_sel.clone(),
                                                        pname_dbl.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                } else if let Some(b) = &mut this.bridge {
                                                    let _ = b.switch_profile(&pid_sel);
                                                    this.sync_desired_from_bridge();
                                                    this.refresh_group_sync_conflicts_on_load();
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(div().truncate().child(prof.name)),
                                    prof_row_id,
                                    prof_name_tooltip,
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
                                    .child(
                                        small_toggle(
                                            format!("prof-ren-{}", prof.id),
                                            "Rename",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.begin_profile_rename(
                                                    pid_ren.clone(),
                                                    pname_ren.clone(),
                                                    window,
                                                    cx,
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .when(!is_active, |d| {
                                        let del_id = format!("prof-del-{}", prof.id);
                                        let dbg_del = del_id.clone();
                                        d.child(with_abbreviated_tooltip(
                                            small_toggle(del_id.clone(), "Del", false)
                                                .debug_selector(move || dbg_del.clone())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(b) = &mut this.bridge {
                                                        let _ = b.delete_profile(&pid_del);
                                                    }
                                                    cx.notify();
                                                })),
                                            del_id,
                                            "Del",
                                            cx,
                                        ))
                                    }),
                            ),
                    );
                }
            }
        }

        let active_vc_node = self.active_voice_conversion_node();
        let node_editor_visible = matches!(
            self.state.center_pane_mode,
            CenterPaneMode::NodeEditor | CenterPaneMode::Split
        );
        let vc_selected_in_node_editor = node_editor_visible
            && active_vc_node.as_ref().is_some_and(|vc| {
                matches!(
                    self.state.graph_selection.as_ref(),
                    Some(GraphSelectionTarget::GraphNode(sel_id)) if sel_id == &vc.id
                )
            });
        let vc_section = div()
            .id("right-pane-vc")
            .debug_selector(|| "right-pane-vc".to_string())
            .pt_2()
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .debug_selector(|| "right-pane-vc-header".to_string())
                            .text_sm()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("Voice Conversion"),
                    )
                    .when_some(active_vc_node.as_ref(), |hdr, node| {
                        let label = node.label.clone().unwrap_or_else(|| node.id.clone());
                        hdr.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(label))
                    }),
            )
            .child(match active_vc_node {
                Some(_) if vc_selected_in_node_editor => div()
                    .id("right-pane-vc-editing-hint")
                    .debug_selector(|| "right-pane-vc-editing-hint".to_string())
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Editing in Node Inspector.")
                    .into_any_element(),
                Some(vc_node) => self
                    .render_voice_conversion_controls(&vc_node, "right-pane-", "Calibrate 3s", cx)
                    .into_any_element(),
                None => div()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .bg(rgb(BG_CARD))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("No Voice Conversion node in graph."),
                    )
                    .child(
                        pill_button_with_icon(
                            "vc-add-btn",
                            render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Add Voice Conversion",
                            false,
                        )
                        .debug_selector(|| "vc-add-btn".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_intermediate_node(GraphNodeKind::VoiceConversion);
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            });

        let mut pane = div()
            .id("right-pane-scroll")
            .debug_selector(|| "right-pane-scroll".to_string())
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(BG_PANEL))
            .p_3()
            .flex()
            .flex_col()
            .gap_2();
        if narrow {
            pane = pane.w_full().min_w(px(0.0));
        } else {
            pane = pane
                .w(px(RIGHT_PANE_WIDTH_PX))
                .flex_shrink_0()
                .border_l_1()
                .border_color(rgb(BORDER_SUBTLE));
        }
        pane.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .debug_selector(|| "right-pane-profiles-header".to_string())
                        .text_sm()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Voice Profiles"),
                )
                .child(
                    small_toggle_with_icon(
                        "prof-add-btn",
                        render_svg_icon(IconKind::Plus, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                        "New",
                        false,
                    )
                    .debug_selector(|| "prof-add-btn".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.create_next_voice_profile();
                        cx.notify();
                    })),
                ),
        )
        .child(presets_row)
        .child(profiles_list)
        .child(vc_section)
    }
}
