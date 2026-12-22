//! `views/group_sync_conflict_modal` submodule of `VoxidApp` (root ADR 0196).

use std::collections::BTreeMap;

use voxid::group_sync::{
    ConflictResolution, GroupConflictResolutionPlan, GroupSnapshotSummary, GroupSyncConflictKind,
    detect_group_sync_conflicts, resolve_group_sync_conflicts,
};

use crate::app::*;
use crate::ui::{ButtonVariant, ICON_SIZE_MD_PX, button};

fn default_choice_for_kind(kind: GroupSyncConflictKind) -> ConflictResolution {
    match kind {
        GroupSyncConflictKind::IdCollisionWithDspGroup
        | GroupSyncConflictKind::DuplicateGroupName => {
            ConflictResolution::ReassignCollidingDspOrNodeGroup
        }
        _ => ConflictResolution::UseSidebar,
    }
}

fn format_group_snapshot(summary: Option<&GroupSnapshotSummary>) -> String {
    let Some(s) = summary else {
        return "-".to_string();
    };
    let enabled = match s.enabled {
        Some(true) => "ON",
        Some(false) => "OFF",
        None => "-",
    };
    let members = if !s.node_ids.is_empty() {
        format!("nodes=[{}]", s.node_ids.join(", "))
    } else if !s.member_device_ids.is_empty() {
        format!("devices=[{}]", s.member_device_ids.join(", "))
    } else {
        "empty".to_string()
    };
    format!("{} ({}) [{}] {}", s.id, s.name, enabled, members)
}

impl VoxidApp {
    /// Returns the number of currently unresolved endpoint group sync conflicts in `desired_config`.
    #[must_use]
    pub fn group_sync_conflict_count(&self) -> usize {
        detect_group_sync_conflicts(&self.desired_config).len()
    }

    /// Re-evaluates endpoint group conflicts after startup, profile switch, or external reload.
    /// Never overwrites `desired_config`; opens `OverlayState::GroupSyncConflict` when conflicts exist.
    pub fn refresh_group_sync_conflicts_on_load(&mut self) {
        let conflicts = detect_group_sync_conflicts(&self.desired_config);
        if conflicts.is_empty() {
            if self.group_sync_conflict_modal.is_some() {
                self.close_group_sync_conflict_modal();
            }
            return;
        }
        let mut choices = BTreeMap::new();
        for c in &conflicts {
            choices.insert(c.conflict_id.clone(), default_choice_for_kind(c.kind));
        }
        let modal_state = GroupSyncConflictModalState {
            conflicts,
            per_conflict_choices: choices,
            error: None,
        };
        if self.prepare_overlay_transition(OverlayState::GroupSyncConflict(modal_state.clone())) {
            self.group_sync_conflict_modal = Some(modal_state);
        }
    }

    /// Opens or re-opens the endpoint group conflict resolution modal from current `desired_config`.
    pub fn open_group_sync_conflict_modal(&mut self) {
        let conflicts = detect_group_sync_conflicts(&self.desired_config);
        let mut choices = BTreeMap::new();
        for c in &conflicts {
            let existing = self
                .group_sync_conflict_modal
                .as_ref()
                .and_then(|m| m.per_conflict_choices.get(&c.conflict_id).copied());
            choices.insert(
                c.conflict_id.clone(),
                existing.unwrap_or_else(|| default_choice_for_kind(c.kind)),
            );
        }
        let modal_state = GroupSyncConflictModalState {
            conflicts,
            per_conflict_choices: choices,
            error: None,
        };
        if self.prepare_overlay_transition(OverlayState::GroupSyncConflict(modal_state.clone())) {
            self.group_sync_conflict_modal = Some(modal_state);
        }
    }

    /// Temporarily dismisses the conflict resolution modal without modifying `desired_config`.
    /// The top-bar badge remains visible as long as conflicts persist.
    pub fn close_group_sync_conflict_modal(&mut self) {
        self.group_sync_conflict_modal = None;
        if matches!(self.ui.overlay, OverlayState::GroupSyncConflict(_)) {
            self.ui.close_overlay();
        }
    }

