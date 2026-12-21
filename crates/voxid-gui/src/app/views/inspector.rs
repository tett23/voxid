//! `views/inspector` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;
use crate::ui::BG_CONTROL_HOVER;

/// Minimum height reserved for the center main pane body + toolbar (ADR 0060).
pub const MAIN_PANE_MIN_HEIGHT_PX: f32 = 120.0;

/// Hit-target thickness of horizontal pane height splitters in logical pixels (ADR 0060, root ADR 0199).
pub const PANE_DIVIDER_HEIGHT_PX: f32 = crate::ui::tokens::PANE_DIVIDER_HIT_HEIGHT_PX;

/// Active splitter target during a vertical pane-height drag (ADR 0060, ADR 0084).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneHeightDragTarget {
    SplitRatio,
    EqPanelHeight,
    BottomDeckHeight,
    InspectorHeight,
}

/// Snapshot of pointer and container state at the start of a splitter drag (ADR 0060).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneHeightDragState {
    pub target: PaneHeightDragTarget,
    pub start_mouse_y: f32,
    pub start_value: f32,
    pub container_height_px: f32,
}

/// Clamps `split_ratio` into `[0.2, 0.8]` (ADR 0060).
#[must_use]
pub fn clamp_split_ratio(ratio: f32) -> f32 {
    UiLayoutConfig::clamp_split_ratio(ratio)
}

/// Clamps `eq_panel_height_px` into `[160.0, 420.0]` (ADR 0060).
#[must_use]
pub fn clamp_eq_panel_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_eq_panel_height_px(height_px)
}

/// Clamps `deck_height_px` into `[96.0, 320.0]` (ADR 0060).
#[must_use]
pub fn clamp_deck_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_deck_height_px(height_px)
}

/// Clamps `inspector_height_px` into `[280.0, 720.0]` (ADR 0084).
#[must_use]
pub fn clamp_inspector_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_inspector_height_px(height_px)
}

/// Steps or resets a pane splitter value and clamps it to the domain range (root ADR 0200, SC 2.5.7).
#[must_use]
pub fn step_pane_height_value(
    target: PaneHeightDragTarget,
    current: f32,
    delta_steps: i32,
    reset: bool,
) -> f32 {
    let steps = delta_steps as f32;
    match target {
        PaneHeightDragTarget::SplitRatio => {
            if reset {
                voxid::config::SPLIT_RATIO_DEFAULT
            } else {
                clamp_split_ratio(current + steps * 0.10)
            }
        }
        PaneHeightDragTarget::EqPanelHeight => {
            if reset {
                voxid::config::EQ_PANEL_HEIGHT_DEFAULT_PX
            } else {
                clamp_eq_panel_height(current + steps * 32.0)
            }
        }
        PaneHeightDragTarget::BottomDeckHeight => {
            if reset {
                voxid::config::DECK_HEIGHT_DEFAULT_PX
            } else {
                clamp_deck_height(current + steps * 32.0)
            }
        }
        PaneHeightDragTarget::InspectorHeight => {
            if reset {
                voxid::config::INSPECTOR_HEIGHT_DEFAULT_PX
            } else {
                clamp_inspector_height(current + steps * 40.0)
            }
        }
    }
}

/// Computes the next clamped splitter value from a drag state and pointer Y coordinate (ADR 0060).
#[must_use]
pub fn apply_pane_height_drag(drag: PaneHeightDragState, current_mouse_y: f32) -> f32 {
    if !current_mouse_y.is_finite()
        || !drag.start_mouse_y.is_finite()
        || !drag.start_value.is_finite()
    {
        return match drag.target {
            PaneHeightDragTarget::SplitRatio => clamp_split_ratio(drag.start_value),
            PaneHeightDragTarget::EqPanelHeight => clamp_eq_panel_height(drag.start_value),
            PaneHeightDragTarget::BottomDeckHeight => clamp_deck_height(drag.start_value),
            PaneHeightDragTarget::InspectorHeight => clamp_inspector_height(drag.start_value),
        };
    }
    let dy = current_mouse_y - drag.start_mouse_y;
    match drag.target {
        PaneHeightDragTarget::SplitRatio => {
            if !drag.container_height_px.is_finite() || drag.container_height_px <= 0.0 {
                return clamp_split_ratio(drag.start_value);
            }
            clamp_split_ratio(drag.start_value + dy / drag.container_height_px)
        }
        PaneHeightDragTarget::EqPanelHeight => clamp_eq_panel_height(drag.start_value - dy),
        PaneHeightDragTarget::BottomDeckHeight => clamp_deck_height(drag.start_value - dy),
        PaneHeightDragTarget::InspectorHeight => {
            let raw = clamp_inspector_height(drag.start_value - dy);
            if drag.container_height_px.is_finite() && drag.container_height_px > 0.0 {
                let container_cap = (drag.container_height_px - SIDEBAR_LIST_MIN_HEIGHT_PX)
                    .max(INSPECTOR_HEIGHT_MIN_PX);
                raw.min(container_cap)
            } else {
                raw
            }
        }
    }
}

/// Constrains a collapsible/resizable panel's effective height so the main region retains at least
/// `min_main_px` within `available_px` (ADR 0060).
#[must_use]
pub fn effective_panel_height(
    desired_px: f32,
    min_px: f32,
    available_px: f32,
    min_main_px: f32,
) -> f32 {
    if !desired_px.is_finite() || !available_px.is_finite() || available_px <= 0.0 {
        return 0.0;
    }
    let safe_min_main = if min_main_px.is_finite() {
        min_main_px.max(0.0)
    } else {
        0.0
    };
    let safe_min = if min_px.is_finite() {
        min_px.max(0.0)
    } else {
        0.0
    };
    let max_allowed = (available_px - safe_min_main).max(0.0);
    desired_px.max(safe_min).min(max_allowed)
}

