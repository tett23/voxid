//! `tray_controller` submodule of `VoxidApp` (root ADR 0178).

use super::*;

/// Interval between lightweight `IpcRequest::Status` probes while the GUI window is hidden (ADR 0185).
pub const TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS: u64 = 1_000;

/// Hides the GUI window for tray-resident mode, switching macOS to `ActivationPolicy::Accessory` (ADR 0185).
pub fn apply_tray_resident_hide(cx: &mut gpui::App) {
    #[cfg(target_os = "macos")]
    cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
    cx.hide();
}

/// Restores the GUI window from tray-resident mode, switching macOS back to `ActivationPolicy::Regular` (ADR 0185).
pub fn apply_tray_resident_show(cx: &mut gpui::App) {
    #[cfg(target_os = "macos")]
    cx.set_activation_policy(gpui::ActivationPolicy::Regular);
    cx.activate(true);
}

impl VoxidApp {
    /// Restores window visibility from hidden or tray-resident mode, discarding
    /// stale waveform buckets accumulated while hidden and refreshing preflight (ADR 0185).
    pub fn restore_window_from_hidden(&mut self) {
        let was_hidden = !self.window_visible || self.tray_resident;
        self.window_visible = true;
        self.tray_resident = false;
        self.last_hidden_status_poll_ms = None;
        if was_hidden {
            if let Some(bridge) = &mut self.bridge {
                bridge.drain_waveform_buckets(|_| {});
            }
            self.refresh_preflight();
        }
    }

