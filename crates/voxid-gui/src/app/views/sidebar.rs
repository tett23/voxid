//! `views/sidebar` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;
use crate::monitor_output::{MonitorOutputLabel, monitor_output_label};
use crate::ui::tokens::FONT_SIZE_MD_PX;
use crate::ui::{ButtonVariant, button_with_content};

/// Minimum height reserved for the left sidebar scrollable list above the inspector (ADR 0084).
pub const SIDEBAR_LIST_MIN_HEIGHT_PX: f32 = 120.0;

pub(in crate::app) struct DragAssetGhost {
    pub(in crate::app) label: String,
    pub(in crate::app) category: AudioAssetCategory,
}

impl Render for DragAssetGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(BG_DROP_GREEN))
            .border_1()
            .border_color(rgb(ACCENT_GREEN))
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(rgb(TEXT_PRIMARY))
            .child(self.category.display_name())
            .child(self.label.clone())
    }
}

/// サイドバーのドロップ先種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarDropTarget {
    Group(GroupId),
    Unassigned,
}

/// インスペクタでのインライン名前編集状態。
#[derive(Debug, Clone)]
pub struct InlineRenameState {
    pub target: SelectionTarget,
    pub buffer: String,
    pub focus_handle: gpui::FocusHandle,
}

impl InlineRenameState {
    /// Returns the trimmed buffer when non-empty, or `None` if empty/whitespace.
    pub fn trimmed_name(&self) -> Option<&str> {
        let trimmed = self.buffer.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    pub fn push_str(&mut self, text: &str) {
        self.buffer.push_str(text);
    }

    pub fn pop_char(&mut self) {
        self.buffer.pop();
    }
}

/// Inline rename state for a Conversion Pipeline stage card (ADR 0045).
#[derive(Debug, Clone)]
pub struct StageRenameState {
    pub node_id: String,
    pub buffer: String,
    pub focus_handle: gpui::FocusHandle,
}

pub(in crate::app) struct DragChannelGhost {
    label: String,
}

impl Render for DragChannelGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(BG_ROW_SELECTED))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .text_xs()
            .text_color(rgb(TEXT_PRIMARY))
            .child(self.label.clone())
    }
}

/// サイドバーで開くソース・出力・モニター選択ピッカー種別 (ADR 0013)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    InputSource,
    OutputTarget,
    MonitorDevice,
}

/// Fixed width of the left sidebar in the three-pane layout (root ADR 0222 cached region style).
pub(in crate::app) const SIDEBAR_WIDTH_PX: f32 = 330.0;