/// Returns the text spacing override currently applied to `VoxidApp` routing rows (root ADR 0216).
///
/// Neither native nor single-`<canvas>` WASM `VoxidApp` currently holds a live `1.4.12`
/// letter/word-spacing override flag, so this returns `None` to avoid over-expanding `1.0x` rows.
#[must_use]
pub(crate) fn effective_route_text_spacing() -> Option<crate::ui::TextSpacingSpec> {
    None
}

/// Resolves the inspector role label and optional OS direction hint from `config`
/// (root ADR 0221).
#[must_use]
pub fn resolve_channel_inspector_role(
    config: &VoxidConfig,
    cid: ChannelId,
    is_output: bool,
) -> (&'static str, Option<&'static str>) {
    if is_output {
        match cid
            .0
            .checked_sub(crate::bridge::OUTPUT_CHANNEL_ID_OFFSET)
            .and_then(|idx| config.outputs.get(idx as usize))
            .map(|d| d.target_kind)
        {
            Some(OutputTargetKind::Virtual) => (
                VIRTUAL_OUTPUT_PICKER_LABEL,
                Some(
                    "OS role: Input (microphone). Apps such as OBS record mixed audio from this output.",
                ),
            ),
            Some(OutputTargetKind::PhysicalDevice) => ("Physical Output", None),
            None => ("Output", None),
        }
    } else {
        match config.inputs.get(cid.0 as usize).map(|d| d.source_kind) {
            Some(InputSourceKind::Virtual) => (
                VIRTUAL_INPUT_PICKER_LABEL,
                Some("OS role: Output (playback device). Apps play audio into this Voxid input."),
            ),
            _ => ("Input", None),
        }
    }
}