    /// Updates a single row's resolution choice inside the conflict resolution modal.
    pub fn set_group_sync_conflict_choice(
        &mut self,
        conflict_id: &str,
        choice: ConflictResolution,
    ) {
        if let Some(ref mut modal) = self.group_sync_conflict_modal {
            modal
                .per_conflict_choices
                .insert(conflict_id.to_string(), choice);
        }
    }

    /// Applies a single row's resolution immediately as an Undo-able transaction,
    /// saves `config.toml`, and removes any resolved conflict rows from the modal.
    /// Closes the modal automatically when no conflicts remain.
    pub fn apply_single_group_sync_conflict(
        &mut self,
        conflict_id: &str,
        resolution: ConflictResolution,
    ) -> bool {
        let ok = self.dispatch_with_undo(
            crate::state_actions::StateAction::ResolveSingleGroupSyncConflict {
                conflict_id: conflict_id.to_string(),
                resolution,
            },
        );
        if !ok {
            if let Some(ref mut modal) = self.group_sync_conflict_modal {
                modal.error = self.last_error.clone();
            }
            return false;
        }
        let _ = self.dispatch_effect(BridgeEffect::SaveConfigNow);
        let remaining = detect_group_sync_conflicts(&self.desired_config);
        if remaining.is_empty() {
            self.close_group_sync_conflict_modal();
            self.last_error = None;
        } else {
            let mut choices = BTreeMap::new();
            for c in &remaining {
                choices.insert(c.conflict_id.clone(), default_choice_for_kind(c.kind));
            }
            let modal_state = GroupSyncConflictModalState {
                conflicts: remaining,
                per_conflict_choices: choices,
                error: None,
            };
            self.group_sync_conflict_modal = Some(modal_state.clone());
            if matches!(self.ui.overlay, OverlayState::GroupSyncConflict(_)) {
                self.ui.overlay = OverlayState::GroupSyncConflict(modal_state);
            }
            self.last_error = None;
        }
        true
    }

    /// Applies `plan` as a single Undo-able transaction and immediately saves `config.toml`.
    pub fn apply_group_sync_resolution(&mut self, plan: GroupConflictResolutionPlan) -> bool {
        let resolved = match resolve_group_sync_conflicts(&self.desired_config, &plan) {
            Ok(cfg) => cfg,
            Err(err) => {
                let msg = err.to_string();
                if let Some(ref mut modal) = self.group_sync_conflict_modal {
                    modal.error = Some(msg.clone());
                }
                self.last_error = Some(msg);
                return false;
            }
        };
        debug_assert!(detect_group_sync_conflicts(&resolved).is_empty());
        if !detect_group_sync_conflicts(&resolved).is_empty() {
            let msg = "unresolved group sync conflicts remain after resolution".to_string();
            if let Some(ref mut modal) = self.group_sync_conflict_modal {
                modal.error = Some(msg.clone());
            }
            self.last_error = Some(msg);
            return false;
        }
        let ok = self.dispatch_with_undo(
            crate::state_actions::StateAction::ResolveGroupSyncConflicts {
                resolved_config: Box::new(resolved),
            },
        );
        if ok {
            let _ = self.dispatch_effect(BridgeEffect::SaveConfigNow);
            self.close_group_sync_conflict_modal();
            self.last_error = None;
        } else if let Some(ref mut modal) = self.group_sync_conflict_modal {
            modal.error = self.last_error.clone();
        }
        ok
    }

    pub(in crate::app) fn render_group_sync_conflict_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let modal = self.group_sync_conflict_modal.clone().unwrap_or_default();
        let conflict_count = modal.conflicts.len();
        let (vp_w, vp_h) = self.layout.last_viewport_size();
        let narrow = vp_w < crate::ui::tokens::SHELL_NARROW_REFLOW_BREAKPOINT_PX;