impl VoxidApp {
    pub(in crate::app) fn render_sidebar_group_box(
        &self,
        group: &IoGroup,
        channels: &[ChannelMixerState],
        filtered_ids: &[ChannelId],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let gid = group.id;
        let group_dir = group.direction;
        let is_selected = self.state.selected_target == Some(SelectionTarget::Group(gid));
        let is_renaming = self.is_renaming_inline(SelectionTarget::Group(gid));
        let mut group_box = div()
            .id(SharedString::from(format!("group-drop-{}", gid.0)))
            .debug_selector(move || format!("group-drop-{}", gid.0))
            .flex()
            .flex_col()
            .gap_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BG_PANEL))
            .drag_over::<DraggedChannel>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_BLUE)).bg(rgb(BG_DROP_BLUE))
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedChannel, _, cx| {
                if this
                    .state
                    .channel(dragged.channel_id)
                    .is_some_and(|c| c.direction == group_dir)
                {
                    this.assign_channel_group(dragged.channel_id, Some(gid));
                } else {
                    this.last_error =
                        Some("channel direction does not match target group".to_string());
                }
                cx.notify();
            }));
        group_box = group_box.child(
            div()
                .id(SharedString::from(format!("group-row-{}", gid.0)))
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(if is_selected {
                    BG_ROW_SELECTED
                } else {
                    BG_CARD
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_target(SelectionTarget::Group(gid));
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(is_renaming, |header| header.flex_1().min_w_0())
                        .child(
                            small_icon_toggle(
                                format!("grp-collapse-{}", gid.0),
                                render_chevron_icon(
                                    group.collapsed,
                                    if !group.collapsed {
                                        0xffffff
                                    } else {
                                        TEXT_MUTED
                                    },
                                ),
                                if group.collapsed {
                                    "Expand Group"
                                } else {
                                    "Collapse Group"
                                },
                                !group.collapsed,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.state.toggle_group_collapsed(gid);
                                    if let Some(collapsed) = this
                                        .state
                                        .groups
                                        .iter()
                                        .find(|g| g.id == gid)
                                        .map(|g| g.collapsed)
                                        && let Some(bridge) = &mut this.bridge
                                    {
                                        if let Err(err) = bridge.set_group_collapsed(gid, collapsed)
                                        {
                                            this.last_error = Some(err.to_string());
                                        }
                                        this.sync_desired_from_bridge();
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            if let Some(rename) = self
                                .inline_rename
                                .as_ref()
                                .filter(|r| r.target == SelectionTarget::Group(gid))
                            {
                                self.render_inline_rename_row_with_prefix("sb", rename, cx)
                                    .into_any_element()
                            } else {
                                let grp_name_id = format!("grp-name-{}", gid.0);
                                with_truncated_tooltip(
                                    div()
                                        .id(SharedString::from(grp_name_id.clone()))
                                        .debug_selector(move || format!("grp-name-{}", gid.0))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_xs()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if event.click_count() >= 2 {
                                                    this.begin_inline_rename(
                                                        SelectionTarget::Group(gid),
                                                        window,
                                                        cx,
                                                    );
                                                } else {
                                                    this.select_target(SelectionTarget::Group(gid));
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(div().truncate().child(group.name.clone())),
                                    grp_name_id,
                                    group.name.clone(),
                                    12.0,
                                    Rc::clone(&self.tooltip_text_bounds_map),
                                    cx,
                                )
                                .into_any_element()
                            },
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        // Leaves the width to the name field, Save, and Cancel.
                        .when(is_renaming, |controls| controls.hidden())
                        .child(with_abbreviated_tooltip(
                            on_off_toggle(format!("grp-en-{}", gid.0), group.enabled).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let cur = this.state.group(gid).is_some_and(|g| g.enabled);
                                    this.apply_group_enabled(gid, !cur);
                                    cx.notify();
                                }),
                            ),
                            format!("grp-en-{}", gid.0),
                            on_off_toggle_label(group.enabled),
                            cx,
                        ))
                        .child(match group_dir {
                            IoDirection::Input => with_abbreviated_tooltip(
                                small_toggle(format!("grp-solo-{}", gid.0), "S", group.solo)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let cur = this.state.group(gid).is_some_and(|g| g.solo);
                                        this.apply_group_solo(gid, !cur);
                                        cx.notify();
                                    })),
                                format!("grp-solo-{}", gid.0),
                                "S",
                                cx,
                            ),
                            IoDirection::Output => with_abbreviated_tooltip(
                                small_toggle(format!("grp-mon-{}", gid.0), "MON", group.monitor)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let cur = this.state.group(gid).is_some_and(|g| g.monitor);
                                        this.apply_group_monitor(gid, !cur);
                                        cx.notify();
                                    })),
                                format!("grp-mon-{}", gid.0),
                                "MON",
                                cx,
                            ),
                        })
                        .child(with_abbreviated_tooltip(
                            small_icon_toggle(
                                format!("grp-del-{}", gid.0),
                                render_close_icon(TEXT_MUTED),
                                "Delete Group",
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.request_delete_group_consent(gid);
                                    cx.notify();
                                },
                            )),
                            format!("grp-del-{}", gid.0),
                            "Del",
                            cx,
                        )),
                ),
        );

        if !group.collapsed {
            for ch in channels
                .iter()
                .filter(|c| c.group_id == Some(gid) && filtered_ids.contains(&c.id))
            {
                group_box = group_box.child(self.render_channel_row(ch, true, cx));
            }
        }
        group_box.into_any_element()
    }

    pub(in crate::app) fn render_sidebar_channel_section(
        &self,
        direction: IoDirection,
        groups: &[IoGroup],
        channels: &[ChannelMixerState],
        filtered_ids: &[ChannelId],
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let (top_zone_id, unassigned_zone_id, mismatch_err, unassigned_placeholder) =
            match direction {
                IoDirection::Input => (
                    "input-top-drop-zone",
                    "unassigned-drop-zone",
                    "cannot drop output channel into input drop zone",
                    "Drop input here to unassign",
                ),
                IoDirection::Output => (
                    "output-top-drop-zone",
                    "output-unassigned-drop-zone",
                    "cannot drop input channel into output drop zone",
                    "Drop output here to unassign",
                ),
            };

        let mut elements: Vec<gpui::AnyElement> = Vec::new();

        // Dedicated top drop zone for moving any channel in this direction to display index 0 (and unassigning).
        elements.push(
            div()
                .id(top_zone_id)
                .debug_selector(move || top_zone_id.to_string())
                .min_h(px(WCAG_TARGET_MIN_PX))
                .px_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BG_PANEL))
                .flex()
                .items_center()
                .drag_over::<DraggedChannel>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_BLUE)).bg(rgb(BG_DROP_BLUE))
                })
                .on_drop(cx.listener(move |this, dragged: &DraggedChannel, _, cx| {
                    if this
                        .state
                        .channel(dragged.channel_id)
                        .is_some_and(|c| c.direction == direction)
                    {
                        this.reorder_channel(dragged.channel_id, ReorderPlacement::Top, Some(None));
                    } else {
                        this.last_error = Some(mismatch_err.to_string());
                    }
                    cx.notify();
                }))
                .into_any_element(),
        );

        // Render channels in `channels` (`effective_input_order` / `effective_output_order`) order:
        // ungrouped channels appearing before the last grouped channel are placed inline above
        // the groups; each group box is rendered once when its first member appears;
        // remaining/empty groups are rendered before the unassigned drop zone.
        let dir_groups: Vec<&IoGroup> =
            groups.iter().filter(|g| g.direction == direction).collect();
        let dir_channels: Vec<&ChannelMixerState> = channels
            .iter()
            .filter(|c| c.direction == direction)
            .collect();
        let last_grouped_pos = dir_channels.iter().rposition(|c| {
            c.group_id
                .is_some_and(|gid| dir_groups.iter().any(|g| g.id == gid))
        });
        let mut rendered_groups: std::collections::HashSet<GroupId> =
            std::collections::HashSet::with_capacity(dir_groups.len());
        let mut bottom_ungrouped: Vec<&ChannelMixerState> = Vec::new();

        for (pos, ch) in dir_channels.iter().enumerate() {
            if let Some(gid) = ch.group_id {
                if !rendered_groups.contains(&gid)
                    && let Some(group) = dir_groups.iter().find(|g| g.id == gid)
                {
                    rendered_groups.insert(gid);
                    elements.push(self.render_sidebar_group_box(group, channels, filtered_ids, cx));
                }
            } else if filtered_ids.contains(&ch.id) {
                if last_grouped_pos.is_some_and(|last| pos < last) {
                    elements.push(self.render_channel_row(ch, false, cx).into_any_element());
                } else {
                    bottom_ungrouped.push(ch);
                }
            }
        }

        for group in &dir_groups {
            if !rendered_groups.contains(&group.id) {
                rendered_groups.insert(group.id);
                elements.push(self.render_sidebar_group_box(group, channels, filtered_ids, cx));
            }
        }

        // Bottom ungrouped drop zone (unassigns from group and moves to bottom).
        let mut unassigned_zone = div()
            .id(unassigned_zone_id)
            .debug_selector(move || unassigned_zone_id.to_string())
            .flex()
            .flex_col()
            .gap_1()
            .min_h(px(26.0))
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BG_PANEL))
            .drag_over::<DraggedChannel>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_BLUE)).bg(rgb(BG_DROP_BLUE))
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedChannel, _, cx| {
                if this
                    .state
                    .channel(dragged.channel_id)
                    .is_some_and(|c| c.direction == direction)
                {
                    this.reorder_channel(dragged.channel_id, ReorderPlacement::Bottom, Some(None));
                } else {
                    this.last_error = Some(mismatch_err.to_string());
                }
                cx.notify();
            }));
        if bottom_ungrouped.is_empty() && !dir_groups.is_empty() {
            unassigned_zone = unassigned_zone.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(unassigned_placeholder),
            );
        } else {
            for ch in bottom_ungrouped {
                unassigned_zone = unassigned_zone.child(self.render_channel_row(ch, false, cx));
            }
        }
        elements.push(unassigned_zone.into_any_element());
        elements
    }

    pub(in crate::app) fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_sidebar_for_reflow(false, cx)
    }

    pub(in crate::app) fn render_sidebar_for_reflow(
        &mut self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_devices_tab = self.layout.sidebar_tab() == SidebarTab::Devices;
        let enabled_only = self.state.sidebar_filter.enabled_only;
        let query = if is_devices_tab {
            self.state.sidebar_filter.query.clone()
        } else {
            String::new()
        };

        let tab_bar = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                pill_button(
                    "sidebar-tab-devices",
                    "Devices",
                    self.layout.sidebar_tab() == SidebarTab::Devices,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.layout.select_sidebar_tab(SidebarTab::Devices);
                    this.persist_ui_layout();
                    cx.notify();
                })),
            )
            .child(
                pill_button(
                    "sidebar-tab-assets",
                    "Assets",
                    self.layout.sidebar_tab() == SidebarTab::Assets,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.layout.select_sidebar_tab(SidebarTab::Assets);
                    this.start_asset_scan();
                    this.persist_ui_layout();
                    cx.notify();
                })),
            );

        let (header, scroll_content) = if is_devices_tab {
            let filtered_ids: Vec<ChannelId> = self
                .state
                .filtered_channels()
                .iter()
                .map(|c| c.id)
                .collect();
            let groups = self.state.groups.clone();
            let channels = self.state.channels.clone();
            let monitor_label = monitor_output_label(&self.desired_config, self.latest_catalog());

            self.channel_row_bounds.borrow_mut().clear();
            let mut list = div().flex().flex_col().gap_1().p_2();
            if !self.driver.preflight().warnings.is_empty()
                || self.driver.status_message().is_some()
            {
                list = list.child(self.render_preflight_banner(cx));
            }
            if let Some(picker) = self.ui.picker_kind() {
                list = list.child(self.render_picker_panel(picker, cx));
            }
            let sidebar_empty = self.state.sidebar_empty_state();
            match sidebar_empty {
                SidebarEmptyState::NoDevicesConfigured => {
                    list = list.child(
                        empty_state_card(
                            "No devices configured",
                            "Add an input source or output target to start routing audio.",
                        )
                        .child(self.render_io_picker_buttons("sidebar-empty", cx)),
                    );
                }
                SidebarEmptyState::NoFilterMatches {
                    has_query,
                    enabled_only,
                } => {
                    let desc = match (has_query, enabled_only) {
                        (true, true) => "No enabled devices match the current search query.",
                        (true, false) => "No devices match the current search query.",
                        (false, true) => {
                            "No enabled devices found. Disable 'Enabled Only' or enable a device."
                        }
                        (false, false) => "No devices match the current filter.",
                    };
                    list = list.child(empty_state_card("No matching devices", desc).child(
                        pill_button("sidebar-clear-filter", "Clear Filter", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.state.clear_sidebar_filter();
                                cx.notify();
                            }),
                        ),
                    ));
                }
                SidebarEmptyState::None => {
                    list = list.children(self.render_sidebar_channel_section(
                        IoDirection::Input,
                        &groups,
                        &channels,
                        &filtered_ids,
                        cx,
                    ));
                }
            }

            // Output monitor device selector & output channels
            let native_only_disabled = self.trial_banner.is_native_only_disabled();
            let monitor_control = if native_only_disabled {
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(self.trial_banner.native_only_label())
                    .into_any_element()
            } else {
                let MonitorOutputLabel {
                    text,
                    not_connected,
                } = monitor_label.clone();
                let read_out = if not_connected {
                    format!("{text}, not connected")
                } else {
                    text.clone()
                };
                let name = with_truncated_tooltip(
                    div()
                        .id("monitor-dev-name")
                        .debug_selector(|| "monitor-dev-name".to_string())
                        .min_w_0()
                        .child(div().truncate().child(text.clone())),
                    "monitor-dev-name",
                    text,
                    FONT_SIZE_MD_PX,
                    Rc::clone(&self.tooltip_text_bounds_map),
                    cx,
                );
                let variant = if self.ui.picker_kind() == Some(PickerKind::MonitorDevice) {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Secondary
                };
                button_with_content("monitor-dev", name, read_out, variant)
                    .max_w_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_picker(PickerKind::MonitorDevice);
                        if this.ui.picker().is_some() {
                            window.focus(&this.picker_focus, cx);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            };

            list = list.child(
                div()
                    .id("virtual-outputs-header")
                    .debug_selector(|| "virtual-outputs-header".to_string())
                    .mt_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        let changed = if *hovered {
                            let pos = window.mouse_position();
                            this.begin_tooltip_hover(
                                "virtual-outputs-header",
                                Some(crate::tooltip::TooltipContent {
                                    title: "Virtual Outputs (OS Input)".to_string(),
                                    description: "Mixed audio outputs. Virtual outputs appear as OS input (microphone) devices in OBS or recording apps.".to_string(),
                                }),
                                pos.x.into(),
                                pos.y.into(),
                            )
                        } else {
                            this.end_tooltip_hover("virtual-outputs-header")
                        };
                        if changed {
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Virtual Outputs"),
                    ),
            );

            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "monitor-out-label".to_string())
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Monitor Out:"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .justify_end()
                            .child(monitor_control),
                    ),
            );
            if monitor_label.not_connected && !native_only_disabled {
                list = list.child(
                    div().flex().justify_end().child(
                        div()
                            .debug_selector(|| "monitor-dev-not-connected".to_string())
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Not connected"),
                    ),
                );
            }

            list = list.children(self.render_sidebar_channel_section(
                IoDirection::Output,
                &groups,
                &channels,
                &filtered_ids,
                cx,
            ));

            let add_menu_open = matches!(
                self.active_context_menu(),
                Some(ContextMenuState::Overflow {
                    menu_id: "sidebar-add-menu",
                    ..
                })
            );
            let mut header_col = div()
                .id("sidebar-header")
                .debug_selector(|| "sidebar-header".to_string())
                .p_2()
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(tab_bar)
                        .child(
                            overflow_menu_trigger(
                                OverflowMenuSpec {
                                    trigger_id: "sidebar-add-trigger",
                                    trigger_label: "+ Add",
                                    menu_id: "sidebar-add-menu",
                                },
                                add_menu_open,
                            )
                            .on_click(cx.listener(
                                |this, ev: &ClickEvent, _, cx| {
                                    let pos = ev.position();
                                    let _ = this.toggle_overflow_menu(
                                        "sidebar-add-menu",
                                        (f32::from(pos.x) - 60.0).max(8.0),
                                        f32::from(pos.y) + 18.0,
                                    );
                                    cx.notify();
                                },
                            )),
                        ),
                );
            if !query.is_empty() || enabled_only {
                let filter_label = match (query.is_empty(), enabled_only) {
                    (false, true) => format!("Filter: {query} (enabled only)"),
                    (false, false) => format!("Filter: {query}"),
                    (true, true) => "Filter: (enabled only)".to_string(),
                    (true, false) => unreachable!(),
                };
                header_col = header_col.child(
                    div().flex().items_center().justify_between().gap_1().child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(filter_label),
                    ),
                );
            }
            let header = header_col;
            (header, list.into_any_element())
        } else {
            let header = div()
                .id("sidebar-header")
                .debug_selector(|| "sidebar-header".to_string())
                .p_2()
                .border_b_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_2()
                .child(tab_bar);
            (
                header,
                self.render_assets_sidebar_tab(cx).into_any_element(),
            )
        };

        let mut shell = div().h_full().flex().flex_col().bg(rgb(BG_PANEL));
        if narrow {
            shell = shell.w_full().min_w(px(0.0)).child(header).child(
                div()
                    .id("sidebar-body")
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .w_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(bounds_tracker(Rc::clone(self.layout.sidebar_body_bounds())))
                    .child(
                        div()
                            .id("sidebar-scroll")
                            .debug_selector(|| "sidebar-scroll".to_string())
                            .track_scroll(&self.sidebar_scroll_handle)
                            .min_h(px(SIDEBAR_LIST_MIN_HEIGHT_PX))
                            .flex_shrink_0()
                            .overflow_y_scroll()
                            .child(scroll_content),
                    )
                    .child(self.render_inspector(cx)),
            );
        } else {
            shell = shell
                .w(px(SIDEBAR_WIDTH_PX))
                .border_r_1()
                .border_color(rgb(BORDER_SUBTLE))
                .child(header)
                .child(
                    div()
                        .id("sidebar-body")
                        .relative()
                        .flex_1()
                        .min_h(px(0.0))
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(bounds_tracker(Rc::clone(self.layout.sidebar_body_bounds())))
                        .child(
                            div()
                                .id("sidebar-scroll")
                                .debug_selector(|| "sidebar-scroll".to_string())
                                .track_scroll(&self.sidebar_scroll_handle)
                                .flex_1()
                                .min_h(px(0.0))
                                .overflow_y_scroll()
                                .child(scroll_content),
                        )
                        .child(self.render_pane_height_divider(
                            "inspector-height-divider",
                            PaneHeightDragTarget::InspectorHeight,
                            cx,
                        ))
                        .child(self.render_inspector(cx)),
                );
        }
        shell
    }

    pub(in crate::app) fn render_channel_row(
        &self,
        ch: &ChannelMixerState,
        indented: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        #[cfg(test)]
        self.channel_row_build_count_for_test.set(
            self.channel_row_build_count_for_test
                .get()
                .saturating_add(1),
        );
        let cid = ch.id;
        let is_selected = self.state.selected_target == Some(SelectionTarget::Channel(cid));
        let is_mon = self
            .output_monitor_enabled
            .get(&cid)
            .copied()
            .unwrap_or(false);
        let source_info = if ch.direction == IoDirection::Input {
            self.input_source_info(cid)
        } else {
            None
        };
        let drag_label = ch.name.clone();

        let row_border = if is_selected {
            BG_ROW_SELECTED
        } else {
            BG_TRACK
        };
        let mut row = div()
            .id(SharedString::from(format!("ch-row-{}", cid.0)))
            .debug_selector(move || format!("ch-row-{}", cid.0))
            .relative()
            .ml(px(if indented { 12.0 } else { 0.0 }))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(row_border))
            .bg(rgb(if is_selected {
                BG_ROW_SELECTED
            } else {
                BG_TRACK
            }))
            .flex()
            .flex_col()
            .gap_1()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_target(SelectionTarget::Channel(cid));
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.root_focus.focus(window, cx);
                    let x: f32 = event.position.x.into();
                    let y: f32 = event.position.y.into();
                    this.open_channel_context_menu(cid, x, y);
                    cx.notify();
                }),
            )
            .on_drag(DraggedChannel { channel_id: cid }, move |_, _, _, cx| {
                cx.new(|_| DragChannelGhost {
                    label: drag_label.clone(),
                })
            });

        let row_dir = ch.direction;
        let bounds_map = Rc::clone(&self.channel_row_bounds);
        row = row
            .child(
                div().absolute().inset_0().child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), _, _| {
                            bounds_map.borrow_mut().insert(cid, bounds);
                        },
                    )
                    .size_full(),
                ),
            )
            .drag_over::<DraggedChannel>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_BLUE)).bg(rgb(BG_DROP_BLUE))
            })
            .on_drop(
                cx.listener(move |this, dragged: &DraggedChannel, window, cx| {
                    cx.stop_propagation();
                    if dragged.channel_id == cid {
                        return;
                    }
                    if this
                        .state
                        .channel(dragged.channel_id)
                        .is_none_or(|c| c.direction != row_dir)
                    {
                        this.last_error =
                            Some("cannot drop channel across opposite directions".to_string());
                        cx.notify();
                        return;
                    }
                    let placement =
                        if let Some(bounds) = this.channel_row_bounds.borrow().get(&cid).copied() {
                            let mouse_y: f32 = window.mouse_position().y.into();
                            let origin_y: f32 = bounds.origin.y.into();
                            let height: f32 = bounds.size.height.into();
                            if mouse_y < origin_y + height * 0.5 {
                                ReorderPlacement::Before(cid)
                            } else {
                                ReorderPlacement::After(cid)
                            }
                        } else {
                            let src_idx = this
                                .state
                                .channels
                                .iter()
                                .position(|c| c.id == dragged.channel_id);
                            let dst_idx = this.state.channels.iter().position(|c| c.id == cid);
                            if src_idx.is_some_and(|s| dst_idx.is_some_and(|d| s > d)) {
                                ReorderPlacement::Before(cid)
                            } else {
                                ReorderPlacement::After(cid)
                            }
                        };
                    let target_group = this.state.channel(cid).map(|c| c.group_id);
                    this.reorder_channel(dragged.channel_id, placement, target_group);
                    cx.notify();
                }),
            );

        let is_renaming = self.is_renaming_inline(SelectionTarget::Channel(cid));
        row.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .when(is_renaming, |header| header.flex_1())
                        .child(with_abbreviated_tooltip(
                            on_off_toggle(format!("ch-en-{}", cid.0), ch.enabled).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let cur = this.state.channel(cid).is_some_and(|c| c.enabled);
                                    this.apply_channel_enabled(cid, !cur);
                                    cx.notify();
                                }),
                            ),
                            format!("ch-en-{}", cid.0),
                            on_off_toggle_label(ch.enabled),
                            cx,
                        ))
                        .child(
                            if let Some(rename) = self
                                .inline_rename
                                .as_ref()
                                .filter(|r| r.target == SelectionTarget::Channel(cid))
                            {
                                self.render_inline_rename_row_with_prefix("sb", rename, cx)
                                    .into_any_element()
                            } else {
                                let ch_name_id = format!("ch-name-{}", cid.0);
                                with_truncated_tooltip(
                                    div()
                                        .id(SharedString::from(ch_name_id.clone()))
                                        .debug_selector(move || format!("ch-name-{}", cid.0))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_xs()
                                        .text_color(rgb(if ch.enabled {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_MUTED
                                        }))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if event.click_count() >= 2 {
                                                    this.begin_inline_rename(
                                                        SelectionTarget::Channel(cid),
                                                        window,
                                                        cx,
                                                    );
                                                } else {
                                                    this.select_target(SelectionTarget::Channel(
                                                        cid,
                                                    ));
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(div().truncate().child(ch.name.clone())),
                                    ch_name_id,
                                    ch.name.clone(),
                                    12.0,
                                    Rc::clone(&self.tooltip_text_bounds_map),
                                    cx,
                                )
                                .into_any_element()
                            },
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        // Leaves the width to the name field, Save, and Cancel.
                        .when(is_renaming, |controls| controls.hidden())
                        .when_some(self.channel_change_label(cid), |row, label| {
                            row.child(
                                div()
                                    .debug_selector(move || format!("ch-pending-{}", cid.0))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(rgb(ACCENT_AMBER))
                                    .child(label),
                            )
                        })
                        .when_some(source_info, |row, (str_id, kind)| match kind {
                            InputSourceKind::SeQueue => {
                                let status = self
                                    .deck
                                    .cached_se_queue_statuses()
                                    .iter()
                                    .find(|q| q.queue_id == str_id);
                                let badge = status.as_ref().map_or_else(
                                    || "[0+0]".to_string(),
                                    |q| format!("[{}+{}]", q.active, q.queued),
                                );
                                let qid = str_id.clone();
                                row.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(badge))
                                    .child(self.se_clear_button(
                                        format!("ch-se-clr-{}", cid.0),
                                        &qid,
                                        cx,
                                    ))
                            }
                            _ => row,
                        })
                        .child(match ch.direction {
                            IoDirection::Input => with_abbreviated_tooltip(
                                small_toggle(format!("ch-solo-{}", cid.0), "S", ch.solo).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let cur = this.state.channel(cid).is_some_and(|c| c.solo);
                                        this.apply_channel_solo(cid, !cur);
                                        cx.notify();
                                    }),
                                ),
                                format!("ch-solo-{}", cid.0),
                                "S",
                                cx,
                            ),
                            IoDirection::Output => with_abbreviated_tooltip(
                                small_toggle(format!("ch-mon-{}", cid.0), "MON", is_mon).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let cur = this
                                            .output_monitor_enabled
                                            .get(&cid)
                                            .copied()
                                            .unwrap_or(false);
                                        this.apply_output_monitor(cid, !cur);
                                        cx.notify();
                                    }),
                                ),
                                format!("ch-mon-{}", cid.0),
                                "MON",
                                cx,
                            ),
                        })
                        .child({
                            let duck_rules = self.channel_ducking_rules(cid);
                            let duck_active = duck_rules.iter().any(|r| r.enabled);
                            with_abbreviated_tooltip(
                                small_toggle(format!("ch-duck-{}", cid.0), "D", duck_active)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_channel_ducking_strip(cid);
                                        cx.notify();
                                    })),
                                format!("ch-duck-{}", cid.0),
                                "D",
                                cx,
                            )
                        })
                        .when(self.channel_has_active_legacy_eq(cid), |el| {
                            let badge_dbg = format!("sb-eq-badge-{}", cid.0);
                            el.child(
                                div()
                                    .id(SharedString::from(badge_dbg.clone()))
                                    .debug_selector(move || badge_dbg.clone())
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgb(BG_WARN_SURFACE))
                                    .border_1()
                                    .border_color(rgb(ACCENT_AMBER))
                                    .text_xs()
                                    .text_color(rgb(TEXT_WARN))
                                    .child("EQ"),
                            )
                        })
                        .child(with_abbreviated_tooltip(
                            small_icon_toggle(
                                format!("ch-del-{}", cid.0),
                                render_close_icon(TEXT_MUTED),
                                "Delete Channel",
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.request_delete_channel_consent(cid);
                                    cx.notify();
                                },
                            )),
                            format!("ch-del-{}", cid.0),
                            "Del",
                            cx,
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl_6()
                .child(self.render_gain_bar(
                    format!("sb-fader-{}", cid.0),
                    cid,
                    ch.gain_db,
                    10.0,
                    WAVE_PEAK_R,
                    cx,
                ))
                .child(
                    div()
                        .min_w(gpui::rems(GAIN_DB_READOUT_MIN_W_REM))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!(
                            "{:+.1}dB",
                            if ch.gain_db.abs() < 0.05 {
                                0.0
                            } else {
                                ch.gain_db
                            }
                        )),
                ),
        )
    }

    fn is_renaming_inline(&self, target: SelectionTarget) -> bool {
        self.inline_rename
            .as_ref()
            .is_some_and(|rename| rename.target == target)
    }

    pub(in crate::app) fn render_inline_rename_row(
        &self,
        rename: &InlineRenameState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_inline_rename_row_with_prefix("insp", rename, cx)
    }

    pub(in crate::app) fn render_inline_rename_row_with_prefix(
        &self,
        id_prefix: &str,
        rename: &InlineRenameState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rename_input_id = format!("{id_prefix}-rename-input");
        let rename_input_dbg = rename_input_id.clone();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_1()
            .child(
                apply_control_height(div(), 1.0)
                    .id(SharedString::from(rename_input_id))
                    .debug_selector(move || rename_input_dbg.clone())
                    .flex_1()
                    // Large text moves Save and Cancel to a second line instead of squeezing this.
                    .min_w_20()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_end()
                    .overflow_hidden()
                    .rounded_sm()
                    .bg(rgb(BG_TRACK))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .track_focus(&rename.focus_handle)
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.dismiss_tooltip() {
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        this.handle_inline_rename_key_down(event, cx);
                    }))
                    // Fills the field, so a short name starts at the left edge; a longer one
                    // overflows to the left and keeps the cursor visible.
                    .child(
                        div()
                            .flex_none()
                            .min_w_full()
                            .whitespace_nowrap()
                            .child(format!("{}|", rename.buffer)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(
                        small_toggle(format!("{id_prefix}-rename-save"), "Save", true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.commit_inline_rename();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        small_toggle(format!("{id_prefix}-rename-cancel"), "Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_inline_rename();
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(in crate::app) fn render_channel_context_menu(
        &self,
        cid: ChannelId,
        x: f32,
        y: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let ch = self.state.channel(cid)?;
        let is_output = ch.direction == IoDirection::Output;
        let is_mon = self
            .output_monitor_enabled
            .get(&cid)
            .copied()
            .unwrap_or(false);
        let same_dir_groups: Vec<(GroupId, String)> = self
            .state
            .groups
            .iter()
            .filter(|g| g.direction == ch.direction && Some(g.id) != ch.group_id)
            .map(|g| (g.id, g.name.clone()))
            .collect();
        let has_group = ch.group_id.is_some();
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 188.0_f32;
        let item_count =
            5usize + usize::from(is_output) + usize::from(has_group) + same_dir_groups.len();
        let menu_h = crate::features::node_editor::context_menu_height_for_items(item_count)
            .min((vh - 8.0).max(64.0));
        let mx = x.clamp(4.0, (vw - menu_w - 4.0).max(4.0));
        let my = y.clamp(4.0, (vh - menu_h - 4.0).max(4.0));

        let mut menu = ContextMenuFrame::new("channel-context-menu", mx, my)
            .width_px(menu_w)
            .child(
                pill_button_menu_item("ctx-ch-rename", "Rename")
                    .debug_selector(|| "ctx-ch-rename".to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_channel_context_menu();
                        this.begin_inline_rename(SelectionTarget::Channel(cid), window, cx);
                        cx.notify();
                    })),
            )
            .child(
                pill_button_menu_item(
                    "ctx-ch-enable",
                    if ch.enabled {
                        "Mute / Disable"
                    } else {
                        "Unmute / Enable"
                    },
                )
                .debug_selector(|| "ctx-ch-enable".to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let cur = this.state.channel(cid).is_some_and(|c| c.enabled);
                    this.apply_channel_enabled(cid, !cur);
                    this.close_channel_context_menu();
                    cx.notify();
                })),
            )
            .child(
                pill_button_menu_item("ctx-ch-solo", if ch.solo { "Unsolo" } else { "Solo" })
                    .debug_selector(|| "ctx-ch-solo".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let cur = this.state.channel(cid).is_some_and(|c| c.solo);
                        this.apply_channel_solo(cid, !cur);
                        this.close_channel_context_menu();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        pill_button_menu_item("ctx-ch-move-up", "Up")
                            .debug_selector(|| "ctx-ch-move-up".to_string())
                            .aria_label("Move Up")
                            .flex_1()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_channel_step(cid, -1);
                                this.close_channel_context_menu();
                                cx.notify();
                            })),
                    )
                    .child(
                        pill_button_menu_item("ctx-ch-move-down", "Down")
                            .debug_selector(|| "ctx-ch-move-down".to_string())
                            .aria_label("Move Down")
                            .flex_1()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_channel_step(cid, 1);
                                this.close_channel_context_menu();
                                cx.notify();
                            })),
                    ),
            );
        if has_group {
            menu = menu.child(
                pill_button_menu_item("ctx-ch-ungroup", "Remove from Group")
                    .debug_selector(|| "ctx-ch-ungroup".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.assign_channel_group(cid, None);
                        this.close_channel_context_menu();
                        cx.notify();
                    })),
            );
        }
        for (gid, gname) in same_dir_groups {
            let btn_id = format!("ctx-ch-group-{}", gid.0);
            let dbg = btn_id.clone();
            menu = menu.child(
                pill_button_menu_item(btn_id, format!("Move to Group: {gname}"))
                    .debug_selector(move || dbg.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.assign_channel_group(cid, Some(gid));
                        this.close_channel_context_menu();
                        cx.notify();
                    })),
            );
        }
        if is_output {
            menu = menu.child(
                pill_button_menu_item(
                    "ctx-ch-monitor",
                    if is_mon { "Monitor (ON)" } else { "Monitor" },
                )
                .debug_selector(|| "ctx-ch-monitor".to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let cur = this
                        .output_monitor_enabled
                        .get(&cid)
                        .copied()
                        .unwrap_or(false);
                    this.apply_output_monitor(cid, !cur);
                    this.close_channel_context_menu();
                    cx.notify();
                })),
            );
        }
        menu = menu.child(
            pill_button_danger("ctx-ch-delete", "Delete")
                .debug_selector(|| "ctx-ch-delete".to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_channel_context_menu();
                    this.request_delete_channel_consent(cid);
                    cx.notify();
                })),
        );
        Some(menu)
    }

    /// Renders the `sidebar-add-menu` overflow popover holding Input, Output, Group, and Out Group
    /// creation actions (root ADR 0201).
    pub(in crate::app) fn render_sidebar_add_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        OverflowMenuFrame::new("sidebar-add-menu", x.max(8.0), y)
            .child(
                pill_button_menu_item("add-in", "Add Input")
                    .debug_selector(|| "add-in".to_string())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_all_context_menus();
                        this.toggle_picker(PickerKind::InputSource);
                        if this.ui.picker().is_some() {
                            window.focus(&this.picker_focus, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(
                pill_button_menu_item("add-out", "Add Output")
                    .debug_selector(|| "add-out".to_string())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_all_context_menus();
                        this.toggle_picker(PickerKind::OutputTarget);
                        if this.ui.picker().is_some() {
                            window.focus(&this.picker_focus, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(
                pill_button_menu_item("add-grp", "Add Group")
                    .debug_selector(|| "add-grp".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_all_context_menus();
                        this.add_new_group();
                        cx.notify();
                    })),
            )
            .child(
                pill_button_menu_item("add-out-grp", "Add Out Group")
                    .debug_selector(|| "add-out-grp".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_all_context_menus();
                        this.add_new_output_group();
                        cx.notify();
                    })),
            )
    }
}
