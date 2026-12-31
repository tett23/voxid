//! `views/degraded_modal` submodule of `VoxidApp` (root ADR 0178, ADR 0192, ADR 0197).

use gpui::rems;
use voxid::diagnostics::is_warning_of_file_fault;
use voxid::engine::{FaultedDeviceDirection, FaultedSourceKind};

use crate::app::*;

const DETAILS_LIMITED_NOTE: &str =
    "Detailed I/O diagnostics are unavailable from the current daemon over IPC.";

/// Inline feedback banner rendered inside the degraded status diagnosis modal (ADR 0192).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedRecoveryFeedback {
    InProgress { message: String },
    Succeeded { message: String },
    Failed { message: String },
}

/// Progress and result of a recovery, shown in the audio status diagnosis modal (ADR 0192, ADR 0197).
/// They outlive the modal, which `OverlayState::DegradedDiagnosis` shows (root ADR 0246).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DegradedDiagnosisModalState {
    pub active_action: Option<DegradedAction>,
    pub feedback: Option<DegradedRecoveryFeedback>,
    pub details_expanded: bool,
}

impl VoxidApp {
    /// Opens the audio status diagnosis and recovery modal, refreshing cached diagnostics first (ADR 0192).
    pub fn open_degraded_diagnosis_modal(&mut self) {
        if !self.prepare_overlay_transition(OverlayState::DegradedDiagnosis) {
            return;
        }
        if let Some(bridge) = &mut self.bridge {
            bridge.refresh_io_diagnostics();
        }
    }

    /// Closes the audio status diagnosis modal without canceling in-flight background recovery (ADR 0192).
    pub fn close_degraded_diagnosis_modal(&mut self) {
        self.close_overlay_of(OverlayKind::DegradedDiagnosis);
    }

