//! `VoxidApp` adapters that connect [`DriverSetup`] to the bridge, the loading tracker, and the
//! diagnosis (root ADR 0240).

use super::*;

impl VoxidApp {
    /// Returns the driver state.
    #[must_use]
    pub const fn driver(&self) -> &DriverSetup {
        &self.driver
    }

    /// Returns the driver state for integration tests to change.
    pub const fn driver_mut_for_test(&mut self) -> &mut DriverSetup {
        &mut self.driver
    }

    /// Overrides `os_settings_supported` for automated tests (ADR 0197).
    pub fn set_os_settings_supported_for_test(&mut self, supported: Option<bool>) {
        self.driver
            .override_os_settings_supported_for_test(supported);
    }

    /// Returns whether OS privacy settings panes can be opened in the current environment (ADR 0197).
    #[must_use]
    pub fn is_os_settings_supported(&self) -> bool {
        if let Some(override_val) = self.driver.os_settings_supported_override() {
            return override_val;
        }
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::os_settings_supported)
    }

    pub fn refresh_preflight(&mut self) {
        if let Some(bridge) = &self.bridge {
            self.driver
                .refresh(bridge.driver_status(), bridge.refresh_preflight());
        }
    }

    /// ドライバ導入または更新の非同期処理が進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_driver_install_in_progress(&self) -> bool {
        self.driver.is_installing()
    }

    /// ドライバアンインストールの非同期処理が進行中であるとき `true` を返す (ADR 0189)。
    #[must_use]
    pub fn is_driver_uninstall_in_progress(&self) -> bool {
        self.driver.is_uninstalling()
    }

    /// ドライバの導入・更新・アンインストールのいずれかが進行中であるとき `true` を返す (ADR 0189)。
    #[must_use]
    pub fn is_driver_operation_in_progress(&self) -> bool {
        self.is_driver_install_in_progress() || self.is_driver_uninstall_in_progress()
    }

    /// 完了した非同期ドライバ導入の結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_driver_install(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(done) = self.driver.poll_install() else {
                return false;
            };
            if let Some(op_id) = done.op_id {
                self.state.loading_tracker.finish(op_id);
            }
            let Some(outcome) = done.outcome else {
                self.refresh_preflight();
                return true;
            };
            self.apply_driver_install_outcome(outcome);
            if matches!(
                self.degraded_diagnosis_modal.active_action,
                Some(DegradedAction::InstallDriver | DegradedAction::UpdateDriver)
            ) {
                self.degraded_diagnosis_modal.active_action = None;
                self.degraded_diagnosis_modal.feedback =
                    Some(self.driver_operation_feedback("Driver operation completed."));
            }
            true
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// 完了した非同期ドライバアンインストールの結果を回収し、UI 更新が必要なら `true` を返す (ADR 0189)。
    pub(crate) fn poll_driver_uninstall(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(done) = self.driver.poll_uninstall() else {
                return false;
            };
            if let Some(op_id) = done.op_id {
                self.state.loading_tracker.finish(op_id);
            }
            match done.outcome {
                Some(outcome) => self.apply_driver_uninstall_outcome(outcome),
                None => self.refresh_preflight(),
            }
            true
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Diagnosis feedback of an operation that leaves a status message only when it failed.
    pub(super) fn driver_operation_feedback(&self, success: &str) -> DegradedRecoveryFeedback {
        match self.driver.status_message() {
            Some(message) => DegradedRecoveryFeedback::Failed {
                message: message.to_string(),
            },
            None => DegradedRecoveryFeedback::Succeeded {
                message: success.to_string(),
            },
        }
    }

    /// `GuiDriverInstallOutcome` に応じて状態メッセージ、`last_error`、およびプリフライトを更新する。
    fn apply_driver_install_outcome(&mut self, outcome: GuiDriverInstallOutcome) {
        if self.driver.record_install_outcome(outcome) {
            self.restart_io_after_driver_change();
        }
        self.refresh_preflight();
    }

    /// `GuiDriverUninstallOutcome` に応じて状態メッセージとプリフライトを更新する (ADR 0189)。
    fn apply_driver_uninstall_outcome(&mut self, outcome: GuiDriverUninstallOutcome) {
        if self.driver.record_uninstall_outcome(outcome) {
            self.restart_io_after_driver_change();
        }
        self.refresh_preflight();
    }

    fn restart_io_after_driver_change(&mut self) {
        self.last_error = None;
        if let Some(bridge) = &mut self.bridge {
            bridge.restart_io_driver_async();
        }
    }

    /// Opens the in-app confirmation modal before uninstalling the native driver (ADR 0189).
    pub fn request_uninstall_driver_consent(&mut self) {
        if self.is_driver_operation_in_progress() || !self.can_open_non_confirmation_overlay() {
            return;
        }
        let prompt = ConsentPromptState::uninstall_driver_for(self.driver.platform());
        if !self.show_settings_panel {
            self.clear_other_overlays_for(OverlayKind::Consent);
        } else {
            // Preserve Settings -> Driver underneath the uninstall consent prompt (ADR 0189 / 0191).
            self.close_all_context_menus();
            self.close_picker();
        }
        self.state.consent_prompt = Some(prompt.clone());
        self.ui.open_overlay(OverlayState::Consent(prompt));
    }

    /// Opens the integrated application uninstall confirmation modal from Settings -> Advanced (root ADR 0202).
    pub fn request_uninstall_application_consent(&mut self) {
        if self.is_driver_operation_in_progress() || !self.can_open_non_confirmation_overlay() {
            return;
        }
        let recording_active = self.state.audio_status.recording_active;
        let prompt = ConsentPromptState::uninstall_application(
            self.driver.platform(),
            recording_active,
            false,
        );
        if !self.show_settings_panel {
            self.clear_other_overlays_for(OverlayKind::Consent);
        } else {
            self.close_all_context_menus();
            self.close_picker();
        }
        self.state.consent_prompt = Some(prompt.clone());
        self.ui.open_overlay(OverlayState::Consent(prompt));
    }

    /// Triggers the integrated uninstall flow with user-data retention policy (root ADR 0202).
    pub fn handle_uninstall_application(&mut self, remove_user_data: bool) {
        let msg = if remove_user_data {
            "Uninstall plan prepared (app, driver, daemon, runtime files, and Voxid-managed user data). Downloads and custom recording folders are protected."
        } else {
            "Uninstall plan prepared (app, driver, daemon, and runtime files). Your settings, profiles, and recordings are preserved."
        };
        self.driver.report(msg);
    }

    pub(super) fn persist_onboarding_marker(&mut self, completed: bool, skipped: bool) {
        #[cfg(not(target_family = "wasm"))]
        if let Some(config_path) = self.bridge.as_ref().map(|b| b.config_path().to_path_buf()) {
            let marker = voxid::install::OnboardingCompletionMarker {
                completed,
                skipped,
                engine_version: voxid::VERSION.to_string(),
            };
            if let Err(err) = voxid::install::save_onboarding_marker(&config_path, &marker) {
                self.driver
                    .report(format!("Failed to save onboarding state: {err}"));
            }
        }
        #[cfg(target_family = "wasm")]
        let _ = (completed, skipped);
    }

    pub fn handle_install_or_update_driver(&mut self) {
        if self.is_driver_operation_in_progress() || self.bridge.is_none() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Installing driver", now_ms, false);

        #[cfg(not(target_family = "wasm"))]
        {
            let spawned = self
                .bridge
                .as_mut()
                .and_then(GuiEngineBridge::spawn_install_or_update_driver);
            if let Some(rx) = spawned {
                self.driver.begin_install(op_id, rx);
                return;
            }
        }

        if let Some(bridge) = &mut self.bridge {
            let outcome = bridge.install_or_update_driver();
            self.state.loading_tracker.finish(op_id);
            self.apply_driver_install_outcome(outcome);
        } else {
            self.state.loading_tracker.finish(op_id);
        }
    }

    /// Executes driver uninstallation asynchronously when supported (ADR 0189).
    pub fn handle_uninstall_driver(&mut self) {
        if self.is_driver_operation_in_progress() || self.bridge.is_none() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Uninstalling driver", now_ms, false);

        #[cfg(not(target_family = "wasm"))]
        {
            let spawned = self
                .bridge
                .as_mut()
                .and_then(GuiEngineBridge::spawn_uninstall_driver);
            if let Some(rx) = spawned {
                self.driver.begin_uninstall(op_id, rx);
                return;
            }
        }

        if let Some(bridge) = &mut self.bridge {
            let outcome = bridge.uninstall_driver();
            self.state.loading_tracker.finish(op_id);
            self.apply_driver_uninstall_outcome(outcome);
        } else {
            self.state.loading_tracker.finish(op_id);
        }
    }

    pub fn handle_request_microphone_access(&mut self) {
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Requesting microphone access", now_ms, false);
        if let Some(bridge) = &mut self.bridge {
            let perm = bridge.request_microphone_access();
            if perm == MicrophonePermission::Authorized {
                self.driver.clear_status_message();
            }
        }
        self.state.loading_tracker.finish(op_id);
        self.refresh_preflight();
    }

    pub fn handle_request_system_audio_access(&mut self) {
        let now_ms = self.now_ms();
        let op_id =
            self.state
                .loading_tracker
                .start("Requesting system audio access", now_ms, false);
        if let Some(bridge) = &mut self.bridge {
            let perm = bridge.request_system_audio_access();
            if perm == SystemAudioPermission::Authorized {
                self.driver.clear_status_message();
            }
        }
        self.state.loading_tracker.finish(op_id);
        self.refresh_preflight();
    }

    pub fn handle_open_microphone_settings(&mut self) {
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.open_microphone_settings()
        {
            self.driver.report(err);
        }
    }

    pub fn handle_open_system_audio_settings(&mut self) {
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.open_system_audio_settings()
        {
            self.driver.report(err);
        }
    }

    pub(super) fn render_preflight_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut warn_box = div()
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_AMBER))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ACCENT_AMBER))
                            .child("Preflight Warnings"),
                    )
                    .child(
                        pill_button("preflight-refresh", "Refresh", false)
                            .debug_selector(|| "preflight-refresh".to_string())
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.driver.clear_status_message();
                                this.refresh_preflight();
                                cx.notify();
                            })),
                    ),
            );

        let op_in_progress = self.is_driver_operation_in_progress();
        for (idx, warning) in self.driver.preflight().warnings.iter().enumerate() {
            let action_btn =
                match warning {
                    PreflightWarning::DriverNotInstalled => Some(if op_in_progress {
                        pill_button_disabled(format!("preflight-action-{idx}"), "Install Driver")
                    } else {
                        pill_button(format!("preflight-action-{idx}"), "Install Driver", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_install_or_update_driver();
                                cx.notify();
                            }))
                    }),
                    PreflightWarning::DriverProtocolMismatch { .. } => Some(if op_in_progress {
                        pill_button_disabled(format!("preflight-action-{idx}"), "Update Driver")
                    } else {
                        pill_button(format!("preflight-action-{idx}"), "Update Driver", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_install_or_update_driver();
                                cx.notify();
                            }))
                    }),
                    PreflightWarning::MicrophonePermissionNotAuthorized(
                        MicrophonePermission::NotDetermined,
                    ) => Some(
                        pill_button(format!("preflight-action-{idx}"), "Request Access", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_request_microphone_access();
                                cx.notify();
                            })),
                    ),
                    PreflightWarning::MicrophonePermissionNotAuthorized(_) => Some(
                        pill_button(
                            format!("preflight-action-{idx}"),
                            "Open System Settings",
                            false,
                        )
                        .on_click(cx.listener(
                            |this, _ev: &ClickEvent, _window, cx| {
                                this.handle_open_microphone_settings();
                                cx.notify();
                            },
                        )),
                    ),
                    PreflightWarning::SystemAudioPermissionNotAuthorized(
                        SystemAudioPermission::NotDetermined,
                    ) => Some(
                        pill_button(format!("preflight-action-{idx}"), "Request Access", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_request_system_audio_access();
                                cx.notify();
                            })),
                    ),
                    PreflightWarning::SystemAudioPermissionNotAuthorized(_) => Some(
                        pill_button(
                            format!("preflight-action-{idx}"),
                            "Open System Settings",
                            false,
                        )
                        .on_click(cx.listener(
                            |this, _ev: &ClickEvent, _window, cx| {
                                this.handle_open_system_audio_settings();
                                cx.notify();
                            },
                        )),
                    ),
                    PreflightWarning::PipeWireUnavailable { .. } => None,
                };

            let mut item = div().flex().flex_col().gap_1().child(
                div().text_xs().text_color(rgb(TEXT_PRIMARY)).child(
                    format_preflight_warning_for_gui(self.driver.platform(), warning),
                ),
            );
            if let Some(btn) = action_btn {
                item = item.child(div().flex().flex_row().child(btn));
            }
            warn_box = warn_box.child(item);
        }

        if let Some(status) = self.driver.status_message() {
            warn_box = warn_box.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(status.to_string()),
            );
        }

        warn_box
    }
}