        let header_row = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .text_xs()
            .text_color(rgb(TEXT_MUTED))
            .child(div().w(px(120.0)).flex_shrink_0().child("種別"))
            .child(div().flex_1().min_w_0().child("サイドバー側"))
            .child(div().flex_1().min_w_0().child("ノードエディタ側"))
            .child(
                div()
                    .w(px(120.0))
                    .flex_shrink_0()
                    .child("波形影響 (Enabled)"),
            )
            .child(div().w(px(170.0)).flex_shrink_0().child("項目選択"));

        let mut rows = div().flex().flex_col().gap_1();

        for (idx, conflict) in modal.conflicts.iter().enumerate() {
            let cid = conflict.conflict_id.clone();
            let waveform_impact = if conflict.affected_waveform_channels.is_empty() {
                "-".to_string()
            } else {
                conflict.affected_waveform_channels.join(", ")
            };
            let sidebar_text = format_group_snapshot(conflict.sidebar_group.as_ref());
            let node_text = format_group_snapshot(conflict.node_group.as_ref());

            let cid_sidebar = cid.clone();
            let cid_node = cid.clone();
            let cid_reassign = cid.clone();
            let is_collision = matches!(
                conflict.kind,
                GroupSyncConflictKind::IdCollisionWithDspGroup
                    | GroupSyncConflictKind::DuplicateGroupName
            );

            rows = rows.child(
                div()
                    .id(SharedString::from(format!("group-sync-row-{idx}")))
                    .debug_selector(move || format!("group-sync-row-{idx}"))
                    .flex()
                    .when(narrow, |el| el.flex_col())
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded_sm()
                    .bg(rgb(BG_WINDOW))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .text_xs()
                    .child(
                        div()
                            .when(!narrow, |el| el.w(px(120.0)).flex_shrink_0())
                            .when(narrow, |el| el.w_full().min_w_0())
                            .text_color(rgb(TEXT_WARN))
                            .child(conflict.kind.label()),
                    )
                    .child(
                        div()
                            .when(!narrow, |el| el.flex_1().min_w_0())
                            .when(narrow, |el| el.w_full().min_w_0())
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(sidebar_text),
                    )
                    .child(
                        div()
                            .when(!narrow, |el| el.flex_1().min_w_0())
                            .when(narrow, |el| el.w_full().min_w_0())
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(node_text),
                    )
                    .child(
                        div()
                            .when(!narrow, |el| el.w(px(120.0)).flex_shrink_0())
                            .when(narrow, |el| el.w_full().min_w_0())
                            .text_color(rgb(TEXT_MUTED))
                            .child(waveform_impact),
                    )
                    .child(
                        div()
                            .when(!narrow, |el| el.w(px(170.0)).flex_shrink_0())
                            .when(narrow, |el| el.w_full().min_w_0())
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .when(is_collision, |el| {
                                el.child(
                                    button(
                                        format!("group-sync-choice-reassign-{idx}"),
                                        "再採番",
                                        ButtonVariant::Secondary,
                                    )
                                    .debug_selector(move || {
                                        format!("group-sync-choice-reassign-{idx}")
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.apply_single_group_sync_conflict(
                                                &cid_reassign,
                                                ConflictResolution::ReassignCollidingDspOrNodeGroup,
                                            );
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .when(!is_collision, |el| {
                                el.child(
                                    button(
                                        format!("group-sync-choice-sidebar-{idx}"),
                                        "Sidebar",
                                        ButtonVariant::Secondary,
                                    )
                                    .debug_selector(move || {
                                        format!("group-sync-choice-sidebar-{idx}")
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.apply_single_group_sync_conflict(
                                                &cid_sidebar,
                                                ConflictResolution::UseSidebar,
                                            );
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    button(
                                        format!("group-sync-choice-node-{idx}"),
                                        "Node",
                                        ButtonVariant::Secondary,
                                    )
                                    .debug_selector(move || format!("group-sync-choice-node-{idx}"))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.apply_single_group_sync_conflict(
                                                &cid_node,
                                                ConflictResolution::UseNodeEditor,
                                            );
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    ),
            );
        }

        ModalFrame::new(ModalFrameSpec {
            backdrop_id: "group-sync-conflict-backdrop",
            card_id: "group-sync-conflict-modal",
            width_px: 760.0,
            max_height_px: Some(680.0),
            border_color: ACCENT_AMBER,
        })
        .aria_label(format!(
            "グループ設定の不整合を検出 ({conflict_count} 件)"
        ))
        .card_max_width_px(880.0)
        .viewport_size(vp_w, vp_h)
        .on_backdrop_mouse_down(cx.listener(|this, _, _, cx| {
            this.close_group_sync_conflict_modal();
            cx.notify();
        }))
        .card_focus(&self.modal_focus.group_sync_conflict)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.group_sync_conflict.clone();
            if this.handle_modal_card_tab_key(ev, &card, window, cx) {
                return;
            }
            if ev.keystroke.key.as_str() == "escape"
                && this.handle_escape_key() != EscapeOutcome::None
            {
                cx.notify();
                cx.stop_propagation();
            }
        }))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(render_svg_icon(IconKind::Warning, ICON_SIZE_MD_PX, TEXT_WARN))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(
                                    div()
                                        .id("group-sync-conflict-headline")
                                        .debug_selector(|| {
                                            "group-sync-conflict-headline".to_string()
                                        })
                                        .text_sm()
                                        .text_color(rgb(TEXT_WARN))
                                        .child(format!(
                                            "グループ設定の不整合を検出 ({conflict_count} 件)"
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child("サイドバーとノードエディタの齟齬を解消する方針を選んでください。"),
                                ),
                        ),
                )
                .child(
                    small_icon_toggle(
                        "group-sync-conflict-close",
                        render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                        "Close Conflict Dialog",
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_group_sync_conflict_modal();
                        cx.notify();
                    })),
                ),
        )
        .when_some(modal.error, |col, err| {
            col.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(BG_WARN_SURFACE))
                    .border_1()
                    .border_color(rgb(ACCENT_RED))
                    .text_xs()
                    .text_color(rgb(ACCENT_RED))
                    .child(err),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .when(!narrow, |col| col.child(header_row))
                .child(
                    div()
                        .id("group-sync-conflict-rows-scroll")
                        .debug_selector(|| "group-sync-conflict-rows-scroll".to_string())
                        .flex_1()
                        .min_h(px(0.0))
                        .max_h(px(440.0))
                        .overflow_y_scroll()
                        .pr_1()
                        .child(rows),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_2()
                .pt_2()
                .child(
                    button(
                        "group-sync-dismiss-later",
                        "後で解消する",
                        ButtonVariant::Ghost,
                    )
                    .debug_selector(|| "group-sync-dismiss-later".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_group_sync_conflict_modal();
                        cx.notify();
                    })),
                )
                .child(
                    button(
                        "group-sync-apply-node-editor",
                        "ノードエディタ側を正本として反映",
                        ButtonVariant::Secondary,
                    )
                    .debug_selector(|| "group-sync-apply-node-editor".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.apply_group_sync_resolution(
                            GroupConflictResolutionPlan::ApplyNodeEditorAsSource,
                        );
                        cx.notify();
                    })),
                )
                .child(
                    button(
                        "group-sync-apply-sidebar",
                        "サイドバーを正本として同期",
                        ButtonVariant::Primary,
                    )
                    .debug_selector(|| "group-sync-apply-sidebar".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.apply_group_sync_resolution(
                            GroupConflictResolutionPlan::ApplySidebarAsSource,
                        );
                        cx.notify();
                    })),
                ),
        )
    }
}