    /// Evaluates the current audio diagnosis purely from cached UI and bridge state (ADR 0192, ADR 0197).
    #[must_use]
    pub fn current_degraded_diagnosis(&self) -> DegradedDiagnosis {
        let runtime_mode = self.bridge.as_ref().map(GuiEngineBridge::mode);
        let planned_clock_mode = self.bridge.as_ref().map_or_else(
            || voxid::io::select_clock_plan_with_resolver(&self.desired_config, |_| None).mode,
            |bridge| voxid::io::select_clock_plan_with_resolver(bridge.config(), |_| None).mode,
        );
        let configured_buffer_frames = self
            .bridge
            .as_ref()
            .map_or(self.desired_config.audio.buffer_frames, |bridge| {
                bridge.config().audio.buffer_frames
            });
        let is_degraded = self.is_top_bar_degraded();
        let has_io_driver = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::has_io_driver);
        let io_diagnostics = self
            .bridge
            .as_ref()
            .and_then(GuiEngineBridge::local_io_diagnostics_snapshot);
        let io_diagnostics_unavailable_over_ipc = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::io_diagnostics_unavailable_over_ipc);
        let default_lifecycle = crate::tray::DaemonLifecycleState::Disconnected;
        let daemon_lifecycle = self
            .bridge
            .as_ref()
            .map_or(&default_lifecycle, GuiEngineBridge::daemon_lifecycle_state);
        let secrets = self.bridge.as_ref().map_or_else(
            || voxid::diagnostics::collect_config_secrets(&self.desired_config, None),
            GuiEngineBridge::diagnostic_redaction_secrets,
        );
        let io_driver_restarting = self.bridge.as_ref().is_some_and(|b| {
            b.is_monitor_device_switch_in_progress()
                || matches!(
                    b.daemon_lifecycle_state(),
                    crate::tray::DaemonLifecycleState::Restarting
                )
        });
        let input = DegradedDiagnosisInput {
            runtime_mode,
            audio_status: &self.state.audio_status,
            planned_clock_mode,
            configured_buffer_frames,
            is_degraded,
            has_io_driver,
            io_diagnostics: io_diagnostics.as_ref(),
            io_diagnostics_unavailable_over_ipc,
            daemon_lifecycle,
            preflight: self.driver.preflight(),
            last_error: self.last_error.as_deref(),
            secrets: &secrets,
            io_driver_restarting,
            buffer_switch_in_progress: self.is_buffer_switch_in_progress(),
            driver_operation_in_progress: self.is_driver_operation_in_progress(),
            os_settings_supported: self.is_os_settings_supported(),
        };
        #[cfg_attr(target_family = "wasm", allow(unused_mut))]
        let mut diagnosis = diagnose_degraded_status(&input);
        #[cfg(not(target_family = "wasm"))]
        for card in &mut diagnosis.device_cards {
            if self.is_deck_item_loading(card.entry.source_kind, &card.entry.device_id) {
                // The reported fault is about the previous file (root ADR 0263).
                card.show_loading();
            }
        }
        diagnosis
    }

    /// Periodically refreshes cached `IoDiagnosticsSnapshot` in `AttachedClient` mode (ADR 0192).
    pub(crate) fn poll_attached_io_diagnostics(&mut self, now_ms: u64) -> bool {
        if self.bridge.as_ref().map(GuiEngineBridge::mode)
            != Some(voxid::engine::RuntimeMode::AttachedClient)
        {
            return false;
        }
        let due = self
            .last_io_diagnostics_poll_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS);
        if due {
            self.last_io_diagnostics_poll_ms = Some(now_ms);
        }
        let shown = |app: &Self| {
            let bridge = app.bridge.as_ref();
            let diagnostics = bridge.and_then(GuiEngineBridge::cached_io_diagnostics);
            let stopped = diagnostics.map(|d| (d.io_state, d.recording_closed));
            (app.is_top_bar_degraded(), stopped)
        };
        let before = shown(self);
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        #[cfg(not(target_family = "wasm"))]
        bridge.poll_io_diagnostics(due);
        #[cfg(target_family = "wasm")]
        if due {
            bridge.refresh_io_diagnostics();
        }
        self.tell_of_closed_recording();
        shown(self) != before
    }

    /// Says once that the loss of the audio has closed a recording, also when the audio is back
    /// already (root ADR 0289).
    fn tell_of_closed_recording(&mut self) {
        let bridge = self.bridge.as_ref();
        let Some(diagnostics) = bridge.and_then(GuiEngineBridge::cached_io_diagnostics) else {
            return;
        };
        let is_closed = diagnostics.recording_closed;
        if is_closed && !self.is_closed_recording_told {
            let text = Some(voxid::engine::RECORDING_CLOSED_TEXT);
            self.last_error = crate::app::join_messages(self.last_error.take(), text);
        }
        self.is_closed_recording_told = is_closed;
    }

    /// Shared daemon restart path used by both `TrayAction::RestartDaemon` and the diagnosis modal (ADR 0174, ADR 0192, root ADR 0220).
    pub(crate) fn request_daemon_restart(&mut self) -> crate::tray::TrayDispatchOutcome {
        let _ = self.cancel_gui_restart();
        let (recording_active, recording_elapsed_ms) = match &self.bridge {
            Some(bridge) => {
                if !bridge.daemon_lifecycle_state().can_restart(bridge.mode()) {
                    return crate::tray::TrayDispatchOutcome::None;
                }
                bridge.is_recording_active_for_quit(&self.state.audio_status)
            }
            None => {
                if self.disconnected_runtime_mode() != voxid::engine::RuntimeMode::AttachedClient
                    || self.is_bridge_reinit_in_progress()
                {
                    return crate::tray::TrayDispatchOutcome::None;
                }
                (
                    self.state.audio_status.recording_active,
                    self.state.audio_status.recording_elapsed_ms,
                )
            }
        };
        if recording_active {
            let confirm = crate::tray::RestartConfirmationState {
                recording_elapsed_ms,
            };
            self.open_confirmation_overlay(OverlayState::RestartConfirmation(confirm));
            self.restore_window_from_hidden();
            return crate::tray::TrayDispatchOutcome::ConfirmRestartWhileRecording;
        }
        if self.start_daemon_restart_now(None) {
            crate::tray::TrayDispatchOutcome::RestartDaemonStarted
        } else {
            crate::tray::TrayDispatchOutcome::None
        }
    }

    /// Thin boundary opening daemon diagnostic logs from the diagnosis modal (ADR 0182, ADR 0192).
    pub(crate) fn open_degraded_logs(&mut self) -> Result<(), String> {
        self.open_daemon_logs()
    }

    /// Thin boundary navigating from the diagnosis modal to `Settings -> Driver` (ADR 0189, ADR 0192).
    pub(crate) fn open_driver_settings_from_diagnosis(&mut self) -> Result<(), String> {
        if self.driver.preflight().compatibility == Compatibility::NotApplicable {
            return Err("No separate system driver is required on this platform.".to_string());
        }
        self.close_degraded_diagnosis_modal();
        self.open_settings_panel();
        self.set_settings_tab(SettingsTab::Driver);
        Ok(())
    }

    pub(in crate::app) fn finalize_degraded_recovery_action(
        &mut self,
        success_msg: &str,
        failure_prefix: &str,
    ) {
        let _ = self.drain_bridge_warnings();
        if let Some(bridge) = &mut self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            bridge.refresh_io_diagnostics();
        }
        self.show_degraded_recovery_result(success_msg, failure_prefix);
    }

    /// Same as [`Self::finalize_degraded_recovery_action`], but shows `progress` until the daemon has
    /// carried out a change that it got in the background (root ADR 0278).
    fn finalize_after_background_commit(
        &mut self,
        progress: String,
        success_msg: String,
        failure_prefix: String,
    ) {
        #[cfg(not(target_family = "wasm"))]
        if self.is_applying_changes() {
            self.show_after_background_commit(crate::app::deck_commit_adapter::ChangeResult {
                done: success_msg.into(),
                done_with_issue: failure_prefix.into(),
                failed: "",
            });
            self.degraded_diagnosis_modal.feedback =
                Some(DegradedRecoveryFeedback::InProgress { message: progress });
            return;
        }
        #[cfg(target_family = "wasm")]
        let _ = progress;
        self.finalize_degraded_recovery_action(&success_msg, &failure_prefix);
    }

    /// Shows the result of a recovery action from what the bridge already knows.
    pub(in crate::app) fn show_degraded_recovery_result(
        &mut self,
        success_msg: &str,
        failure_prefix: &str,
    ) {
        self.degraded_diagnosis_modal.active_action = None;
        let is_degraded = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_audio_degraded);
        if !is_degraded && self.last_error.is_none() && self.state.audio_status.running {
            if let Some(bridge) = &mut self.bridge {
                bridge.clear_recent_io_warnings();
            }
            self.last_error = None;
            self.degraded_diagnosis_modal.feedback = Some(DegradedRecoveryFeedback::Succeeded {
                message: success_msg.to_string(),
            });
        } else {
            let detail = self
                .last_error
                .clone()
                .unwrap_or_else(|| "Audio status is still degraded.".to_string());
            self.degraded_diagnosis_modal.feedback = Some(DegradedRecoveryFeedback::Failed {
                message: format!("{failure_prefix}: {detail}"),
            });
        }
    }

    /// Executes a recovery or inspection action from the diagnosis modal with double-trigger guards (ADR 0192, ADR 0197).
    pub fn trigger_degraded_action(&mut self, action: DegradedAction) -> bool {
        let is_recovery_op = matches!(
            action,
            DegradedAction::RetryAudioIo
                | DegradedAction::RestartDaemon
                | DegradedAction::SwitchToSafeBuffer { .. }
        );
        if is_recovery_op {
            let active_recovery = matches!(
                self.degraded_diagnosis_modal.active_action,
                Some(
                    DegradedAction::RetryAudioIo
                        | DegradedAction::RestartDaemon
                        | DegradedAction::SwitchToSafeBuffer { .. }
                )
            );
            let bridge_busy = self.bridge.as_ref().is_some_and(|b| {
                b.is_monitor_device_switch_in_progress()
                    || matches!(
                        b.daemon_lifecycle_state(),
                        crate::tray::DaemonLifecycleState::Restarting
                    )
            });
            if active_recovery
                || self.is_buffer_switch_in_progress()
                || self.is_bridge_reinit_in_progress()
                || bridge_busy
            {
                return false;
            }
        }

        match action {
            DegradedAction::TurnOffChannel {
                device_id,
                direction,
                display_name,
            } => {
                let state_action = match direction {
                    FaultedDeviceDirection::Input => StateAction::SetInputEnabled {
                        id: device_id,
                        enabled: false,
                    },
                    FaultedDeviceDirection::Output => StateAction::SetBusEnabled {
                        id: device_id,
                        enabled: false,
                    },
                };
                if !self.dispatch_action(state_action) {
                    let msg = self
                        .last_error
                        .clone()
                        .unwrap_or_else(|| format!("Could not turn off \"{display_name}\"."));
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message: msg });
                    return false;
                }
                let _ = self.dispatch_effect(BridgeEffect::SaveConfigNow);
                self.finalize_after_background_commit(
                    format!("Turning off \"{display_name}\"..."),
                    format!("Turned off \"{display_name}\"."),
                    format!("Turned off \"{display_name}\", but another issue remains"),
                );
                true
            }
            DegradedAction::ChooseAnotherDevice {
                device_id,
                source_kind,
                direction: _,
            } => {
                if !self.can_open_non_confirmation_overlay() {
                    return false;
                }
                let resolved = match source_kind {
                    FaultedSourceKind::Input => self
                        .desired_config
                        .inputs
                        .iter()
                        .position(|d| d.id == device_id)
                        .map(|idx| (Some(ChannelId(idx as u32)), PickerKind::InputSource)),
                    FaultedSourceKind::OutputBus => self
                        .desired_config
                        .outputs
                        .iter()
                        .position(|d| d.id == device_id)
                        .map(|idx| {
                            (
                                Some(ChannelId(
                                    crate::bridge::OUTPUT_CHANNEL_ID_OFFSET + idx as u32,
                                )),
                                PickerKind::OutputTarget,
                            )
                        }),
                    FaultedSourceKind::MasterOutput => Some((None, PickerKind::MonitorDevice)),
                    FaultedSourceKind::SeButton
                    | FaultedSourceKind::BgmTrack
                    | FaultedSourceKind::FoleyTrack => None,
                };
                let Some((replace_cid, picker_kind)) = resolved else {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: "Could not find that audio channel to replace.".to_string(),
                        });
                    return false;
                };
                self.close_degraded_diagnosis_modal();
                if let Some(cid) = replace_cid {
                    self.state.selected_target = Some(SelectionTarget::Channel(cid));
                }
                self.open_device_picker(DevicePicker {
                    kind: picker_kind,
                    replace_channel: replace_cid,
                });
                true
            }
            DegradedAction::ChooseAudioFile {
                source_id,
                source_kind,
            } => {
                #[cfg(not(target_family = "wasm"))]
                {
                    self.choose_audio_file(source_id, source_kind)
                }
                #[cfg(target_family = "wasm")]
                {
                    let _ = (source_id, source_kind);
                    false
                }
            }
            #[cfg(not(target_family = "wasm"))]
            DegradedAction::RemoveAudioFile {
                source_id,
                source_kind,
            } => self.remove_faulted_audio_file(source_kind, &source_id),
            #[cfg(not(target_family = "wasm"))]
            DegradedAction::UseFoundFiles => self.use_found_audio_files(),
            // The browser demo does not follow the files of a daemon.
            #[cfg(target_family = "wasm")]
            DegradedAction::RemoveAudioFile { .. } | DegradedAction::UseFoundFiles => false,
            DegradedAction::RetryAudioIo => {
                if self.bridge.is_none() {
                    return self.start_bridge_reinit(
                        Some(DegradedAction::RetryAudioIo),
                        Some("Reconnecting audio engine..."),
                        None,
                    );
                }
                let bridge = self.bridge.as_mut().expect("checked above");
                #[cfg(not(target_family = "wasm"))]
                if let Err(err) = bridge.ensure_not_loading() {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: err.to_string(),
                        });
                    return false;
                }
                bridge.restart_io_driver_async();
                if bridge.is_monitor_device_switch_in_progress() {
                    self.degraded_diagnosis_modal.active_action =
                        Some(DegradedAction::RetryAudioIo);
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::InProgress {
                            message: "Restarting audio...".to_string(),
                        });
                } else {
                    self.finalize_degraded_recovery_action(
                        "Audio restart completed.",
                        "Audio restart did not fully recover",
                    );
                }
                true
            }
            DegradedAction::RestartDaemon => match self.request_daemon_restart() {
                crate::tray::TrayDispatchOutcome::RestartDaemonStarted => {
                    self.degraded_diagnosis_modal.active_action =
                        Some(DegradedAction::RestartDaemon);
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::InProgress {
                            message: "Reconnecting audio service...".to_string(),
                        });
                    true
                }
                crate::tray::TrayDispatchOutcome::ConfirmRestartWhileRecording => true,
                _ => {
                    let lifecycle = self.bridge.as_ref().map_or(
                        self.bridge_link.disconnected_lifecycle(),
                        GuiEngineBridge::daemon_lifecycle_state,
                    );
                    let message = match lifecycle {
                        crate::tray::DaemonLifecycleState::Error { message } => message.clone(),
                        _ => "Audio service restart is currently unavailable.".to_string(),
                    };
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message });
                    false
                }
            },
            DegradedAction::SwitchToSafeBuffer { target_frames } => {
                let current_frames = self
                    .bridge
                    .as_ref()
                    .map_or(self.desired_config.audio.buffer_frames, |b| {
                        b.config().audio.buffer_frames
                    });
                if current_frames >= target_frames {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: "Already using 512 frames (or larger); switching to 512 frames is unnecessary.".to_string(),
                        });
                    return false;
                }
                self.last_error = None;
                self.apply_buffer_frames(target_frames);
                if self.buffer_switch_op_id.is_some() {
                    self.degraded_diagnosis_modal.active_action =
                        Some(DegradedAction::SwitchToSafeBuffer { target_frames });
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::InProgress {
                            message: format!("Switching buffer size to {target_frames} frames..."),
                        });
                    true
                } else {
                    self.finalize_after_background_commit(
                        format!("Switching buffer size to {target_frames} frames..."),
                        format!("Switched buffer size to {target_frames} frames."),
                        "Buffer size switch did not fully recover".to_string(),
                    );
                    matches!(
                        self.degraded_diagnosis_modal.feedback,
                        Some(
                            DegradedRecoveryFeedback::Succeeded { .. }
                                | DegradedRecoveryFeedback::InProgress { .. }
                        )
                    )
                }
            }
            DegradedAction::InstallDriver | DegradedAction::UpdateDriver => {
                if self.driver.preflight().compatibility == Compatibility::NotApplicable
                    || self.is_driver_operation_in_progress()
                {
                    return false;
                }
                let is_install = action == DegradedAction::InstallDriver;
                self.degraded_diagnosis_modal.active_action = Some(action);
                self.degraded_diagnosis_modal.feedback =
                    Some(DegradedRecoveryFeedback::InProgress {
                        message: if is_install {
                            "Installing virtual audio driver...".to_string()
                        } else {
                            "Updating virtual audio driver...".to_string()
                        },
                    });
                self.handle_install_or_update_driver();
                if !self.is_driver_operation_in_progress() {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.degraded_diagnosis_modal.feedback =
                        Some(self.driver_operation_feedback("Driver operation completed."));
                }
                true
            }
            DegradedAction::OpenDriverSettings => {
                match self.open_driver_settings_from_diagnosis() {
                    Ok(()) => true,
                    Err(message) => {
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::Failed { message });
                        false
                    }
                }
            }
            DegradedAction::RequestMicrophoneAccess => {
                self.handle_request_microphone_access();
                self.degraded_diagnosis_modal.feedback =
                    Some(self.driver_operation_feedback("Requested microphone permission."));
                true
            }
            DegradedAction::RequestSystemAudioAccess => {
                self.handle_request_system_audio_access();
                self.degraded_diagnosis_modal.feedback = Some(
                    self.driver_operation_feedback("Requested system audio recording permission."),
                );
                true
            }
            DegradedAction::OpenMicrophoneSettings => {
                self.handle_open_microphone_settings();
                self.degraded_diagnosis_modal.feedback =
                    Some(self.driver_operation_feedback("Opened microphone privacy settings."));
                true
            }
            DegradedAction::OpenSystemAudioSettings => {
                self.handle_open_system_audio_settings();
                self.degraded_diagnosis_modal.feedback =
                    Some(self.driver_operation_feedback("Opened system audio privacy settings."));
                true
            }
            DegradedAction::OpenLogs => match self.open_degraded_logs() {
                Ok(()) => {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Succeeded {
                            message: "Opened diagnostic logs.".to_string(),
                        });
                    true
                }
                Err(message) => {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message });
                    false
                }
            },
            DegradedAction::CopyDiagnosticSummary => {
                self.degraded_diagnosis_modal.feedback =
                    Some(DegradedRecoveryFeedback::Succeeded {
                        message: "Copied diagnostic summary to clipboard.".to_string(),
                    });
                true
            }
        }
    }

    /// What the search for moved files says about the file of `card` (root ADR 0261).
    #[cfg_attr(target_family = "wasm", allow(clippy::unused_self))]
    fn card_search_note(
        &self,
        card: &crate::degraded::FaultedDeviceCard,
        secrets: &[String],
    ) -> Option<String> {
        #[cfg(not(target_family = "wasm"))]
        {
            let note = self.missing_file_note(card.entry.source_kind, &card.entry.device_id)?;
            Some(redact_diagnostic_text(&note, secrets))
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (card, secrets);
            None
        }
    }

    /// Progress of the search for moved files, and what it found (root ADR 0261).
    #[cfg(target_family = "wasm")]
    #[allow(clippy::unused_self)]
    fn render_missing_files(&self, _: &[String], _: &mut Context<Self>) -> Option<gpui::Div> {
        None
    }

    /// Progress of the search for moved files, and what it found (root ADR 0261).
    #[cfg(not(target_family = "wasm"))]
    fn render_missing_files(
        &self,
        secrets: &[String],
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let found = self.found_audio_files();
        let is_searching = self.is_searching_missing_files();
        let is_incomplete = self.is_missing_file_search_incomplete();
        if found.is_empty() && !is_searching && !is_incomplete {
            return None;
        }
        let muted = |text: String| div().text_xs().text_color(rgb(TEXT_MUTED)).child(text);
        let mut section = div()
            .id("degraded-missing-files")
            .debug_selector(|| "degraded-missing-files".to_string())
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1p5();
        if is_searching {
            section = section.child(muted("Looking for moved files...".to_string()));
        }
        for file in &found {
            let name = self.audio_file_name(file.source_kind, &file.source_id);
            let redact = |text: &str| redact_diagnostic_text(text, secrets);
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(redact(&name)),
                    )
                    .child(muted(format!("From: {}", redact(&file.old_path))))
                    .child(muted(format!("To: {}", redact(&file.path)))),
            );
        }
        if is_incomplete {
            section = section.child(muted(
                "Not every folder was searched, so there can be other files of the same name."
                    .to_string(),
            ));
        }
        if !found.is_empty() {
            section = section.child(div().flex().child(if self.is_checking_found_files() {
                pill_button_disabled("degraded-use-found-files", "Checking files...")
            } else {
                pill_button(
                    "degraded-use-found-files",
                    format!("Use Found Files ({})", found.len()),
                    true,
                )
                .debug_selector(|| "degraded-use-found-files".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.trigger_degraded_action(DegradedAction::UseFoundFiles);
                    cx.notify();
                }))
            }));
        }
        Some(section)
    }

    pub(in crate::app) fn render_degraded_diagnosis_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let diagnosis = self.current_degraded_diagnosis();
        let border_color = match diagnosis.severity {
            DiagnosisSeverity::Healthy => ACCENT_GREEN,
            DiagnosisSeverity::Degraded | DiagnosisSeverity::StoppedOrDisconnected => ACCENT_AMBER,
        };
        let redacted_summary_for_copy = diagnosis.redacted_summary.clone();
        let file_picker_supported = self.audio_file_picker.is_supported();
        let details_expanded = self.degraded_diagnosis_modal.details_expanded;
        let secrets = self.bridge.as_ref().map_or_else(
            || voxid::diagnostics::collect_config_secrets(&self.desired_config, None),
            GuiEngineBridge::diagnostic_redaction_secrets,
        );
        let io_diag = self
            .bridge
            .as_ref()
            .and_then(GuiEngineBridge::local_io_diagnostics_snapshot);
        let configured_buffer = self
            .bridge
            .as_ref()
            .map_or(self.desired_config.audio.buffer_frames, |b| {
                b.config().audio.buffer_frames
            });

        let (vp_w, vp_h) = self.layout.last_viewport_size();
        ModalFrame::new(ModalFrameSpec {
            backdrop_id: "degraded-diagnosis-backdrop",
            card_id: "degraded-diagnosis-modal",
            // Larger text needs more width for the buttons to stay in few rows.
            width_px: 540.0 * self.layout.ui_text_scale(),
            max_height_px: Some(640.0),
            border_color,
        })
        .aria_label(diagnosis.headline.clone())
        .viewport_size(vp_w, vp_h)
        .on_backdrop_mouse_down(cx.listener(|this, _, _, cx| {
            this.close_degraded_diagnosis_modal();
            cx.notify();
        }))
        .card_focus(&self.modal_focus.degraded_diagnosis)
        .on_card_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            let card = this.modal_focus.degraded_diagnosis.clone();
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
        // Header: concise status headline & count summary (never repeating card titles).
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .id("degraded-diagnosis-headline")
                                .debug_selector(|| "degraded-diagnosis-headline".to_string())
                                .text_sm()
                                .text_color(rgb(border_color))
                                .child(diagnosis.headline.clone()),
                        )
                        .child(
                            div()
                                .id("degraded-diagnosis-summary")
                                .debug_selector(|| "degraded-diagnosis-summary".to_string())
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(diagnosis.summary_line.clone()),
                        ),
                )
                .child(
                    small_icon_toggle(
                        "degraded-diagnosis-close",
                        render_svg_icon(IconKind::Close, ICON_SIZE_XS_PX, TEXT_PRIMARY),
                        "Close Diagnosis",
                        false,
                    )
                    .debug_selector(|| "degraded-diagnosis-close".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_degraded_diagnosis_modal();
                        cx.notify();
                    })),
                ),
        )
        // The texts scroll here, so that the header and the buttons below stay in view.
        .child(
            div()
                .id("degraded-diagnosis-scroll")
                .debug_selector(|| "degraded-diagnosis-scroll".to_string())
                // In a window too small for this, the whole card scrolls.
                .min_h(rems(4.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .children(self.render_missing_files(&secrets, cx))
                // Per-device / per-file plain-language cards (ADR 0197).
                .when(!diagnosis.device_cards.is_empty(), |col| {
                    let mut list = div().flex().flex_col().gap_2();
                    for (card_idx, card) in diagnosis.device_cards.iter().enumerate() {
                        let mut action_row = div().flex().flex_wrap().items_center().gap_2();
                        let mut needs_file_picker_note = false;
                        for (act_idx, spec) in card.actions.iter().enumerate() {
                            if matches!(spec.action, DegradedAction::ChooseAudioFile { .. })
                                && !file_picker_supported
                            {
                                needs_file_picker_note = true;
                                continue;
                            }
                            let btn_id = format!("degraded-card-{card_idx}-action-{act_idx}");
                            let action = spec.action.clone();
                            let is_dialog_open =
                                matches!(spec.action, DegradedAction::ChooseAudioFile { .. })
                                    && self.is_choosing_audio_file();
                            let btn = if is_dialog_open {
                                pill_button_disabled(btn_id.clone(), "Choosing audio file...")
                                    .debug_selector(move || btn_id.clone())
                            } else if spec.enabled {
                                pill_button(btn_id.clone(), spec.label.clone(), spec.is_primary)
                                    .debug_selector(move || btn_id.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.trigger_degraded_action(action.clone());
                                        cx.notify();
                                    }))
                            } else {
                                pill_button_disabled(btn_id.clone(), spec.label.clone())
                                    .debug_selector(move || btn_id.clone())
                            };
                            action_row = action_row.child(btn);
                        }
                        list = list.child(
                            div()
                                .id(("degraded-device-card", card_idx))
                                .debug_selector(move || format!("degraded-device-card-{card_idx}"))
                                .p_2()
                                .rounded_sm()
                                .bg(rgb(BG_CARD))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(card.friendly_title.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(card.friendly_explanation.clone()),
                                )
                                .when_some(self.card_search_note(card, &secrets), |c, note| {
                                    c.child(
                                        div()
                                            .debug_selector(move || {
                                                format!("degraded-device-card-{card_idx}-search")
                                            })
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(note),
                                    )
                                })
                                .when(needs_file_picker_note, |c| {
                                    c.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                        "Choose a replacement file from the channel settings.",
                                    ))
                                })
                                .child(action_row),
                        );
                    }
                    col.child(list)
                })
                // General plain-language reason cards (permissions, driver, timer fallback, legacy fallback).
                .when(!diagnosis.reasons.is_empty(), |col| {
                    let mut list = div().flex().flex_col().gap_2();
                    for (idx, entry) in diagnosis.reasons.iter().enumerate() {
                        list = list.child(
                            div()
                                .id(("degraded-diagnosis-reason", idx))
                                .p_2()
                                .rounded_sm()
                                .bg(rgb(BG_CARD))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(entry.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(entry.explanation.clone()),
                                ),
                        );
                    }
                    col.child(list)
                })
                // Collapsible `Details / Advanced` section (collapsed by default, I3 / A4).
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .pt_1()
                        .border_t_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .child(
                            apply_control_height(div(), 1.0)
                                .id("degraded-details-toggle")
                                .debug_selector(|| "degraded-details-toggle".to_string())
                                .flex()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(render_svg_icon(
                                    if details_expanded {
                                        IconKind::ChevronDown
                                    } else {
                                        IconKind::ChevronRight
                                    },
                                    ICON_SIZE_XS_PX,
                                    TEXT_MUTED,
                                ))
                                .child("Details / Advanced")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.degraded_diagnosis_modal.details_expanded =
                                        !this.degraded_diagnosis_modal.details_expanded;
                                    cx.notify();
                                })),
                        )
                        .when(details_expanded, |col| {
                            let mut adv_panel = div()
                                .id("degraded-details-panel")
                                .debug_selector(|| "degraded-details-panel".to_string())
                                .p_2()
                                .rounded_sm()
                                .bg(rgb(BG_TRACK))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_2();

                            adv_panel = adv_panel.child(
                                div()
                                    .id("audio-status-details")
                                    .debug_selector(|| "audio-status-details".to_string())
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(crate::cpu_usage::format_live_audio_status_details(
                                        self.live_latency_status(),
                                    )),
                            );

                            adv_panel = adv_panel.child(
                                div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                                    "clock_mode={:?} buffer_frames={configured_buffer}",
                                    self.state.audio_status.clock_mode
                                )),
                            );

                            if diagnosis.details_limited_over_ipc {
                                adv_panel = adv_panel.child(
                                    div()
                                        .id("degraded-diagnosis-ipc-note")
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(DETAILS_LIMITED_NOTE),
                                );
                            }

                            for card in &diagnosis.device_cards {
                                adv_panel = adv_panel.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(card.technical_detail.clone()),
                                );
                            }

                            if let Some(diag) = &io_diag {
                                // The cards above already give the failures of audio files.
                                let beyond_cards = diag.recent_warnings.iter().filter(|warn| {
                                    !diag
                                        .faulted_devices
                                        .iter()
                                        .any(|fault| is_warning_of_file_fault(warn, fault))
                                });
                                for warn in beyond_cards {
                                    adv_panel = adv_panel.child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(redact_diagnostic_text(warn, &secrets)),
                                    );
                                }
                            }

                            col.child(adv_panel)
                        }),
                ),
        )
        .when_some(self.degraded_diagnosis_modal.feedback.clone(), |col, fb| {
            let (fb_color, fb_msg) = match fb {
                DegradedRecoveryFeedback::InProgress { message } => (ACCENT_BLUE, message),
                DegradedRecoveryFeedback::Succeeded { message } => (ACCENT_GREEN, message),
                DegradedRecoveryFeedback::Failed { message } => (ACCENT_AMBER, message),
            };
            col.child(
                div()
                    .id("degraded-diagnosis-feedback")
                    .debug_selector(|| "degraded-diagnosis-feedback".to_string())
                    .flex_none()
                    .max_h(rems(6.0))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(BG_TRACK))
                    .border_1()
                    .border_color(rgb(fb_color))
                    .text_xs()
                    .text_color(rgb(fb_color))
                    .child(fb_msg),
            )
        })
        // Main non-technical action buttons (never contains developer buttons or disabled 512 button).
        .when(!diagnosis.actions.is_empty(), |col| {
            let mut row = div().flex_none().flex().flex_wrap().items_center().gap_2();
            for (idx, spec) in diagnosis.actions.iter().enumerate() {
                let btn_id = format!("degraded-action-{idx}");
                let action = spec.action.clone();
                let btn = if spec.enabled {
                    pill_button(btn_id.clone(), spec.label.clone(), spec.is_primary)
                        .debug_selector(move || btn_id.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.trigger_degraded_action(action.clone());
                            cx.notify();
                        }))
                } else {
                    pill_button_disabled(btn_id.clone(), spec.label.clone())
                        .debug_selector(move || btn_id.clone())
                };
                row = row.child(btn);
            }
            col.child(row)
        })
        // Buttons of `Details / Advanced`.
        .when(details_expanded, |col| {
            let mut adv_row = div().flex_none().flex().flex_wrap().items_center().gap_2();
            for (idx, spec) in diagnosis.advanced_actions.iter().enumerate() {
                let btn_id = format!("degraded-advanced-action-{idx}");
                let action = spec.action.clone();
                let summary_copy = redacted_summary_for_copy.clone();
                let btn = if spec.enabled {
                    pill_button(btn_id.clone(), spec.label.clone(), false)
                        .debug_selector(move || btn_id.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if action == DegradedAction::CopyDiagnosticSummary {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    summary_copy.clone(),
                                ));
                            }
                            let _ = this.trigger_degraded_action(action.clone());
                            cx.notify();
                        }))
                } else {
                    pill_button_disabled(btn_id.clone(), spec.label.clone())
                        .debug_selector(move || btn_id.clone())
                };
                adv_row = adv_row.child(btn);
            }
            col.child(adv_row)
        })
    }
}