    /// Builds [`crate::tray::TrayStatusInputs`] from the current `VoxidApp` state (ADR 0164, ADR 0174, ADR 0185).
    #[must_use]
    pub fn tray_status_inputs(&self) -> crate::tray::TrayStatusInputs<'_> {
        let (daemon_connected, runtime_mode, daemon_lifecycle) = match &self.bridge {
            Some(bridge) => (
                bridge.is_connected(),
                bridge.mode(),
                bridge.daemon_lifecycle_state(),
            ),
            None => {
                let lifecycle = if self.is_bridge_reinit_in_progress() {
                    &crate::tray::DaemonLifecycleState::Restarting
                } else {
                    &self.disconnected_daemon_lifecycle
                };
                (false, self.disconnected_runtime_mode(), lifecycle)
            }
        };
        let (_, os_muted) = self.os_output_mute_presentation();
        crate::tray::TrayStatusInputs {
            daemon_connected,
            daemon_lifecycle,
            degraded: self.is_top_bar_degraded(),
            master_bypass: self.state.master_bypass,
            os_muted,
            window_visible: self.window_visible,
            tray_resident: self.tray_resident,
            runtime_mode,
            status: Some(&self.state.audio_status),
            cpu_usage_pct: self.state.cpu_usage_pct,
        }
    }

    /// Projects the current `VoxidApp` state into a [`crate::tray::TrayMenuSnapshot`] (ADR 0164, ADR 0174).
    #[must_use]
    pub fn tray_menu_snapshot(&self) -> crate::tray::TrayMenuSnapshot {
        crate::tray::build_tray_menu_snapshot(self.tray_status_inputs())
    }

    /// Polls for completion of an in-flight non-blocking daemon restart and synchronizes
    /// shell state when finished (ADR 0174).
    pub fn poll_daemon_restart(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        let Some((outcome, status_opt)) = bridge.poll_daemon_restart() else {
            return false;
        };
        if let Some(status) = status_opt {
            self.state.audio_status = status;
        }
        if matches!(outcome, crate::bridge::DaemonRestartOutcome::Restarted(_)) {
            self.sync_desired_from_bridge();
        }
        if self.degraded_diagnosis_modal.active_action == Some(DegradedAction::RestartDaemon)
            || self.degraded_diagnosis_modal.open
        {
            match &outcome {
                crate::bridge::DaemonRestartOutcome::Restarted(_) => {
                    self.finalize_degraded_recovery_action(
                        "Background daemon restarted successfully.",
                        "Background daemon restarted with issues",
                    );
                }
                crate::bridge::DaemonRestartOutcome::ProtocolMismatch { message, .. }
                | crate::bridge::DaemonRestartOutcome::Failed { message } => {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: message.clone(),
                        });
                }
            }
        }
        true
    }

    pub(super) fn start_daemon_restart_now(&mut self) -> bool {
        let Some(bridge) = &mut self.bridge else {
            if self.disconnected_runtime_mode() != voxid::engine::RuntimeMode::AttachedClient
                || self.is_bridge_reinit_in_progress()
            {
                return false;
            }
            return self.start_bridge_reinit(None, None);
        };
        match bridge.begin_daemon_restart() {
            Ok(started) => started,
            Err(err) => {
                bridge.set_daemon_lifecycle_state_for_test(
                    crate::tray::DaemonLifecycleState::Error {
                        message: err.to_string(),
                    },
                );
                false
            }
        }
    }

    /// Confirms restarting the resident daemon while recording is active (ADR 0174).
    pub fn confirm_restart_daemon(&mut self) -> bool {
        self.restart_confirmation = None;
        if matches!(self.ui.overlay, OverlayState::RestartConfirmation(_)) {
            self.ui.close_overlay();
        }
        self.start_daemon_restart_now()
    }

    /// Dismisses the restart-while-recording confirmation prompt without restarting (ADR 0174).
    pub fn cancel_restart_daemon(&mut self) {
        self.restart_confirmation = None;
        if matches!(self.ui.overlay, OverlayState::RestartConfirmation(_)) {
            self.ui.close_overlay();
        }
    }

    /// Returns the [`voxid::engine::RuntimeMode`] of the connected bridge, if any (ADR 0175).
    #[must_use]
    pub fn bridge_mode(&self) -> Option<voxid::engine::RuntimeMode> {
        self.bridge.as_ref().map(GuiEngineBridge::mode)
    }

    /// Returns whether OS output mute should be restored on exit (ADR 0175).
    ///
    /// In `AttachedClient` mode without an explicit `StopEngine` quit, the resident daemon
    /// remains active, so the GUI must not alter the OS mute state.
    #[must_use]
    pub fn should_restore_os_mute_on_exit(&self) -> bool {
        self.stop_engine_on_exit
            || self.bridge_mode() == Some(voxid::engine::RuntimeMode::EmbeddedInGui)
    }

    /// Captures the live guard context evaluated before quitting (ADR 0175).
    #[must_use]
    pub fn quit_guard_context(&self) -> QuitGuardContext {
        let (recording_active, recording_elapsed_ms) = self.bridge.as_ref().map_or_else(
            || {
                (
                    self.state.audio_status.recording_active,
                    self.state.audio_status.recording_elapsed_ms,
                )
            },
            |bridge| bridge.is_recording_active_for_quit(&self.state.audio_status),
        );
        QuitGuardContext {
            recording_active,
            recording_elapsed_ms,
        }
    }

    /// Dismisses any open quit confirmation dialog without stopping active tasks (ADR 0175).
    pub fn cancel_quit_confirmation(&mut self) -> bool {
        let had = self.quit_confirmation.take().is_some();
        if had && matches!(self.ui.overlay, OverlayState::QuitConfirmation(_)) {
            self.ui.close_overlay();
        }
        had
    }

    /// Stops all active quit guards before finalizing shutdown (ADR 0175).
    ///
    /// rc3 network transmission stops (ADRs 0169 / 0172) plug in here.
    pub(super) fn stop_active_guards(&mut self, reasons: &[QuitGuardReason]) -> Result<(), String> {
        for reason in reasons {
            if let QuitGuardReason::RecordingActive { .. } = reason
                && let Some(bridge) = &mut self.bridge
            {
                bridge.stop_recording().map_err(|err| err.to_string())?;
            }
        }
        Ok(())
    }

    /// Executes an approved quit sequence: optionally stops active guards, flushes pending
    /// `config.toml` changes, conditionally restores OS mute, and shuts down the bridge (ADR 0175).
    pub fn execute_quit(
        &mut self,
        mode: QuitTargetMode,
        stop_guards_first: bool,
    ) -> Result<(), String> {
        if stop_guards_first {
            let reasons = self
                .quit_confirmation
                .as_ref()
                .map(|state| state.plan.reasons.clone())
                .unwrap_or_else(|| {
                    evaluate_quit_guards(DEFAULT_QUIT_GUARD_PREDICATES, &self.quit_guard_context())
                });
            if let Err(err) = self.stop_active_guards(&reasons) {
                self.quit_confirmation = None;
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        let _ = self.dispatch_effect(BridgeEffect::FlushPendingSave);
        let _ = quit_controller::apply_quit_execution(self, mode);
        Ok(())
    }

    /// Evaluates a quit request from any entry point against [`DEFAULT_QUIT_GUARD_PREDICATES`] (ADR 0175).
    pub fn request_quit(&mut self, source: QuitRequestSource) -> QuitRequestOutcome {
        self.request_quit_with_predicates(source, DEFAULT_QUIT_GUARD_PREDICATES)
    }

    /// Evaluates a quit request against the supplied guard predicates (ADR 0175).
    pub fn request_quit_with_predicates(
        &mut self,
        source: QuitRequestSource,
        predicates: &[QuitGuardPredicate],
    ) -> QuitRequestOutcome {
        if self.quit_committed {
            let mode = if self.stop_engine_on_exit {
                QuitTargetMode::StopEngine
            } else {
                QuitTargetMode::DetachKeepDaemon
            };
            return QuitRequestOutcome::ProceedQuit(mode);
        }
        if let Some(existing) = &self.quit_confirmation {
            let mode = existing.plan.target_mode;
            self.restore_window_from_hidden();
            return QuitRequestOutcome::ShowConfirmation(mode);
        }
        let runtime_mode = self
            .bridge_mode()
            .unwrap_or(voxid::engine::RuntimeMode::EmbeddedInGui);
        let daemon_connected = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_connected);
        let Some(target_mode) = resolve_quit_target_mode(source, runtime_mode, daemon_connected)
        else {
            return QuitRequestOutcome::Ignored;
        };
        let reasons = evaluate_quit_guards(predicates, &self.quit_guard_context());
        if let Some(plan) = build_quit_confirmation_plan(target_mode, reasons) {
            self.open_confirmation_overlay(OverlayState::QuitConfirmation(QuitConfirmationState {
                source,
                plan,
            }));
            self.restore_window_from_hidden();
            return QuitRequestOutcome::ShowConfirmation(target_mode);
        }
        if self.execute_quit(target_mode, false).is_ok() {
            QuitRequestOutcome::ProceedQuit(target_mode)
        } else {
            QuitRequestOutcome::Ignored
        }
    }

    /// Applies the user's choice from the open quit confirmation dialog (ADR 0175).
    pub fn resolve_quit_confirmation(
        &mut self,
        choice: QuitConfirmationChoice,
    ) -> QuitRequestOutcome {
        let Some(state) = self.quit_confirmation.clone() else {
            return QuitRequestOutcome::Ignored;
        };
        let target_mode = state.plan.target_mode;
        match choice {
            QuitConfirmationChoice::Cancel => {
                let _ = self.cancel_quit_confirmation();
                QuitRequestOutcome::Ignored
            }
            QuitConfirmationChoice::QuitKeepDaemonRunning => {
                if target_mode != QuitTargetMode::DetachKeepDaemon {
                    return QuitRequestOutcome::Ignored;
                }
                if self.execute_quit(target_mode, false).is_ok() {
                    QuitRequestOutcome::ProceedQuit(target_mode)
                } else {
                    QuitRequestOutcome::Ignored
                }
            }
            QuitConfirmationChoice::StopActiveAndQuit => {
                if self.execute_quit(target_mode, true).is_ok() {
                    QuitRequestOutcome::ProceedQuit(target_mode)
                } else {
                    QuitRequestOutcome::Ignored
                }
            }
        }
    }

    /// Replaces the fallback daemon log opener used when `self.bridge` is `None` (ADR 0182).
    pub fn set_daemon_log_opener_for_test(
        &mut self,
        opener: Box<dyn crate::bridge::DaemonLogOpener>,
    ) {
        self.daemon_log_opener_override = Some(opener);
    }

    /// Opens the daemon diagnostic log file (or its parent directory) via the OS opener (ADR 0182).
    pub fn open_daemon_logs(&mut self) -> Result<(), String> {
        if let Some(bridge) = &mut self.bridge {
            return bridge.open_daemon_logs();
        }
        let paths = voxid::diagnostics::default_daemon_log_paths(None).ok_or_else(|| {
            "could not resolve daemon log directory (VOXID_LOG_DIR / HOME / XDG_STATE_HOME / LOCALAPPDATA unset)".to_string()
        })?;
        if let Some(opener) = &mut self.daemon_log_opener_override {
            return opener.open_logs(&paths);
        }
        let mut os_opener = crate::bridge::OsDaemonLogOpener;
        crate::bridge::DaemonLogOpener::open_logs(&mut os_opener, &paths)
    }

    /// Dispatches a [`crate::tray::TrayAction`] through the same state update paths as the GUI top bar (ADR 0164, ADR 0174, ADR 0175).
    pub fn dispatch_tray_action(
        &mut self,
        action: crate::tray::TrayAction,
    ) -> crate::tray::TrayDispatchOutcome {
        match action {
            crate::tray::TrayAction::ToggleMasterBypass => {
                self.apply_master_bypass();
                crate::tray::TrayDispatchOutcome::None
            }
            crate::tray::TrayAction::ToggleOsMute => {
                self.toggle_os_output_mute();
                crate::tray::TrayDispatchOutcome::None
            }
            crate::tray::TrayAction::ToggleWindowVisibility => {
                if self.window_visible {
                    self.window_visible = false;
                    self.tray_resident = false;
                    self.last_hidden_status_poll_ms = None;
                    crate::tray::TrayDispatchOutcome::SetWindowVisible(false)
                } else {
                    let was_tray_resident = self.tray_resident;
                    self.restore_window_from_hidden();
                    if was_tray_resident {
                        crate::tray::TrayDispatchOutcome::ShowWindowFromTray
                    } else {
                        crate::tray::TrayDispatchOutcome::SetWindowVisible(true)
                    }
                }
            }
            crate::tray::TrayAction::RestartDaemon => self.request_daemon_restart(),
            crate::tray::TrayAction::OpenLogs => {
                if let Err(err) = self.open_daemon_logs() {
                    self.last_error = Some(err);
                }
                crate::tray::TrayDispatchOutcome::None
            }
            crate::tray::TrayAction::QuitGuiKeepDaemon => {
                match self.request_quit(QuitRequestSource::TrayQuitGui) {
                    QuitRequestOutcome::Ignored => crate::tray::TrayDispatchOutcome::None,
                    QuitRequestOutcome::ShowConfirmation(_) => {
                        crate::tray::TrayDispatchOutcome::ShowQuitConfirmation
                    }
                    QuitRequestOutcome::ProceedQuit(mode) => {
                        quit_controller::tray_outcome_for_quit_mode(mode, self.tray_active)
                    }
                }
            }
            crate::tray::TrayAction::StopEngineAndQuit => {
                match self.request_quit(QuitRequestSource::TrayStopEngineAndQuit) {
                    QuitRequestOutcome::Ignored => crate::tray::TrayDispatchOutcome::None,
                    QuitRequestOutcome::ShowConfirmation(_) => {
                        crate::tray::TrayDispatchOutcome::ShowQuitConfirmation
                    }
                    QuitRequestOutcome::ProceedQuit(_) => {
                        crate::tray::TrayDispatchOutcome::StopEngineAndQuit
                    }
                }
            }
        }
    }

    /// Drains pending actions from `backend`, applies them to `VoxidApp`, and pushes the updated snapshot (ADR 0164, ADR 0174, ADR 0185).
    pub fn poll_tray_backend<B: crate::tray::TrayBackend + ?Sized>(
        &mut self,
        backend: &mut B,
    ) -> Vec<crate::tray::TrayDispatchOutcome> {
        let mut outcomes = Vec::new();
        while let Some(action) = backend.try_recv_action() {
            outcomes.push(self.dispatch_tray_action(action));
        }
        let _ = self.poll_bridge_reinit();
        let _ = self.poll_daemon_restart();
        if !self.window_visible {
            let now_ms = self.now_ms();
            let should_poll = self.last_hidden_status_poll_ms.is_none_or(|last| {
                now_ms.saturating_sub(last) >= TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS
            });
            if should_poll {
                self.last_hidden_status_poll_ms = Some(now_ms);
                if let Some(bridge) = &mut self.bridge
                    && let Some(status) = bridge.refresh_tray_status_lightweight()
                {
                    self.state.audio_status = status;
                }
            }
        }
        backend.apply_snapshot(&self.tray_menu_snapshot());
        outcomes
    }

    /// Pushes the current [`crate::tray::TrayMenuSnapshot`] to `backend` without draining actions (ADR 0164).
    pub fn sync_tray_backend<B: crate::tray::TrayBackend + ?Sized>(&self, backend: &mut B) {
        backend.apply_snapshot(&self.tray_menu_snapshot());
    }
}
