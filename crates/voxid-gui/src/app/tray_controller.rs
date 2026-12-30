//! `tray_controller` submodule of `VoxidApp` (root ADR 0178).

use super::*;

/// Interval between lightweight `IpcRequest::Status` probes while the GUI window is hidden (ADR 0185).
pub const TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS: u64 = 1_000;

/// How long after a daemon has answered again its end still counts as a part of the restart that
/// the user asked for. A provisional value, not measured.
const LATE_EXIT_MS: u64 = 30_000;

/// A restart that waits for a daemon that did not exit (root ADR 0255).
#[derive(Debug, Clone, Copy)]
pub(super) struct UnfinishedRestart {
    daemon: crate::tray::RemainingDaemon,
    /// `None` while the prompt is open.
    until_ms: Option<u64>,
}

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
    /// Returns the window visibility, tray residency, and exit state.
    #[must_use]
    pub const fn resident(&self) -> &ResidentWindow {
        &self.resident
    }

    /// Returns the window visibility, tray residency, and exit state for integration tests to change.
    pub const fn resident_mut_for_test(&mut self) -> &mut ResidentWindow {
        &mut self.resident
    }

    /// Records that the tray icon is running, so closing the window keeps the app resident (ADR 0185).
    pub fn activate_tray(&mut self) {
        self.resident.activate_tray();
    }

    /// Restores window visibility from hidden or tray-resident mode, discarding
    /// stale waveform buckets accumulated while hidden and refreshing preflight (ADR 0185).
    pub fn restore_window_from_hidden(&mut self) {
        if self.resident.show() {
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
                    self.bridge_link.disconnected_lifecycle()
                };
                (false, self.disconnected_runtime_mode(), lifecycle)
            }
        };
        let (_, os_muted) = self.os_output_mute_presentation();
        crate::tray::TrayStatusInputs {
            daemon_connected,
            daemon_lifecycle,
            degraded: self.is_top_bar_degraded(),
            master_bypass: self.session_audio.master_bypass,
            os_muted,
            window_visible: self.resident.is_visible(),
            tray_resident: self.resident.is_tray_resident(),
            runtime_mode,
            status: Some(&self.state.audio_status),
            cpu_usage_pct: self.state.cpu_usage_pct,
        }
    }

    pub(crate) fn live_latency_status(&self) -> Option<&voxid::ui_state::AudioEngineStatus> {
        self.latency_status_from(self.tray_status_inputs())
    }

    fn latency_status_from<'a>(
        &self,
        inputs: crate::tray::TrayStatusInputs<'a>,
    ) -> Option<&'a voxid::ui_state::AudioEngineStatus> {
        #[cfg(not(target_family = "wasm"))]
        if self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::latency_status_awaits_reattach)
        {
            return None;
        }
        inputs.live_audio_status()
    }

    /// Projects the current `VoxidApp` state into a [`crate::tray::TrayMenuSnapshot`] (ADR 0164, ADR 0174).
    #[must_use]
    pub fn tray_menu_snapshot(&self) -> crate::tray::TrayMenuSnapshot {
        let inputs = self.tray_status_inputs();
        crate::tray::build_tray_menu_snapshot_with_latency(inputs, self.latency_status_from(inputs))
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
            // The file that the daemon started with can carry an external layout change, which the
            // next layout edit would undo if the screen did not show it (root ADR 0241).
            let layout = bridge.config().ui_layout.clone();
            let se_queues = bridge.config().se_queues.clone();
            self.apply_ui_layout_config(&layout, &se_queues);
            self.sync_desired_from_bridge();
            self.invalidate_playback_state();
        }
        if let crate::bridge::DaemonRestartOutcome::StillRunning { daemon, .. } = &outcome
            && self.ask_to_force_restart(*daemon)
        {
            self.degraded_diagnosis_modal.active_action = None;
            self.degraded_diagnosis_modal.feedback = None;
        } else if self.degraded_diagnosis_modal.active_action == Some(DegradedAction::RestartDaemon)
            || self.ui.is_degraded_diagnosis_open()
        {
            match &outcome {
                crate::bridge::DaemonRestartOutcome::Restarted(_) => {
                    self.finalize_degraded_recovery_action(
                        "Background daemon restarted successfully.",
                        "Background daemon restarted with issues",
                    );
                }
                crate::bridge::DaemonRestartOutcome::ProtocolMismatch { message, .. }
                | crate::bridge::DaemonRestartOutcome::StillRunning { message, .. }
                | crate::bridge::DaemonRestartOutcome::Failed { message } => {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: message.clone(),
                        });
                }
            }
        } else if let crate::bridge::DaemonRestartOutcome::Failed { message }
        | crate::bridge::DaemonRestartOutcome::StillRunning { message, .. } = &outcome
        {
            // The next `Status` poll replaces the lifecycle state that carries the message.
            self.last_error = Some(message.clone());
        }
        true
    }

    /// Asks whether to end the daemon that did not exit, and returns whether the prompt is open.
    /// Another confirmation of the user is not replaced (root ADR 0255 section 4).
    pub(super) fn ask_to_force_restart(&mut self, daemon: crate::tray::RemainingDaemon) -> bool {
        if self.resident.is_quit_committed()
            || self.active_overlay_kind().is_high_priority_confirmation()
        {
            return false;
        }
        #[cfg(not(target_family = "wasm"))]
        let last_status = self
            .bridge
            .as_ref()
            .and_then(GuiEngineBridge::last_attached_status);
        #[cfg(target_family = "wasm")]
        let last_status: Option<voxid::ui_state::AudioEngineStatus> = None;
        let recording = match last_status {
            Some(status) if status.recording_active => crate::tray::LastSeenRecording::Active {
                elapsed_ms: status.recording_elapsed_ms,
            },
            Some(_) => crate::tray::LastSeenRecording::Inactive,
            None => crate::tray::LastSeenRecording::Unknown,
        };
        // The prompt replaces the editor, and the daemon does not answer.
        #[cfg(not(target_family = "wasm"))]
        if self.ui.foley_editor().is_some()
            && let Some(bridge) = &mut self.bridge
        {
            bridge.stop_foley_preview_without_waiting();
        }
        self.open_confirmation_overlay(OverlayState::ForceRestartConfirmation(
            crate::tray::ForceRestartConfirmationState { daemon, recording },
        ));
        self.unfinished_restart = Some(UnfinishedRestart {
            daemon,
            until_ms: None,
        });
        self.last_lock_check_ms = None;
        self.must_show_window = !self.resident.is_visible();
        self.restore_window_from_hidden();
        true
    }

    /// Goes on with the restart behind the prompt of [`Self::ask_to_force_restart`] once the daemon
    /// has ended after all. Closes the prompt then, and also when the daemon answers or another one
    /// has taken its place. Returns `true` when it did something.
    pub(super) fn poll_force_restart_confirmation(&mut self) -> bool {
        use crate::tray::DaemonLifecycleState;

        let Some(unfinished) = self.unfinished_restart else {
            return false;
        };
        let now_ms = self.now_ms();
        if self.resident.is_quit_committed()
            || unfinished.until_ms.is_some_and(|until| now_ms >= until)
        {
            self.unfinished_restart = None;
            return false;
        }
        // Without a bridge only the lock tells.
        match self
            .bridge
            .as_ref()
            .map(GuiEngineBridge::daemon_lifecycle_state)
        {
            None | Some(DaemonLifecycleState::Stopped | DaemonLifecycleState::Disconnected) => {}
            Some(DaemonLifecycleState::Restarting) => {
                self.unfinished_restart = None;
                return self.cancel_force_restart();
            }
            Some(DaemonLifecycleState::Running { .. }) => {
                if !self.cancel_force_restart() {
                    return false;
                }
                // It can still find the `Shutdown` that waited for it.
                self.unfinished_restart = Some(UnfinishedRestart {
                    until_ms: Some(now_ms + LATE_EXIT_MS),
                    ..unfinished
                });
                return true;
            }
            Some(_) => return false,
        }
        if self
            .last_lock_check_ms
            .is_some_and(|last| now_ms.saturating_sub(last) < TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS)
        {
            return false;
        }
        self.last_lock_check_ms = Some(now_ms);
        let holder = self.bridge_link.running_daemon();
        if holder.is_some_and(|now| {
            let old = unfinished.daemon;
            now.identity.is_none()
                || now.identity == old.identity
                || (old.identity.is_none() && now.pid == old.pid)
        }) {
            return false;
        }
        self.unfinished_restart = None;
        let is_closed = self.cancel_force_restart();
        // A new holder has already taken over. Restart only when the old daemon left no holder.
        let is_started = holder.is_none() && self.start_daemon_restart_now(None);
        is_closed || is_started
    }

    /// `Force Restart` of the prompt: ends the daemon and starts another one (root ADR 0255).
    pub fn confirm_force_restart(&mut self) -> bool {
        let Some(asked) = self.ui.force_restart_confirmation() else {
            return false;
        };
        let expected = voxid::daemon::ExpectedDaemon(asked.daemon.identity);
        self.cancel_force_restart() && self.start_daemon_restart_now(Some(expected))
    }

    /// Dismisses the prompt without ending the daemon. Returns `true` when it was open.
    pub fn cancel_force_restart(&mut self) -> bool {
        self.close_overlay_of(OverlayKind::ForceRestartConfirmation)
            .is_some()
    }

    /// `force` is the daemon that the user agreed to end (root ADR 0255).
    pub(super) fn start_daemon_restart_now(
        &mut self,
        force: Option<voxid::daemon::ExpectedDaemon>,
    ) -> bool {
        self.unfinished_restart = None;
        #[cfg(not(target_family = "wasm"))]
        self.cancel_quit_after_stop();
        let Some(bridge) = &mut self.bridge else {
            if self.disconnected_runtime_mode() != voxid::engine::RuntimeMode::AttachedClient
                || self.is_bridge_reinit_in_progress()
            {
                return false;
            }
            return self.start_bridge_reinit(None, None, force);
        };
        match bridge.begin_daemon_restart_with(force) {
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
        self.close_overlay_of(OverlayKind::RestartConfirmation);
        self.start_daemon_restart_now(None)
    }

    /// Dismisses the restart-while-recording confirmation prompt without restarting (ADR 0174).
    pub fn cancel_restart_daemon(&mut self) {
        self.close_overlay_of(OverlayKind::RestartConfirmation);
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
        self.resident.stops_engine_on_exit()
    }

    /// Captures the live guard context evaluated before quitting (ADR 0175).
    #[must_use]
    pub fn quit_guard_context(&self) -> QuitGuardContext {
        let (recording_active, recording_elapsed_ms) = self.bridge.as_ref().map_or(
            (
                self.state.audio_status.recording_active,
                self.state.audio_status.recording_elapsed_ms,
            ),
            |bridge| bridge.is_recording_active_for_quit(&self.state.audio_status),
        );
        // The daemon goes on recording until it gets the stop, also when it cannot be asked.
        #[cfg(not(target_family = "wasm"))]
        let recording_active = recording_active || self.is_recording_stop_held();
        QuitGuardContext {
            recording_active,
            recording_elapsed_ms,
        }
    }

    /// Dismisses any open quit confirmation dialog without stopping active tasks (ADR 0175).
    pub fn cancel_quit_confirmation(&mut self) -> bool {
        self.close_overlay_of(OverlayKind::QuitConfirmation)
            .is_some()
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
    ///
    /// Returns `false` when the quit waits for a recording to stop (root ADR 0263), or for devices
    /// to be silent (root ADR 0278).
    /// [`Self::take_quit_outcome`] returns its end.
    pub fn execute_quit(
        &mut self,
        source: QuitRequestSource,
        mode: QuitTargetMode,
        stop_guards_first: bool,
    ) -> Result<bool, String> {
        if stop_guards_first {
            let reasons = self
                .ui
                .quit_confirmation()
                .map(|state| state.plan.reasons.clone())
                .unwrap_or_else(|| {
                    evaluate_quit_guards(DEFAULT_QUIT_GUARD_PREDICATES, &self.quit_guard_context())
                });
            if let Err(err) = self.stop_active_guards(&reasons) {
                self.cancel_quit_confirmation();
                self.last_error = Some(err.clone());
                return Err(err);
            }
            // The daemon stops the recording only after it has loaded the audio files.
            #[cfg(not(target_family = "wasm"))]
            if self.is_recording_stop_held() {
                if self.quit_after_recording_stop(source, mode) {
                    return Ok(false);
                }
                let err =
                    "The audio service does not respond, so the recording could not be stopped."
                        .to_string();
                self.cancel_quit_confirmation();
                self.last_error = Some(err.clone());
                return Err(err);
            }
        }
        #[cfg(not(target_family = "wasm"))]
        if self.quit_after_silencing(source, mode) {
            return Ok(false);
        }
        self.quit_now(source, mode);
        Ok(true)
    }

    fn quit_now(&mut self, source: QuitRequestSource, mode: QuitTargetMode) {
        let _ = self.dispatch_effect(BridgeEffect::FlushPendingSave);
        let _ = quit_controller::apply_quit_execution(self, source, mode);
    }

    /// Quits without waiting for the daemon to silence what should be silent. It gets small
    /// requests for that instead (root ADR 0278).
    #[cfg(not(target_family = "wasm"))]
    fn quit_anyway(&mut self, source: QuitRequestSource, mode: QuitTargetMode) {
        self.cancel_quit_after_stop();
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.shutdown_at_exit()
        {
            self.last_error = Some(err.to_string());
        }
        let _ = quit_controller::apply_quit_execution(self, source, mode);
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
        let _ = self.cancel_gui_restart();
        if self.resident.is_quit_committed() {
            let mode = if self.resident.stops_engine_on_exit() {
                QuitTargetMode::StopEngine
            } else {
                QuitTargetMode::DetachKeepDaemon
            };
            return QuitRequestOutcome::ProceedQuit(mode);
        }
        if let Some(existing) = self.ui.quit_confirmation() {
            let mode = existing.plan.target_mode;
            self.restore_window_from_hidden();
            return QuitRequestOutcome::ShowConfirmation(mode);
        }
        let runtime_mode = self
            .bridge_mode()
            .unwrap_or_else(|| self.disconnected_runtime_mode());
        let daemon_connected = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_connected);
        // A held stop is dropped when its daemon ends, so that daemon still runs.
        #[cfg(not(target_family = "wasm"))]
        let daemon_connected = daemon_connected || self.is_recording_stop_held();
        let Some(target_mode) = resolve_quit_target_mode(source, runtime_mode, daemon_connected)
        else {
            return QuitRequestOutcome::Ignored;
        };
        #[cfg(not(target_family = "wasm"))]
        if self.quit_after_recording_stop(source, target_mode) {
            return if self.ui.quit_confirmation().is_some() {
                QuitRequestOutcome::ShowConfirmation(target_mode)
            } else {
                QuitRequestOutcome::Ignored
            };
        }
        let reasons = evaluate_quit_guards(predicates, &self.quit_guard_context());
        if let Some(plan) = build_quit_confirmation_plan(target_mode, reasons) {
            self.open_confirmation_overlay(OverlayState::QuitConfirmation(QuitConfirmationState {
                source,
                plan,
            }));
            self.restore_window_from_hidden();
            return QuitRequestOutcome::ShowConfirmation(target_mode);
        }
        if self.execute_quit(source, target_mode, false) == Ok(true) {
            QuitRequestOutcome::ProceedQuit(target_mode)
        } else if self.ui.quit_confirmation().is_some() {
            QuitRequestOutcome::ShowConfirmation(target_mode)
        } else {
            QuitRequestOutcome::Ignored
        }
    }

    /// Applies the user's choice from the open quit confirmation dialog (ADR 0175).
    pub fn resolve_quit_confirmation(
        &mut self,
        choice: QuitConfirmationChoice,
    ) -> QuitRequestOutcome {
        let Some(state) = self.ui.quit_confirmation().cloned() else {
            return QuitRequestOutcome::Ignored;
        };
        let target_mode = state.plan.target_mode;
        match choice {
            QuitConfirmationChoice::Cancel => {
                let _ = self.cancel_quit_confirmation();
                #[cfg(not(target_family = "wasm"))]
                self.cancel_quit_after_stop();
                QuitRequestOutcome::Ignored
            }
            #[cfg(not(target_family = "wasm"))]
            QuitConfirmationChoice::StopActiveAndQuit
                if state.plan.reasons == [QuitGuardReason::TurningOffDevices] =>
            {
                self.quit_anyway(state.source, target_mode);
                QuitRequestOutcome::ProceedQuit(target_mode)
            }
            QuitConfirmationChoice::QuitKeepDaemonRunning => {
                if target_mode != QuitTargetMode::DetachKeepDaemon {
                    return QuitRequestOutcome::Ignored;
                }
                if self.execute_quit(state.source, target_mode, false) == Ok(true) {
                    QuitRequestOutcome::ProceedQuit(target_mode)
                } else {
                    QuitRequestOutcome::Ignored
                }
            }
            QuitConfirmationChoice::StopActiveAndQuit => {
                if self.execute_quit(state.source, target_mode, true) == Ok(true) {
                    QuitRequestOutcome::ProceedQuit(target_mode)
                } else {
                    QuitRequestOutcome::Ignored
                }
            }
        }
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
                if self.resident.is_visible() {
                    self.resident.hide();
                    crate::tray::TrayDispatchOutcome::SetWindowVisible(false)
                } else {
                    let was_tray_resident = self.resident.is_tray_resident();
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
            crate::tray::TrayAction::RestartGui => self.request_gui_restart(),
            crate::tray::TrayAction::QuitGuiKeepDaemon => {
                match self.request_quit(QuitRequestSource::TrayQuitGui) {
                    QuitRequestOutcome::Ignored => crate::tray::TrayDispatchOutcome::None,
                    QuitRequestOutcome::ShowConfirmation(_) => {
                        crate::tray::TrayDispatchOutcome::ShowQuitConfirmation
                    }
                    QuitRequestOutcome::ProceedQuit(mode) => {
                        quit_controller::tray_outcome_for_quit_mode(
                            mode,
                            self.resident.is_tray_active(),
                        )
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

    /// Returns whether this process has committed to exit (ADR 0175, root ADR 0227).
    #[must_use]
    pub const fn is_quit_committed(&self) -> bool {
        self.resident.is_quit_committed()
    }

    /// Whether `Restart GUI` may run now: not quitting, and enabled in the tray (root ADR 0227 section 2).
    fn can_restart_gui(&self) -> bool {
        !self.resident.is_quit_committed() && self.tray_menu_snapshot().restart_gui_enabled
    }

    /// Tray `Restart GUI`: confirms while a quit guard is active, otherwise asks the tray
    /// loop to replace the process (root ADR 0227 sections 3 and 4).
    fn request_gui_restart(&mut self) -> crate::tray::TrayDispatchOutcome {
        if !self.can_restart_gui() {
            return crate::tray::TrayDispatchOutcome::None;
        }
        if self.ui.gui_restart_confirmation().is_some() {
            self.restore_window_from_hidden();
            return crate::tray::TrayDispatchOutcome::ShowGuiRestartConfirmation;
        }
        if self.active_overlay_kind().is_high_priority_confirmation() {
            self.restore_window_from_hidden();
            return crate::tray::TrayDispatchOutcome::ShowWindowFromTray;
        }
        let reasons =
            evaluate_quit_guards(DEFAULT_QUIT_GUARD_PREDICATES, &self.quit_guard_context());
        if let Some(plan) = crate::quit_guard::build_gui_restart_confirmation_plan(reasons) {
            self.open_confirmation_overlay(OverlayState::GuiRestartConfirmation(plan));
            self.restore_window_from_hidden();
            return crate::tray::TrayDispatchOutcome::ShowGuiRestartConfirmation;
        }
        crate::tray::TrayDispatchOutcome::RestartGui
    }

    /// Dismisses the restart-GUI confirmation (root ADR 0227). Returns `true` when one was open.
    pub fn cancel_gui_restart(&mut self) -> bool {
        self.close_overlay_of(OverlayKind::GuiRestartConfirmation)
            .is_some()
    }

    /// Flushes pending `config.toml` changes, launches the replacement GUI, and commits
    /// this process to exit. Returns `true` only when the launch succeeded (root ADR 0227).
    #[cfg(not(target_family = "wasm"))]
    pub fn execute_gui_restart<L: crate::gui_restart::GuiRestartLauncher + ?Sized>(
        &mut self,
        launcher: &mut L,
    ) -> bool {
        let _ = self.dispatch_effect(BridgeEffect::FlushPendingSave);
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                self.last_error = Some(format!("Failed to restart GUI: {err}"));
                return false;
            }
        };
        let command = crate::gui_restart::plan_gui_restart_command(
            exe,
            std::env::args_os().skip(1).collect(),
            std::process::id(),
        );
        if let Err(err) = launcher.launch(&command) {
            self.last_error = Some(format!("Failed to restart GUI: {err}"));
            return false;
        }
        self.commit_restart_exit();
        true
    }

    /// `Restart GUI` button of the confirmation: re-checks the enablement and launches
    /// without re-evaluating the guards (root ADR 0227 section 3).
    #[cfg(not(target_family = "wasm"))]
    pub fn confirm_gui_restart<L: crate::gui_restart::GuiRestartLauncher + ?Sized>(
        &mut self,
        launcher: &mut L,
    ) -> bool {
        let _ = self.cancel_gui_restart();
        if !self.can_restart_gui() {
            return false;
        }
        self.execute_gui_restart(launcher)
    }

    /// Detaches from the daemon without stopping it and commits to exit, as
    /// `DetachAndExitProcess` does (root ADR 0227 section 4).
    #[cfg(not(target_family = "wasm"))]
    fn commit_restart_exit(&mut self) {
        self.resident.begin_exit(false);
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.shutdown()
        {
            self.last_error = Some(err.to_string());
        }
        for kind in [
            OverlayKind::QuitConfirmation,
            OverlayKind::RestartConfirmation,
            OverlayKind::ForceRestartConfirmation,
            OverlayKind::GuiRestartConfirmation,
        ] {
            self.close_overlay_of(kind);
        }
        self.resident.commit_quit();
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
        let now_ms = self.now_ms();
        if !self.resident.is_visible() {
            self.receive_daemon_answers();
            let due = self.resident.begin_hidden_status_poll(now_ms);
            if let Some(bridge) = &mut self.bridge
                && let Some(status) = bridge.refresh_tray_status_lightweight(due)
            {
                if status.recording_error.is_some() {
                    self.recording_status_notice = status.recording_error.clone();
                }
                self.state.audio_status = status;
            }
            let _ = self.follow_daemon();
        }
        let _ = self.poll_force_restart_confirmation();
        if std::mem::take(&mut self.must_show_window) {
            outcomes.push(crate::tray::TrayDispatchOutcome::ShowWindowFromTray);
        }
        backend.apply_snapshot(&self.tray_menu_snapshot());
        outcomes
    }

    /// Pushes the current [`crate::tray::TrayMenuSnapshot`] to `backend` without draining actions (ADR 0164).
    pub fn sync_tray_backend<B: crate::tray::TrayBackend + ?Sized>(&self, backend: &mut B) {
        backend.apply_snapshot(&self.tray_menu_snapshot());
    }
}
