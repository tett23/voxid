//! `views/modals` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;

impl VoxidApp {
    /// Returns the drafts of the config profile dialog.
    #[must_use]
    pub const fn profile_form(&self) -> &ConfigProfileForm {
        &self.profile_form
    }

    /// Returns the drafts of the config profile dialog for integration tests to change.
    pub const fn profile_form_mut_for_test(&mut self) -> &mut ConfigProfileForm {
        &mut self.profile_form
    }

    #[must_use]
    pub const fn is_config_profile_menu_open(&self) -> bool {
        matches!(
            self.ui.context_menu(),
            Some(ContextMenuState::ConfigProfileMenu)
        )
    }

    pub fn close_config_profile_menu(&mut self) {
        if self.is_config_profile_menu_open() {
            self.ui.close_context_menu();
        }
    }

    pub fn toggle_config_profile_menu(&mut self) {
        if self.is_config_profile_menu_open() {
            self.close_config_profile_menu();
            return;
        }
        if !self.open_context_menu(ContextMenuState::ConfigProfileMenu) {
            return;
        }
        if let Some(bridge) = &mut self.bridge {
            bridge.refresh_config_profiles();
        }
    }

    pub fn open_config_profile_manage_modal(&mut self) {
        if !self.prepare_overlay_transition(OverlayState::ConfigProfileManage) {
            return;
        }
        self.profile_form.clear_error();
        if let Some(bridge) = &mut self.bridge {
            bridge.refresh_config_profiles();
        }
    }

    pub fn close_config_profile_manage_modal(&mut self) {
        self.close_overlay_of(OverlayKind::ConfigProfileManage);
    }