impl VoxidApp {
    pub(crate) fn render_input_channel_mode_row(
        &self,
        cid: ChannelId,
        current_mode: InputChannelMode,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let buttons = [
            (InputChannelMode::Stereo, "Stereo", "stereo"),
            (InputChannelMode::MonoL, "Mono L", "monol"),
            (InputChannelMode::MonoR, "Mono R", "monor"),
            (InputChannelMode::MonoSum, "Mono Sum", "monosum"),
        ]
        .into_iter()
        .map(|(mode, label, suffix)| {
            let btn_id = format!("{id_prefix}{suffix}");
            let dbg_id = btn_id.clone();
            pill_button(btn_id, label, current_mode == mode)
                .debug_selector(move || dbg_id.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_channel_mode(cid, mode);
                    cx.notify();
                }))
        });

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Input Mode"),
            )
            .child(div().flex().flex_wrap().gap_1().children(buttons))
    }

    pub(in crate::app) fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = plan_shell_reflow_layout(
            self.last_viewport_size.get().0,
            self.last_viewport_size.get().1,
        )
        .mode
            == ReflowMode::SinglePane;
        let rem_px = crate::ui::rem_size_px_for_scale(self.ui_text_scale);
        let route_widths = route_column_widths_px(rem_px, effective_route_text_spacing());
        let insp_avail_w = if narrow {
            let (vp_w, _) = self.last_viewport_size.get();
            Some((vp_w - 16.0).max(0.0))
        } else {
            self.sidebar_body_bounds
                .borrow()
                .map(|b| (f32::from(b.size.width) - 16.0).max(0.0))
        };
        let mut content = div().flex().flex_col().gap_2();

        match self.state.selected_target {
            Some(SelectionTarget::Channel(cid)) => {
                if let Some(ch) = self.state.channel(cid) {
                    let is_output = ch.direction == IoDirection::Output;
                    let (role_tag, virtual_direction_hint) =
                        resolve_channel_inspector_role(&self.desired_config, cid, is_output);
                    let file_source_info = if !is_output {
                        self.input_source_info(cid)
                    } else {
                        None
                    };
                    let target = SelectionTarget::Channel(cid);
                    let editing = self.inline_rename.as_ref().filter(|r| r.target == target);
                    let header = if let Some(rename) = editing {
                        self.render_inline_rename_row(rename, cx).into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .id("insp-title-dev")
                                    .debug_selector(|| "insp-title-dev".to_string())
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if event.click_count() >= 2 {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .child(format!("{role_tag}: {}", ch.name)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle("insp-rename-dev", "Rename", false).on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle("insp-remove-dev", "Remove", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.request_delete_channel_consent(cid);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .into_any_element()
                    };
                    let same_dir_groups: Vec<(GroupId, String)> = self
                        .state
                        .groups
                        .iter()
                        .filter(|g| g.direction == ch.direction)
                        .map(|g| (g.id, g.name.clone()))
                        .collect();
                    let cur_group_id = ch.group_id;
                    let order_group_row = div()
                        .id("insp-ch-order-group-row")
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            small_toggle("insp-ch-move-up", "Move Up", false)
                                .debug_selector(|| "insp-ch-move-up".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_channel_step(cid, -1);
                                    cx.notify();
                                })),
                        )
                        .child(
                            small_toggle("insp-ch-move-down", "Move Down", false)
                                .debug_selector(|| "insp-ch-move-down".to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_channel_step(cid, 1);
                                    cx.notify();
                                })),
                        )
                        .when(cur_group_id.is_some(), |row| {
                            row.child(
                                small_toggle("insp-ch-ungroup", "Ungroup", false)
                                    .debug_selector(|| "insp-ch-ungroup".to_string())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.assign_channel_group(cid, None);
                                        cx.notify();
                                    })),
                            )
                        })
                        .children(same_dir_groups.into_iter().filter_map(|(gid, gname)| {
                            if cur_group_id == Some(gid) {
                                return None;
                            }
                            let btn_id = format!("insp-ch-group-{}", gid.0);
                            let dbg = btn_id.clone();
                            Some(
                                small_toggle(btn_id, format!("Group: {gname}"), false)
                                    .debug_selector(move || dbg.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.assign_channel_group(cid, Some(gid));
                                        cx.notify();
                                    })),
                            )
                        }));
                    content = content
                        .child(header)
                        .when_some(
                            file_source_info,
                            |col, (str_id, kind, path_opt)| match kind {
                                InputSourceKind::LoopAudio => {
                                    let playing = self
                                        .file_loop_playing
                                        .get(&str_id)
                                        .copied()
                                        .unwrap_or(false);
                                    let is_foley = self
                                        .desired_config
                                        .inputs
                                        .iter()
                                        .find(|d| d.id == str_id)
                                        .is_some_and(|d| d.is_foley_loop_audio());
                                    let role_label = if is_foley {
                                        "Role: Foley"
                                    } else {
                                        "Role: BGM"
                                    };
                                    col.child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .min_w(px(0.0))
                                                    .overflow_hidden()
                                                    .text_xs()
                                                    .text_color(rgb(TEXT_MUTED))
                                                    .child(format!(
                                                        "Loop WAV: {}",
                                                        path_opt.as_deref().unwrap_or("(none)")
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .flex_shrink_0()
                                                    .gap_1()
                                                    .child(
                                                        small_toggle(
                                                            "insp-loop-play",
                                                            if playing { "Stop" } else { "Play" },
                                                            playing,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_loop_channel(cid);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-loop-role",
                                                            role_label,
                                                            is_foley,
                                                        )
                                                        .debug_selector(|| {
                                                            "insp-loop-role".to_string()
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_loop_audio_role(cid);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-loop-mode",
                                                            "Loop",
                                                            true,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_file_loop_mode(
                                                                    cid, false,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    ),
                                            ),
                                    )
                                }
                                InputSourceKind::OneShotAudio => {
                                    let id_for_pad = str_id.clone();
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                                    format!(
                                                        "One-Shot WAV: {}",
                                                        path_opt.as_deref().unwrap_or("(none)")
                                                    ),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .gap_1()
                                                    .child(
                                                        small_toggle(
                                                            "insp-sfx-trig",
                                                            "Trigger",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.trigger_one_shot_channel(cid);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-add-to-se-pad",
                                                            "Add to SE Pad",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.start_add_oneshot_input_as_se_button(
                                                                    &id_for_pad,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-oneshot-loop",
                                                            "Loop",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_file_loop_mode(
                                                                    cid, true,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        small_toggle(
                                                            "insp-sfx-stop",
                                                            "Stop",
                                                            false,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.stop_file_channel(cid);
                                                                cx.notify();
                                                            },
                                                        )),
                                                    ),
                                            ),
                                    )
                                }
                                InputSourceKind::SeQueue => {
                                    let status = self
                                        .cached_se_queue_statuses
                                        .iter()
                                        .find(|q| q.queue_id == str_id);
                                    let summary = status.as_ref().map_or_else(
                                        || format!("SE Queue: {str_id} (0 active, 0 queued)"),
                                        |q| {
                                            format!(
                                                "SE Queue: {} ({} active, {} queued)",
                                                q.name, q.active, q.queued
                                            )
                                        },
                                    );
                                    let qid = str_id.clone();
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(TEXT_MUTED))
                                                    .child(summary),
                                            )
                                            .child(
                                                small_toggle("insp-se-clr", "Clear", false)
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.clear_se_queue(&qid);
                                                            cx.notify();
                                                        },
                                                    )),
                                            ),
                                    )
                                }
                                InputSourceKind::SystemAudio => {
                                    let mute_direct = self.is_system_audio_mute_direct(cid);
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(TEXT_MUTED))
                                                    .child("System Audio"),
                                            )
                                            .child(
                                                small_toggle(
                                                    "insp-sys-mute-direct",
                                                    "Mute OS Direct",
                                                    mute_direct,
                                                )
                                                .debug_selector(|| {
                                                    "insp-sys-mute-direct".to_string()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_system_audio_mute_direct(cid);
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                }
                                _ => col,
                            },
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(format!("Gain: {:+.1} dB", ch.gain_db)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .child(
                                            small_toggle("insp-gain-m", "-3", false)
                                                .debug_selector(|| "insp-gain-m".to_string())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(c) = this.state.channel(cid) {
                                                        let v = c.gain_db - 3.0;
                                                        this.apply_channel_gain_db(cid, v);
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                        .child(small_toggle("insp-gain-m1", "-1", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(c) = this.state.channel(cid) {
                                                    let v = c.gain_db - 1.0;
                                                    this.apply_channel_gain_db(cid, v);
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .child(small_toggle("insp-gain-0", "0", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.apply_channel_gain_db(cid, 0.0);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(small_toggle("insp-gain-p1", "+1", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(c) = this.state.channel(cid) {
                                                    let v = c.gain_db + 1.0;
                                                    this.apply_channel_gain_db(cid, v);
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .child(
                                            small_toggle("insp-gain-p", "+3", false)
                                                .debug_selector(|| "insp-gain-p".to_string())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(c) = this.state.channel(cid) {
                                                        let v = c.gain_db + 3.0;
                                                        this.apply_channel_gain_db(cid, v);
                                                        cx.notify();
                                                    }
                                                })),
                                        ),
                                ),
                        )
                        .child(self.render_gain_bar(
                            format!("insp-fader-{}", cid.0),
                            cid,
                            ch.gain_db,
                            14.0,
                            ACCENT_BLUE,
                            cx,
                        ))
                        .when(self.channel_has_active_legacy_eq(cid), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(BG_WARN_SURFACE))
                                    .border_1()
                                    .border_color(rgb(ACCENT_AMBER))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_WARN))
                                            .child("Legacy Device EQ Active"),
                                    )
                                    .child(
                                        small_toggle("insp-clear-device-eq", "Clear EQ", false)
                                            .debug_selector(|| "insp-clear-device-eq".to_string())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.clear_channel_legacy_eq_with_undo(cid);
                                                cx.notify();
                                            })),
                                    ),
                            )
                        });

                    if !is_output {
                        content = content
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(format!("Pan: {:+.2}", ch.pan)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(with_abbreviated_tooltip(
                                                small_toggle("insp-pan-l", "L", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.pan - 0.25;
                                                            this.apply_channel_pan(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                                "insp-pan-l",
                                                "L",
                                                cx,
                                            ))
                                            .child(with_abbreviated_tooltip(
                                                small_toggle("insp-pan-r", "R", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.pan + 0.25;
                                                            this.apply_channel_pan(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                                "insp-pan-r",
                                                "R",
                                                cx,
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(format!("Delay: {:.1} ms", ch.delay_ms)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(
                                                small_toggle("insp-del-m", "-5ms", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.delay_ms - 5.0;
                                                            this.apply_channel_delay_ms(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                            )
                                            .child(
                                                small_toggle("insp-del-p", "+5ms", false).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(c) = this.state.channel(cid) {
                                                            let v = c.delay_ms + 5.0;
                                                            this.apply_channel_delay_ms(cid, v);
                                                            cx.notify();
                                                        }
                                                    }),
                                                ),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        pill_button("insp-phi", "Phase φ", ch.phase_inverted)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .channel(cid)
                                                    .is_some_and(|c| c.phase_inverted);
                                                this.apply_channel_phase_inverted(cid, !cur);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill_button("insp-byp", "Bypass", ch.conversion_bypass)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .channel(cid)
                                                    .is_some_and(|c| c.conversion_bypass);
                                                this.apply_channel_conversion_bypass(cid, !cur);
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(self.render_input_channel_mode_row(
                                cid,
                                ch.channel_mode,
                                "insp-chmode-",
                                cx,
                            ));

                        // Output Routing from this Input
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Route to Virtual Outputs:"),
                        );
                        let outputs: Vec<(usize, ChannelId, String)> = self
                            .state
                            .channels
                            .iter()
                            .filter(|c| c.direction == IoDirection::Output)
                            .enumerate()
                            .map(|(idx, c)| (idx, c.id, c.name.clone()))
                            .collect();
                        if outputs.is_empty() {
                            content = content.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child("No virtual or physical output targets yet."),
                                    )
                                    .child(
                                        pill_button_with_icon(
                                            "insp-sends-add-out",
                                            render_svg_icon(
                                                IconKind::Plus,
                                                ICON_SIZE_SM_PX,
                                                TEXT_PRIMARY,
                                            ),
                                            "Output",
                                            self.active_picker == Some(PickerKind::OutputTarget),
                                        )
                                        .debug_selector(|| "insp-sends-add-out".to_string())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.open_picker(PickerKind::OutputTarget);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            );
                        } else {
                            content = content.child(aligned_route_header_with_widths(
                                "Output",
                                "Send",
                                "Tap",
                                "dB",
                                route_widths,
                            ));
                            for (bus_idx, _out_cid, out_name) in outputs {
                                let bus_id = BusId(bus_idx as u32);
                                let existing = ch.bus_sends.iter().find(|s| s.bus_id == bus_id);
                                let connected = existing.is_some_and(|s| s.enabled);
                                let level_db = existing.map_or(0.0, |s| s.level_db);
                                let mode = existing.map_or(PrePostMode::PostFader, |s| s.mode);
                                let tap_label = match mode {
                                    PrePostMode::PreFader => "Pre",
                                    PrePostMode::PostFader => "Post",
                                };
                                let label_id = format!("in-route-label-{}-{bus_idx}", cid.0);
                                let dbg_label_id = label_id.clone();
                                let label_el = with_truncated_tooltip(
                                    div()
                                        .id(SharedString::from(label_id.clone()))
                                        .debug_selector(move || dbg_label_id.clone())
                                        .w_full()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(rgb(if connected {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_MUTED
                                        }))
                                        .truncate()
                                        .child(out_name.clone()),
                                    label_id,
                                    out_name,
                                    12.0,
                                    Rc::clone(&self.tooltip_text_bounds_map),
                                    cx,
                                );
                                let toggle = route_column_toggle(
                                    format!("in-route-{}-{bus_idx}", cid.0),
                                    if connected { "ON" } else { "OFF" },
                                    connected,
                                    route_widths.toggle_w,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_send_update(cid, bus_id, level_db, mode, !connected);
                                    cx.notify();
                                }))
                                .into_any_element();
                                let (tap, step_down, step_up) = if connected {
                                    let tap_id = format!("in-tap-{}-{bus_idx}", cid.0);
                                    let tap_el = with_abbreviated_tooltip(
                                        route_column_toggle(
                                            tap_id.clone(),
                                            tap_label,
                                            mode == PrePostMode::PreFader,
                                            route_widths.tap_w,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                let next_mode = match mode {
                                                    PrePostMode::PreFader => PrePostMode::PostFader,
                                                    PrePostMode::PostFader => PrePostMode::PreFader,
                                                };
                                                this.apply_send_update(
                                                    cid, bus_id, level_db, next_mode, true,
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                        tap_id,
                                        tap_label,
                                        cx,
                                    )
                                    .into_any_element();
                                    let down_el = route_column_toggle(
                                        format!("in-send-m-{}-{bus_idx}", cid.0),
                                        "-3",
                                        false,
                                        route_widths.step_w,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_send_update(
                                            cid,
                                            bus_id,
                                            level_db - 3.0,
                                            mode,
                                            true,
                                        );
                                        cx.notify();
                                    }))
                                    .into_any_element();
                                    let up_el = route_column_toggle(
                                        format!("in-send-p-{}-{bus_idx}", cid.0),
                                        "+3",
                                        false,
                                        route_widths.step_w,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_send_update(
                                            cid,
                                            bus_id,
                                            level_db + 3.0,
                                            mode,
                                            true,
                                        );
                                        cx.notify();
                                    }))
                                    .into_any_element();
                                    (Some(tap_el), Some(down_el), Some(up_el))
                                } else {
                                    (None, None, None)
                                };
                                content = content.child(aligned_route_row_responsive(
                                    format!("in-route-row-{}-{bus_idx}", cid.0),
                                    label_el,
                                    format!("in-route-controls-{}-{bus_idx}", cid.0),
                                    AlignedRouteSlots {
                                        toggle,
                                        tap,
                                        step_down,
                                        step_up,
                                    },
                                    route_widths,
                                    insp_avail_w,
                                ));
                            }
                        }
                    } else {
                        // Virtual Output selected: choose which inputs connect to this output
                        let bus_idx = self
                            .state
                            .channels
                            .iter()
                            .filter(|c| c.direction == IoDirection::Output)
                            .position(|c| c.id == cid)
                            .unwrap_or(0);
                        let bus_id = BusId(bus_idx as u32);
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Connected Inputs (Routing):"),
                        );
                        let inputs: Vec<(ChannelId, String, Option<BusSend>)> = self
                            .state
                            .channels
                            .iter()
                            .filter(|c| c.direction == IoDirection::Input)
                            .map(|c| {
                                let send = c.bus_sends.iter().find(|s| s.bus_id == bus_id).cloned();
                                (c.id, c.name.clone(), send)
                            })
                            .collect();
                        if inputs.is_empty() {
                            content = content.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child("No inputs connected to this output yet."),
                                    )
                                    .child(
                                        pill_button_with_icon(
                                            "insp-routing-add-in",
                                            render_svg_icon(
                                                IconKind::Plus,
                                                ICON_SIZE_SM_PX,
                                                TEXT_PRIMARY,
                                            ),
                                            "Input",
                                            self.active_picker == Some(PickerKind::InputSource),
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.open_picker(PickerKind::InputSource);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            );
                        } else {
                            for (in_cid, in_name, existing) in inputs {
                                let connected = existing.as_ref().is_some_and(|s| s.enabled);
                                let level_db = existing.as_ref().map_or(0.0, |s| s.level_db);
                                let mode =
                                    existing.as_ref().map_or(PrePostMode::PostFader, |s| s.mode);
                                let tap_label = match mode {
                                    PrePostMode::PreFader => "Pre",
                                    PrePostMode::PostFader => "Post",
                                };
                                content = content.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(if connected {
                                                    TEXT_PRIMARY
                                                } else {
                                                    TEXT_MUTED
                                                }))
                                                .child(in_name),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    small_toggle(
                                                        format!("out-route-{bus_idx}-{}", in_cid.0),
                                                        if connected { "ON" } else { "OFF" },
                                                        connected,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.apply_send_update(
                                                            in_cid, bus_id, level_db, mode,
                                                            !connected,
                                                        );
                                                        cx.notify();
                                                    })),
                                                )
                                                .when(connected, |row| {
                                                    let tap_id =
                                                        format!("out-tap-{bus_idx}-{}", in_cid.0);
                                                    row.child(with_abbreviated_tooltip(
                                                        small_toggle(
                                                            tap_id.clone(),
                                                            tap_label,
                                                            mode == PrePostMode::PreFader,
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                let next_mode = match mode {
                                                                    PrePostMode::PreFader => {
                                                                        PrePostMode::PostFader
                                                                    }
                                                                    PrePostMode::PostFader => {
                                                                        PrePostMode::PreFader
                                                                    }
                                                                };
                                                                this.apply_send_update(
                                                                    in_cid, bus_id, level_db,
                                                                    next_mode, true,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                        tap_id,
                                                        tap_label,
                                                        cx,
                                                    ))
                                                }),
                                        ),
                                );
                            }
                        }
                    }

                    if let Some(hint) = virtual_direction_hint {
                        content = content.child(
                            div()
                                .id("insp-virtual-direction-hint")
                                .debug_selector(|| "insp-virtual-direction-hint".to_string())
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(hint),
                        );
                    }

                    // Sidechain Ducking section for selected Input or OutputBus
                    let duck_rules = self.channel_ducking_rules(cid);
                    let has_eligible_trigger = self
                        .bridge
                        .as_ref()
                        .is_some_and(|b| !b.eligible_ducking_triggers(cid).is_empty());
                    content = content.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .border_t_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Sidechain Ducking:"),
                            )
                            .when(has_eligible_trigger, |row| {
                                row.child(
                                    small_toggle_with_icon(
                                        format!("insp-duck-add-{}", cid.0),
                                        render_svg_icon(
                                            IconKind::Plus,
                                            ICON_SIZE_XS_PX,
                                            TEXT_PRIMARY,
                                        ),
                                        "Duck",
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.add_ducking_rule_for_channel(cid);
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    );
                    for rule in duck_rules {
                        let rule_id = rule.id.clone();
                        let r_toggle = rule_id.clone();
                        let r_cycle = rule_id.clone();
                        let r_del = rule_id.clone();
                        let r_th_m = rule_id.clone();
                        let r_th_p = rule_id.clone();
                        let r_rg_m = rule_id.clone();
                        let r_rg_p = rule_id.clone();
                        let r_rt_m = rule_id.clone();
                        let r_rt_p = rule_id.clone();
                        let r_at_m = rule_id.clone();
                        let r_at_p = rule_id.clone();
                        let r_hd_m = rule_id.clone();
                        let r_hd_p = rule_id.clone();
                        let r_rl_m = rule_id.clone();
                        let r_rl_p = rule_id.clone();
                        let enabled = rule.enabled;
                        let thresh = rule.threshold_db;
                        let range = rule.range_db;
                        let ratio = rule.ratio;
                        let attack = rule.attack_ms;
                        let hold = rule.hold_ms;
                        let release = rule.release_ms;

                        content = content.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_1()
                                .rounded_sm()
                                .bg(rgb(BG_PANEL))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            small_toggle(
                                                format!("insp-duck-trig-{rule_id}"),
                                                format!("Trig: {}", rule.trigger_source_id),
                                                false,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.cycle_ducking_trigger(cid, &r_cycle);
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(
                                                    small_toggle(
                                                        format!("insp-duck-en-{rule_id}"),
                                                        if enabled { "ON" } else { "OFF" },
                                                        enabled,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.toggle_ducking_rule_enabled(
                                                            &r_toggle, !enabled,
                                                        );
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    small_icon_toggle(
                                                        format!("insp-duck-rm-{rule_id}"),
                                                        render_svg_icon(
                                                            IconKind::Close,
                                                            ICON_SIZE_XS_PX,
                                                            TEXT_PRIMARY,
                                                        ),
                                                        "Remove Ducking Rule",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.remove_ducking_rule(&r_del);
                                                        cx.notify();
                                                    })),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(format!("Thresh {thresh:+.0}dB")),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(
                                                    small_toggle(
                                                        format!("insp-duck-thm-{rule_id}"),
                                                        "-",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_th_m,
                                                            DuckingRuleUpdate {
                                                                threshold_db: Some(
                                                                    (thresh - 3.0).clamp(
                                                                        DUCKING_THRESHOLD_DB_MIN,
                                                                        DUCKING_THRESHOLD_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    small_toggle(
                                                        format!("insp-duck-thp-{rule_id}"),
                                                        "+",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_th_p,
                                                            DuckingRuleUpdate {
                                                                threshold_db: Some(
                                                                    (thresh + 3.0).clamp(
                                                                        DUCKING_THRESHOLD_DB_MIN,
                                                                        DUCKING_THRESHOLD_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                                format!("Range {range:+.0}dB | {ratio:.1}:1"),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rgm-{rule_id}"),
                                                        "-R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rg_m,
                                                            DuckingRuleUpdate {
                                                                range_db: Some(
                                                                    (range - 3.0).clamp(
                                                                        DUCKING_RANGE_DB_MIN,
                                                                        DUCKING_RANGE_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rgm-{rule_id}"),
                                                    "-R",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rgp-{rule_id}"),
                                                        "+R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rg_p,
                                                            DuckingRuleUpdate {
                                                                range_db: Some(
                                                                    (range + 3.0).clamp(
                                                                        DUCKING_RANGE_DB_MIN,
                                                                        DUCKING_RANGE_DB_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rgp-{rule_id}"),
                                                    "+R",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rtm-{rule_id}"),
                                                        "-:",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rt_m,
                                                            DuckingRuleUpdate {
                                                                ratio: Some((ratio - 1.0).clamp(
                                                                    DUCKING_RATIO_MIN,
                                                                    DUCKING_RATIO_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rtm-{rule_id}"),
                                                    "-:",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rtp-{rule_id}"),
                                                        "+:",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rt_p,
                                                            DuckingRuleUpdate {
                                                                ratio: Some((ratio + 1.0).clamp(
                                                                    DUCKING_RATIO_MIN,
                                                                    DUCKING_RATIO_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rtp-{rule_id}"),
                                                    "+:",
                                                    cx,
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                            format!("A:{attack:.0} H:{hold:.0} R:{release:.0}ms"),
                                        ))
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-atm-{rule_id}"),
                                                        "-A",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_at_m,
                                                            DuckingRuleUpdate {
                                                                attack_ms: Some(
                                                                    (attack - 5.0).clamp(
                                                                        DUCKING_ATTACK_MS_MIN,
                                                                        DUCKING_ATTACK_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-atm-{rule_id}"),
                                                    "-A",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-atp-{rule_id}"),
                                                        "+A",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_at_p,
                                                            DuckingRuleUpdate {
                                                                attack_ms: Some(
                                                                    (attack + 5.0).clamp(
                                                                        DUCKING_ATTACK_MS_MIN,
                                                                        DUCKING_ATTACK_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-atp-{rule_id}"),
                                                    "+A",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-hdm-{rule_id}"),
                                                        "-H",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_hd_m,
                                                            DuckingRuleUpdate {
                                                                hold_ms: Some((hold - 25.0).clamp(
                                                                    DUCKING_HOLD_MS_MIN,
                                                                    DUCKING_HOLD_MS_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-hdm-{rule_id}"),
                                                    "-H",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-hdp-{rule_id}"),
                                                        "+H",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_hd_p,
                                                            DuckingRuleUpdate {
                                                                hold_ms: Some((hold + 25.0).clamp(
                                                                    DUCKING_HOLD_MS_MIN,
                                                                    DUCKING_HOLD_MS_MAX,
                                                                )),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-hdp-{rule_id}"),
                                                    "+H",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rlm-{rule_id}"),
                                                        "-R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rl_m,
                                                            DuckingRuleUpdate {
                                                                release_ms: Some(
                                                                    (release - 50.0).clamp(
                                                                        DUCKING_RELEASE_MS_MIN,
                                                                        DUCKING_RELEASE_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rlm-{rule_id}"),
                                                    "-R",
                                                    cx,
                                                ))
                                                .child(with_abbreviated_tooltip(
                                                    small_toggle(
                                                        format!("insp-duck-rlp-{rule_id}"),
                                                        "+R",
                                                        false,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.update_ducking_rule_param(
                                                            &r_rl_p,
                                                            DuckingRuleUpdate {
                                                                release_ms: Some(
                                                                    (release + 50.0).clamp(
                                                                        DUCKING_RELEASE_MS_MIN,
                                                                        DUCKING_RELEASE_MS_MAX,
                                                                    ),
                                                                ),
                                                                ..Default::default()
                                                            },
                                                        );
                                                        cx.notify();
                                                    })),
                                                    format!("insp-duck-rlp-{rule_id}"),
                                                    "+R",
                                                    cx,
                                                )),
                                        ),
                                ),
                        );
                    }
                    content = content.child(order_group_row);
                }
            }
            Some(SelectionTarget::Group(gid)) => {
                if let Some(grp) = self.state.group(gid) {
                    let target = SelectionTarget::Group(gid);
                    let editing = self.inline_rename.as_ref().filter(|r| r.target == target);
                    let header = if let Some(rename) = editing {
                        self.render_inline_rename_row(rename, cx).into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .id("insp-title-grp")
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if event.click_count() >= 2 {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .child(format!("Group Inspector: {}", grp.name)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle("insp-rename-grp", "Rename", false).on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.begin_inline_rename(target, window, cx);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle("insp-remove-grp", "Remove", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.request_delete_group_consent(gid);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .into_any_element()
                    };
                    content = content
                        .child(header)
                        .when(grp.direction == IoDirection::Output, |col| {
                            col.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(with_abbreviated_tooltip(
                                        on_off_toggle("insp-grp-en", grp.enabled).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .group(gid)
                                                    .is_some_and(|g| g.enabled);
                                                this.apply_group_enabled(gid, !cur);
                                                cx.notify();
                                            }),
                                        ),
                                        "insp-grp-en",
                                        on_off_toggle_label(grp.enabled),
                                        cx,
                                    ))
                                    .child(
                                        small_toggle("insp-grp-mon", "Monitor", grp.monitor)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let cur = this
                                                    .state
                                                    .group(gid)
                                                    .is_some_and(|g| g.monitor);
                                                this.apply_group_monitor(gid, !cur);
                                                cx.notify();
                                            })),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!("Group Gain: {:+.1} dB", grp.gain_db)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(small_toggle("grp-gain-m", "-3 dB", false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(g) = this.state.group(gid) {
                                            let v = g.gain_db - 3.0;
                                            this.apply_group_gain_db(gid, v);
                                            cx.notify();
                                        }
                                    }),
                                ))
                                .child(small_toggle("grp-gain-p", "+3 dB", false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(g) = this.state.group(gid) {
                                            let v = g.gain_db + 3.0;
                                            this.apply_group_gain_db(gid, v);
                                            cx.notify();
                                        }
                                    }),
                                )),
                        );
                }
            }
            None => match self.state.inspector_empty_state() {
                InspectorEmptyState::NoDevicesConfigured => {
                    content = content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("Get started"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Add an input or output device first to inspect and adjust mixer parameters."),
                            )
                            .child(self.render_io_picker_buttons("insp-empty", cx)),
                    );
                }
                InspectorEmptyState::NothingSelected | InspectorEmptyState::Selected => {
                    content =
                        content.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                            "Select a channel or group from the left list to inspect details.",
                        ));
                }
            },
        }

        let desired_h = clamp_inspector_height(self.inspector_height_px);
        let effective_h = match *self.sidebar_body_bounds.borrow() {
            Some(b) => {
                let available_px = (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0);
                effective_panel_height(
                    desired_h,
                    INSPECTOR_HEIGHT_MIN_PX,
                    available_px,
                    SIDEBAR_LIST_MIN_HEIGHT_PX,
                )
            }
            None => desired_h,
        };

        let insp = div()
            .id("inspector-scroll")
            .debug_selector(|| "inspector-scroll".to_string())
            .flex_shrink_0()
            .p_2()
            .border_t_1()
            .border_color(rgb(BORDER_SUBTLE))
            .bg(rgb(BG_CARD))
            .overflow_y_scroll()
            .child(content);
        if narrow {
            insp.w_full().min_h(px(160.0))
        } else {
            insp.h(px(effective_h))
        }
    }

    pub(in crate::app) fn begin_pane_height_drag(
        &mut self,
        target: PaneHeightDragTarget,
        start_mouse_y: f32,
    ) {
        let (start_value, container_height_px) = match target {
            PaneHeightDragTarget::SplitRatio => (
                self.split_ratio,
                self.split_body_bounds
                    .borrow()
                    .map(|b| (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0))
                    .unwrap_or(0.0),
            ),
            PaneHeightDragTarget::EqPanelHeight => (
                self.eq_panel_height_px,
                self.center_pane_bounds
                    .borrow()
                    .map(|b| f32::from(b.size.height))
                    .unwrap_or(0.0),
            ),
            PaneHeightDragTarget::BottomDeckHeight => (
                self.deck_height_px,
                self.window_root_bounds
                    .borrow()
                    .map(|b| f32::from(b.size.height))
                    .unwrap_or(0.0),
            ),
            PaneHeightDragTarget::InspectorHeight => {
                let container_height_px = self
                    .sidebar_body_bounds
                    .borrow()
                    .map(|b| (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0))
                    .unwrap_or(0.0);
                let start_value = if container_height_px > 0.0 {
                    effective_panel_height(
                        self.inspector_height_px,
                        INSPECTOR_HEIGHT_MIN_PX,
                        container_height_px,
                        SIDEBAR_LIST_MIN_HEIGHT_PX,
                    )
                    .max(INSPECTOR_HEIGHT_MIN_PX)
                } else {
                    clamp_inspector_height(self.inspector_height_px)
                };
                (start_value, container_height_px)
            }
        };
        self.pane_height_drag = Some(PaneHeightDragState {
            target,
            start_mouse_y,
            start_value,
            container_height_px,
        });
    }

    pub(in crate::app) fn update_pane_height_drag(&mut self, current_mouse_y: f32) -> bool {
        let Some(drag) = self.pane_height_drag else {
            return false;
        };
        let next = apply_pane_height_drag(drag, current_mouse_y);
        match drag.target {
            PaneHeightDragTarget::SplitRatio => self.split_ratio = next,
            PaneHeightDragTarget::EqPanelHeight => self.eq_panel_height_px = next,
            PaneHeightDragTarget::BottomDeckHeight => self.deck_height_px = next,
            PaneHeightDragTarget::InspectorHeight => self.inspector_height_px = next,
        }
        true
    }

    pub(crate) fn persist_ui_layout(&mut self) {
        let layout = UiLayoutConfig {
            split_ratio: self.split_ratio,
            eq_panel_height_px: self.eq_panel_height_px,
            deck_height_px: self.deck_height_px,
            inspector_height_px: self.inspector_height_px,
            center_pane_mode: self.state.center_pane_mode,
            right_pane_collapsed: self.state.right_pane_collapsed,
            sidebar_tab: self.sidebar_tab,
            show_eq_panel: self.show_eq_panel,
            se_panel_collapsed: self.se_panel_collapsed,
            se_selected_queue_id: self.se_selected_queue_id.clone(),
            waveform_scope: self.state.waveform_scope,
            timebase: self.state.timebase,
            graph_zoom: self.graph_zoom,
            graph_pan_x: self.graph_pan.0,
            graph_pan_y: self.graph_pan.1,
            waveform_zoom: self.waveform_zoom,
            waveform_time_zoom: self.waveform_time_zoom,
            ui_text_scale: self.ui_text_scale,
            waveform_refresh_rate: self.waveform_refresh_rate,
        };
        if let Some(bridge) = &mut self.bridge {
            bridge.set_ui_layout(layout);
            self.sync_desired_from_bridge();
        }
    }

    pub(in crate::app) fn finish_pane_height_drag(&mut self) -> bool {
        let Some(_) = self.pane_height_drag.take() else {
            return false;
        };
        self.persist_ui_layout();
        true
    }

    /// Steps or resets a pane splitter height/ratio and persists layout (root ADR 0200, SC 2.5.7).
    pub(crate) fn step_pane_height(
        &mut self,
        target: PaneHeightDragTarget,
        delta_steps: i32,
        reset: bool,
    ) {
        match target {
            PaneHeightDragTarget::SplitRatio => {
                self.split_ratio =
                    step_pane_height_value(target, self.split_ratio, delta_steps, reset);
            }
            PaneHeightDragTarget::EqPanelHeight => {
                self.eq_panel_height_px =
                    step_pane_height_value(target, self.eq_panel_height_px, delta_steps, reset);
            }
            PaneHeightDragTarget::BottomDeckHeight => {
                self.deck_height_px =
                    step_pane_height_value(target, self.deck_height_px, delta_steps, reset);
            }
            PaneHeightDragTarget::InspectorHeight => {
                self.inspector_height_px =
                    step_pane_height_value(target, self.inspector_height_px, delta_steps, reset);
            }
        }
        self.persist_ui_layout();
    }

    /// Renders pane split step/reset menu rows inside `View ▾` popovers (root ADR 0200, ADR 0201).
    pub(crate) fn render_pane_split_menu_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let specs = [
            (
                "Deck Height",
                PaneHeightDragTarget::BottomDeckHeight,
                "deck-height-down",
                "deck-height-up",
                "deck-height-reset",
            ),
            (
                "Split Ratio",
                PaneHeightDragTarget::SplitRatio,
                "split-ratio-down",
                "split-ratio-up",
                "split-ratio-reset",
            ),
            (
                "EQ Height",
                PaneHeightDragTarget::EqPanelHeight,
                "eq-height-down",
                "eq-height-up",
                "eq-height-reset",
            ),
            (
                "Inspector Height",
                PaneHeightDragTarget::InspectorHeight,
                "inspector-height-down",
                "inspector-height-up",
                "inspector-height-reset",
            ),
        ];
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .px_1()
                    .pt_1()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Pane Splits"),
            )
            .children(
                specs
                    .into_iter()
                    .map(|(label, target, id_dn, id_up, id_rst)| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(label))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        pill_button_menu_item(id_dn, "-")
                                            .debug_selector(move || id_dn.to_string())
                                            .aria_label(format!("Decrease {label}"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.step_pane_height(target, -1, false);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill_button_menu_item(id_up, "+")
                                            .debug_selector(move || id_up.to_string())
                                            .aria_label(format!("Increase {label}"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.step_pane_height(target, 1, false);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill_button_menu_item(id_rst, "Reset")
                                            .debug_selector(move || id_rst.to_string())
                                            .aria_label(format!("Reset {label}"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.step_pane_height(target, 0, true);
                                                cx.notify();
                                            })),
                                    ),
                            )
                    }),
            )
    }

    pub(in crate::app) fn render_pane_height_divider(
        &self,
        id: &'static str,
        target: PaneHeightDragTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = match target {
            PaneHeightDragTarget::SplitRatio => "Resize Split View",
            PaneHeightDragTarget::EqPanelHeight => "Resize EQ Panel",
            PaneHeightDragTarget::BottomDeckHeight => "Resize Bottom Deck",
            PaneHeightDragTarget::InspectorHeight => "Resize Inspector Panel",
        };
        let mut container = div()
            .id(id)
            .debug_selector(move || id.to_string())
            .role(gpui::Role::Splitter)
            .accessibility_id(id)
            .aria_label(label)
            .aria_orientation(gpui::Orientation::Horizontal)
            .group(id)
            .w_full()
            .h(px(PANE_DIVIDER_HEIGHT_PX))
            .min_h(px(WCAG_TARGET_MIN_PX))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_row_resize();
        if target == PaneHeightDragTarget::BottomDeckHeight {
            container = container
                .bg(rgb(BG_PANEL))
                .border_t_1()
                .border_color(rgb(BORDER_SUBTLE));
        }
        crate::ui::apply_focus_ring(
            container
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_pane_height_drag(target, event.position.y.into());
                        cx.notify();
                    }),
                )
                .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                    match ev.keystroke.key.as_str() {
                        "up" | "arrowup" => {
                            this.step_pane_height(target, 1, false);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "down" | "arrowdown" => {
                            this.step_pane_height(target, -1, false);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "home" => {
                            this.step_pane_height(target, 0, true);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                })),
            true,
            true,
        )
        .child(
            div()
                .w_full()
                .h(px(crate::ui::tokens::PANE_DIVIDER_VISUAL_HEIGHT_PX))
                .group_hover(id, |s| s.bg(rgb(BG_CONTROL_HOVER)))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(2.0))
                        .rounded_full()
                        .bg(rgb(BORDER_SUBTLE)),
                ),
        )
    }

    /// Returns the active states `(waveform, node_editor, eq_panel, split)` of the center toolbar buttons (ADR 0102).
    #[must_use]
    pub const fn center_toolbar_active_states(&self) -> (bool, bool, bool, bool) {
        (
            self.state.center_pane_mode.is_waveform_visible(),
            self.state.center_pane_mode.is_node_editor_visible(),
            self.show_eq_panel,
            matches!(self.state.center_pane_mode, CenterPaneMode::Split),
        )
    }
}