    pub fn save_active_config_profile(&mut self) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.save_active_config_profile() {
            Ok(_) => {
                self.profile_form.clear_error();
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn save_config_profile_as(
        &mut self,
        id: &str,
        name: &str,
        include_audio: bool,
        activate: bool,
        force: bool,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.save_config_profile_as(id, name, None, include_audio, activate, force) {
            Ok(_) => {
                self.profile_form.clear_error();
                self.last_error = None;
                self.profile_form.clear_inputs();
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn switch_config_profile(
        &mut self,
        id: &str,
        crossfade_ms: Option<f32>,
    ) -> Result<voxid::engine::ReconcilePlan, String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.switch_config_profile(id, crossfade_ms) {
            Ok(plan) => {
                self.sync_desired_from_bridge();
                self.close_config_profile_menu();
                self.profile_form.clear_error();
                self.last_error = None;
                self.refresh_group_sync_conflicts_on_load();
                Ok(plan)
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn duplicate_config_profile(
        &mut self,
        source_id: &str,
        target_id: &str,
        new_name: Option<&str>,
        force: bool,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.duplicate_config_profile(source_id, target_id, new_name, force) {
            Ok(_) => {
                self.profile_form.clear_error();
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn rename_config_profile(
        &mut self,
        old_id: &str,
        new_id: &str,
        new_name: Option<&str>,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.rename_config_profile(old_id, new_id, new_name) {
            Ok(_) => {
                self.profile_form.stop_rename();
                self.profile_form.clear_error();
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn delete_config_profile(&mut self, id: &str, fallback_inline: bool) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.delete_config_profile(id, fallback_inline) {
            Ok(()) => {
                self.profile_form.clear_error();
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn export_config_profile(
        &mut self,
        id: &str,
        output_path: &std::path::Path,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.export_config_profile(id, output_path) {
            Ok(_) => {
                self.profile_form.clear_error();
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn import_config_profile(
        &mut self,
        input_path: &std::path::Path,
        id_override: Option<&str>,
        name_override: Option<&str>,
        force: bool,
    ) -> Result<(), String> {
        let Some(bridge) = &mut self.bridge else {
            return Err("engine bridge is unavailable".to_string());
        };
        match bridge.import_config_profile(input_path, id_override, name_override, force) {
            Ok(_) => {
                self.profile_form.clear_error();
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.profile_form.fail(msg.clone());
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub(in crate::app) fn render_config_profile_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let profiles = self
            .bridge
            .as_ref()
            .map(|b| b.config_profiles().to_vec())
            .unwrap_or_default();
        let active_id = self
            .bridge
            .as_ref()
            .and_then(|b| b.active_config_profile_id().map(ToString::to_string));

        let mut menu = ContextMenuFrame::new("config-profile-menu", 280.0, 44.0)
            .min_width_px(220.0)
            .padding_px(8.0)
            .bg_color(BG_PANEL)
            .border_color(BORDER_SUBTLE);

        if profiles.is_empty() {
            menu = menu.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("No saved configuration profiles"),
            );
        } else {
            for profile in profiles {
                let pid = profile.id.clone();
                let is_active = active_id.as_deref() == Some(pid.as_str());
                let label = if is_active {
                    format!("{} ({}) [active]", profile.name, profile.id)
                } else {
                    format!("{} ({})", profile.name, profile.id)
                };
                let pid_click = pid.clone();
                let pid_dbg = pid.clone();
                menu = menu.child(
                    pill_button(
                        SharedString::from(format!("config-profile-switch-{pid}")),
                        label,
                        is_active,
                    )
                    .debug_selector(move || format!("config-profile-switch-{pid_dbg}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.switch_config_profile(&pid_click, None);
                        cx.notify();
                    })),
                );
            }
        }

        if active_id.is_some() {
            menu = menu.child(
                pill_button("config-profile-save", "Save", false)
                    .debug_selector(|| "config-profile-save".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.save_active_config_profile();
                        this.close_config_profile_menu();
                        cx.notify();
                    })),
            );
        }

        menu = menu
            .child(
                pill_button("config-profile-save-as", "Save As...", false)
                    .debug_selector(|| "config-profile-save-as".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_config_profile_manage_modal();
                        cx.notify();
                    })),
            )
            .child(
                pill_button("config-profile-manage", "Manage...", false)
                    .debug_selector(|| "config-profile-manage".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_config_profile_manage_modal();
                        cx.notify();
                    })),
            );

        menu
    }

    pub(in crate::app) fn render_config_profile_manage_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let profiles = self
            .bridge
            .as_ref()
            .map(|b| b.config_profiles().to_vec())
            .unwrap_or_default();
        let active_id = self
            .bridge
            .as_ref()
            .and_then(|b| b.active_config_profile_id().map(ToString::to_string));

        let mut list = div().flex().flex_col().gap_1();
        for profile in profiles {
            let pid = profile.id.clone();
            let is_active = active_id.as_deref() == Some(pid.as_str());
            let dup_id = pid.clone();
            let del_id = pid.clone();
            let ren_id = pid.clone();
            let sw_id = pid.clone();
            let fallback_inline = self.profile_form.falls_back_inline();
            let row_id = format!("config-profile-row-{pid}");
            let row_dbg = row_id.clone();
            let sw_btn_id = format!("config-profile-modal-switch-{pid}");
            let dup_btn_id = format!("config-profile-modal-dup-{pid}");
            let ren_btn_id = format!("config-profile-modal-rename-{pid}");
            let del_btn_id = format!("config-profile-modal-delete-{pid}");

            list = list.child(
                div()
                    .id(SharedString::from(row_id))
                    .debug_selector(move || row_dbg.clone())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(if is_active {
                        rgb(ACCENT_BLUE)
                    } else {
                        rgb(BORDER_SUBTLE)
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(format!("{} ({})", profile.name, profile.id)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                pill_button(SharedString::from(sw_btn_id), "Switch", is_active)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.switch_config_profile(&sw_id, None);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(SharedString::from(dup_btn_id), "Duplicate", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let target = format!("{dup_id}-copy");
                                        let _ = this.duplicate_config_profile(
                                            &dup_id, &target, None, false,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(SharedString::from(ren_btn_id), "Rename", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.profile_form.start_rename(ren_id.clone());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pill_button(SharedString::from(del_btn_id), "Delete", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ =
                                            this.delete_config_profile(&del_id, fallback_inline);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        let (vp_w, vp_h) = self.layout.last_viewport_size();
        ModalFrame::new(ModalFrameSpec {
            backdrop_id: "config-profile-manage-backdrop",
            card_id: "config-profile-manage-modal",
            width_px: 560.0,
            max_height_px: None,
            border_color: BORDER_SUBTLE,
        })
        .aria_label("Manage Configuration Profiles")
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.config_profile_manage)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.config_profile_manage.clone();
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
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Manage Configuration Profiles"),
                )
                .child(
                    pill_button("config-profile-manage-close", "Close", false)
                        .debug_selector(|| "config-profile-manage-close".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_config_profile_manage_modal();
                            cx.notify();
                        })),
                ),
        )
        .when_some(
            self.profile_form.error().map(str::to_string),
            |card, err| {
                card.child(
                    div()
                        .id("config-profile-error")
                        .debug_selector(|| "config-profile-error".to_string())
                        .text_xs()
                        .text_color(rgb(ACCENT_RED))
                        .child(err),
                )
            },
        )
        .child(list)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    pill_button(
                        "config-profile-toggle-audio",
                        if self.profile_form.includes_audio() {
                            "Include Audio: ON"
                        } else {
                            "Include Audio: OFF"
                        },
                        self.profile_form.includes_audio(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.profile_form.toggle_include_audio();
                        cx.notify();
                    })),
                )
                .child(
                    pill_button(
                        "config-profile-toggle-fallback",
                        if self.profile_form.falls_back_inline() {
                            "Delete Fallback Inline: ON"
                        } else {
                            "Delete Fallback Inline: OFF"
                        },
                        self.profile_form.falls_back_inline(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.profile_form.toggle_fallback_inline();
                        cx.notify();
                    })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    pill_button(
                        "config-profile-chain-export",
                        "Export Shareable TOML",
                        false,
                    )
                    .debug_selector(|| "config-profile-chain-export".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_chain_export_modal();
                        cx.notify();
                    })),
                )
                .child(
                    pill_button(
                        "config-profile-chain-import",
                        "Import Shareable TOML",
                        false,
                    )
                    .debug_selector(|| "config-profile-chain-import".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_chain_import_modal();
                        cx.notify();
                    })),
                ),
        )
    }

    pub(in crate::app) fn render_restart_confirmation_modal(
        &self,
        confirm: crate::tray::RestartConfirmationState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let elapsed_sec = confirm.recording_elapsed_ms / 1000;
        let mins = elapsed_sec / 60;
        let secs = elapsed_sec % 60;
        let (vp_w, vp_h) = self.layout.last_viewport_size();
        ConfirmDialogFrame::new(
            ModalFrameSpec {
                backdrop_id: "restart-confirm-backdrop",
                card_id: "restart-confirm-card",
                width_px: 380.0,
                max_height_px: None,
                border_color: ACCENT_AMBER,
            },
            "Restart Daemon While Recording?",
        )
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.restart_confirmation)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.restart_confirmation.clone();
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
        .body(format!(
            "Recording is currently active ({mins:02}:{secs:02}). Restarting the daemon will stop the active recording."
        ))
        .action(
            pill_button("restart-confirm-cancel-btn", "Cancel", false).on_click(cx.listener(
                |this, _, _, cx| {
                    this.cancel_restart_daemon();
                    cx.notify();
                },
            )),
        )
        .action(
            pill_button("restart-confirm-proceed-btn", "Restart Daemon", true).on_click(
                cx.listener(|this, _, _, cx| {
                    let _ = this.confirm_restart_daemon();
                    cx.notify();
                }),
            ),
        )
    }

    pub(in crate::app) fn render_force_restart_confirmation_modal(
        &self,
        confirm: crate::tray::ForceRestartConfirmationState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use crate::tray::ForceRestartConfirmationState as Prompt;

        let (vp_w, vp_h) = self.layout.last_viewport_size();
        ConfirmDialogFrame::new(
            ModalFrameSpec {
                backdrop_id: "force-restart-confirm-backdrop",
                card_id: "force-restart-confirm-card",
                width_px: 380.0,
                max_height_px: None,
                border_color: ACCENT_AMBER,
            },
            Prompt::TITLE,
        )
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.force_restart_confirmation)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.force_restart_confirmation.clone();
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
        .body(confirm.message())
        .action(
            pill_button(
                "force-restart-confirm-cancel-btn",
                Prompt::CANCEL_LABEL,
                false,
            )
            .debug_selector(|| "force-restart-confirm-cancel-btn".to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this.cancel_force_restart();
                cx.notify();
            })),
        )
        .action(
            pill_button_danger("force-restart-confirm-proceed-btn", Prompt::PROCEED_LABEL)
                .debug_selector(|| "force-restart-confirm-proceed-btn".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.confirm_force_restart();
                    cx.notify();
                })),
        )
    }

    pub(in crate::app) fn render_gui_restart_confirmation_modal(
        &self,
        plan: crate::quit_guard::GuiRestartConfirmationPlan,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (vp_w, vp_h) = self.layout.last_viewport_size();
        ConfirmDialogFrame::new(
            ModalFrameSpec {
                backdrop_id: "gui-restart-confirm-backdrop",
                card_id: "gui-restart-confirm-card",
                width_px: 380.0,
                max_height_px: None,
                border_color: ACCENT_AMBER,
            },
            plan.title,
        )
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.gui_restart_confirmation)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.gui_restart_confirmation.clone();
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
        .body(plan.message)
        .action(
            pill_button("gui-restart-confirm-cancel-btn", plan.cancel_label, false).on_click(
                cx.listener(|this, _, _, cx| {
                    let _ = this.cancel_gui_restart();
                    cx.notify();
                }),
            ),
        )
        .action(
            pill_button("gui-restart-confirm-proceed-btn", plan.proceed_label, true).on_click(
                cx.listener(|this, _, _, cx| {
                    #[cfg(not(target_family = "wasm"))]
                    {
                        let mut launcher = crate::gui_restart::OsGuiRestartLauncher;
                        if this.confirm_gui_restart(&mut launcher) {
                            cx.quit();
                            return;
                        }
                    }
                    #[cfg(target_family = "wasm")]
                    {
                        let _ = this.cancel_gui_restart();
                    }
                    cx.notify();
                }),
            ),
        )
    }

    pub(in crate::app) fn render_quit_confirmation_modal(
        &self,
        confirm: QuitConfirmationState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let plan = confirm.plan;
        let message_lines: Vec<String> = plan
            .message
            .lines()
            .map(std::string::ToString::to_string)
            .collect();
        let (vp_w, vp_h) = self.layout.last_viewport_size();
        let mut dialog = ConfirmDialogFrame::new(
            ModalFrameSpec {
                backdrop_id: "quit-confirm-backdrop",
                card_id: "quit-confirm-card",
                width_px: 540.0,
                max_height_px: None,
                border_color: ACCENT_AMBER,
            },
            plan.title,
        )
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.quit_confirmation)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.quit_confirmation.clone();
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
        .body_lines(message_lines)
        .action(
            pill_button("quit-confirm-cancel-btn", plan.cancel_label, false).on_click(cx.listener(
                |this, _, _, cx| {
                    this.resolve_quit_confirmation(QuitConfirmationChoice::Cancel);
                    cx.notify();
                },
            )),
        );
        if let Some(keep_label) = plan.keep_running_label {
            dialog = dialog.action(
                pill_button("quit-confirm-keep-btn", keep_label, false).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let QuitRequestOutcome::ProceedQuit(mode) = this
                            .resolve_quit_confirmation(
                                QuitConfirmationChoice::QuitKeepDaemonRunning,
                            )
                        {
                            let _ = quit_controller::execute_quit_target_mode(
                                mode,
                                this.resident.is_tray_active(),
                                cx,
                            );
                        }
                        cx.notify();
                    },
                )),
            );
        }
        dialog.action(
            pill_button_danger("quit-confirm-stop-btn", plan.stop_and_quit_label).on_click(
                cx.listener(|this, _, _, cx| {
                    if let QuitRequestOutcome::ProceedQuit(mode) =
                        this.resolve_quit_confirmation(QuitConfirmationChoice::StopActiveAndQuit)
                    {
                        let _ = quit_controller::execute_quit_target_mode(
                            mode,
                            this.resident.is_tray_active(),
                            cx,
                        );
                    }
                    cx.notify();
                }),
            ),
        )
    }

    pub(in crate::app) fn render_consent_modal(
        &self,
        prompt: &ConsentPromptState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (vp_w, vp_h) = self.layout.last_viewport_size();
        let mut dialog = ConfirmDialogFrame::new(
            ModalFrameSpec {
                backdrop_id: "consent-modal-backdrop",
                card_id: "consent-modal-card",
                width_px: 380.0,
                max_height_px: None,
                border_color: ACCENT_RED,
            },
            prompt.title.clone(),
        )
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.consent)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.consent.clone();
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
        .body(prompt.message.clone());

        if let ConsentAction::UninstallApplication { remove_user_data } = prompt.action {
            let box_marker = if remove_user_data { "[x]" } else { "[ ]" };
            let checkbox = div()
                .id("consent-remove-user-data-checkbox")
                .debug_selector(|| "consent-remove-user-data-checkbox".to_string())
                .cursor_pointer()
                .w_full()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if remove_user_data {
                    ACCENT_RED
                } else {
                    BORDER_SUBTLE
                }))
                .bg(rgb(BG_TRACK))
                .flex()
                .items_start()
                .gap_2()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_uninstall_remove_user_data();
                    cx.notify();
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(if remove_user_data {
                            ACCENT_RED
                        } else {
                            TEXT_MUTED
                        }))
                        .child(box_marker),
                )
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Also delete my settings, voice/config profiles, and Voxid-managed audio assets"),
                );
            dialog = dialog.checkbox(checkbox);
        }

        dialog
            .action(
                pill_button("consent-cancel-btn", prompt.cancel_label.clone(), false)
                    .debug_selector(|| "consent-cancel-btn".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_consent_prompt();
                        cx.notify();
                    })),
            )
            .action(
                pill_button_danger("consent-confirm-btn", prompt.confirm_label.clone())
                    .debug_selector(|| "consent-confirm-btn".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_consent_prompt();
                        cx.notify();
                    })),
            )
    }

    pub(in crate::app) fn render_onboarding_wizard_modal(
        &self,
        wizard: &OnboardingWizardState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (vp_w, vp_h) = self.layout.last_viewport_size();
        let (title, body_text, next_label) = match wizard.step {
            OnboardingStep::WelcomeAndDriver => (
                "Welcome to Voxid",
                match self.driver.platform() {
                    Platform::MacOs => {
                        "Set up the virtual audio driver to route audio to OBS Studio and other apps. No terminal steps are required."
                    }
                    Platform::Windows => {
                        "Complete virtual audio driver setup to expose Voxid devices in Windows audio settings. No console window is required."
                    }
                    Platform::Linux | Platform::Other => {
                        "Voxid uses your user PipeWire session for dynamic virtual audio devices. Start PipeWire if unavailable and refresh."
                    }
                }
                .to_string(),
                "Continue",
            ),
            OnboardingStep::ResidentDaemonOption => (
                "Background Audio Engine",
                if wizard.install_daemon {
                    "User-level background startup is enabled for your login session."
                } else {
                    "You can optionally keep the Voxid audio engine running in the background for your user account."
                }
                .to_string(),
                "Next",
            ),
            OnboardingStep::HealthCheckResult => {
                let summary = match &wizard.health_report {
                    Some(report) if report.virtual_io_ready => {
                        "Virtual audio I/O is ready. You can start routing audio right away."
                    }
                    Some(_) => {
                        "Setup can continue in degraded mode. Check Settings -> Driver or Settings -> Advanced for details."
                    }
                    None => {
                        "Finish setup now. You can revisit audio driver status at any time in Settings -> Driver."
                    }
                };
                ("Setup Summary", summary.to_string(), "Finish")
            }
        };

        let mut dialog = ConfirmDialogFrame::new(
            ModalFrameSpec {
                backdrop_id: "onboarding-wizard-backdrop",
                card_id: "onboarding-wizard-card",
                width_px: 440.0,
                max_height_px: None,
                border_color: BORDER_SUBTLE,
            },
            title,
        )
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.onboarding_wizard)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.onboarding_wizard.clone();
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
        .body(body_text);

        if wizard.step == OnboardingStep::ResidentDaemonOption {
            let marker = if wizard.install_daemon { "[x]" } else { "[ ]" };
            let toggle = div()
                .id("onboarding-daemon-toggle")
                .debug_selector(|| "onboarding-daemon-toggle".to_string())
                .cursor_pointer()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_TRACK))
                .flex()
                .items_center()
                .gap_2()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_onboarding_install_daemon();
                    cx.notify();
                }))
                .child(div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(marker))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Start background audio engine automatically on login"),
                );
            dialog = dialog.checkbox(toggle);
        }

        dialog
            .action(
                pill_button("onboarding-skip-btn", "Skip", false)
                    .debug_selector(|| "onboarding-skip-btn".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.skip_onboarding_wizard();
                        cx.notify();
                    })),
            )
            .action(
                pill_button("onboarding-next-btn", next_label, true)
                    .debug_selector(|| "onboarding-next-btn".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advance_onboarding_step();
                        cx.notify();
                    })),
            )
    }
}
