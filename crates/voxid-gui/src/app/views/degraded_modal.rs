//! `views/degraded_modal` submodule of `VoxidApp` (root ADR 0178, ADR 0192, ADR 0197).

use voxid::engine::{FaultedDeviceDirection, FaultedSourceKind};

use crate::app::*;

/// Inline feedback banner rendered inside the degraded status diagnosis modal (ADR 0192).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedRecoveryFeedback {
    InProgress { message: String },
    Succeeded { message: String },
    Failed { message: String },
}

/// UI state for the top-bar audio status diagnosis and recovery modal (ADR 0192, ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DegradedDiagnosisModalState {
    pub open: bool,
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
        self.degraded_diagnosis_modal.open = true;
    }

    /// Closes the audio status diagnosis modal without canceling in-flight background recovery (ADR 0192).
    pub fn close_degraded_diagnosis_modal(&mut self) {
        self.degraded_diagnosis_modal.open = false;
        if matches!(self.ui.overlay, OverlayState::DegradedDiagnosis) {
            self.ui.close_overlay();
        }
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
            preflight: &self.preflight_report,
            last_error: self.last_error.as_deref(),
            secrets: &secrets,
            io_driver_restarting,
            buffer_switch_in_progress: self.is_buffer_switch_in_progress(),
            driver_operation_in_progress: self.is_driver_operation_in_progress(),
            os_settings_supported: self.is_os_settings_supported(),
        };
        diagnose_degraded_status(&input)
    }

    /// Periodically refreshes cached `IoDiagnosticsSnapshot` in `AttachedClient` mode (ADR 0192).
    pub(crate) fn poll_attached_io_diagnostics(&mut self, now_ms: u64) -> bool {
        if self.bridge.as_ref().map(GuiEngineBridge::mode)
            != Some(voxid::engine::RuntimeMode::AttachedClient)
        {
            return false;
        }
        if let Some(last_ms) = self.last_io_diagnostics_poll_ms
            && now_ms.saturating_sub(last_ms) < TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS
        {
            return false;
        }
        self.last_io_diagnostics_poll_ms = Some(now_ms);
        let prev_degraded = self.is_top_bar_degraded();
        let Some(bridge) = &mut self.bridge else {
            return false;
        };
        if matches!(
            bridge.daemon_lifecycle_state(),
            crate::tray::DaemonLifecycleState::Restarting
        ) {
            return false;
        }
        bridge.refresh_io_diagnostics();
        self.is_top_bar_degraded() != prev_degraded
    }

    /// Shared daemon restart path used by both `TrayAction::RestartDaemon` and the diagnosis modal (ADR 0174, ADR 0192).
    pub(crate) fn request_daemon_restart(&mut self) -> crate::tray::TrayDispatchOutcome {
        let Some(bridge) = &self.bridge else {
            return crate::tray::TrayDispatchOutcome::None;
        };
        if !bridge.daemon_lifecycle_state().can_restart(bridge.mode()) {
            return crate::tray::TrayDispatchOutcome::None;
        }
        let (recording_active, recording_elapsed_ms) =
            bridge.is_recording_active_for_quit(&self.state.audio_status);
        if recording_active {
            let confirm = crate::tray::RestartConfirmationState {
                recording_elapsed_ms,
            };
            self.open_confirmation_overlay(OverlayState::RestartConfirmation(confirm));
            self.restore_window_from_hidden();
            return crate::tray::TrayDispatchOutcome::ConfirmRestartWhileRecording;
        }
        if self.start_daemon_restart_now() {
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
        if self.preflight_report.compatibility == Compatibility::NotApplicable {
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
        self.degraded_diagnosis_modal.active_action = None;
        let _ = self.drain_bridge_warnings();
        if let Some(bridge) = &mut self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            bridge.refresh_io_diagnostics();
        }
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
                self.finalize_degraded_recovery_action(
                    &format!("Turned off \"{display_name}\"."),
                    &format!("Turned off \"{display_name}\", but another issue remains"),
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
                    FaultedSourceKind::SeButton => None,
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
                self.active_picker_replace_channel = replace_cid;
                self.open_picker(picker_kind);
                true
            }
            DegradedAction::ChooseAudioFile {
                source_id,
                source_kind,
            } => {
                if !self.audio_file_picker.is_supported() {
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed {
                            message: "File selection dialog is not available on this platform. Update the audio file path from the channel settings.".to_string(),
                        });
                    return false;
                }
                let Some(path) = self
                    .audio_file_picker
                    .pick_audio_file("Choose an audio file")
                else {
                    return false;
                };
                let state_action = match source_kind {
                    FaultedSourceKind::Input => StateAction::SetInputAudioFile {
                        id: source_id,
                        path,
                    },
                    FaultedSourceKind::SeButton => StateAction::SetSeButtonAudioFile {
                        id: source_id,
                        path,
                    },
                    _ => return false,
                };
                if !self.dispatch_action(state_action) {
                    let msg = self
                        .last_error
                        .clone()
                        .unwrap_or_else(|| "Could not update audio file.".to_string());
                    self.degraded_diagnosis_modal.feedback =
                        Some(DegradedRecoveryFeedback::Failed { message: msg });
                    return false;
                }
                let _ = self.dispatch_effect(BridgeEffect::SaveConfigNow);
                self.finalize_degraded_recovery_action(
                    "Updated audio file.",
                    "Updated audio file, but another issue remains",
                );
                true
            }
            DegradedAction::RetryAudioIo => {
                if self.bridge.is_none() {
                    if self.is_bridge_reinit_in_progress() {
                        return false;
                    }
                    #[cfg(not(target_family = "wasm"))]
                    {
                        let op_id = self.state.loading_tracker.start(
                            "Reconnecting audio engine",
                            self.now_ms(),
                            false,
                        );
                        self.bridge_reinit_op_id = Some(op_id);
                        self.degraded_diagnosis_modal.active_action =
                            Some(DegradedAction::RetryAudioIo);
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::InProgress {
                                message: "Reconnecting audio engine...".to_string(),
                            });
                        let config_path = self.bridge_config_path.clone();
                        let runtime_dir = self.bridge_runtime_dir.clone();
                        let explicit_isolated_shm = self.bridge_explicit_isolated_shm;
                        #[cfg(all(unix, not(target_family = "wasm")))]
                        let attach_policy = self.bridge_attach_policy;
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.bridge_reinit_rx = Some(rx);
                        std::thread::spawn(move || {
                            let res = if explicit_isolated_shm {
                                GuiEngineBridge::prepare_reinit(config_path, runtime_dir, true)
                            } else {
                                #[cfg(all(unix, not(target_family = "wasm")))]
                                {
                                    if let Some(policy) = attach_policy {
                                        GuiEngineBridge::prepare_reinit_with_policy(
                                            config_path,
                                            runtime_dir,
                                            policy,
                                        )
                                    } else {
                                        GuiEngineBridge::prepare_reinit(
                                            config_path,
                                            runtime_dir,
                                            false,
                                        )
                                    }
                                }
                                #[cfg(not(all(unix, not(target_family = "wasm"))))]
                                {
                                    GuiEngineBridge::prepare_reinit(config_path, runtime_dir, false)
                                }
                            };
                            let _ = tx.send(res.map_err(|e| e.to_string()));
                        });
                        return true;
                    }
                    #[cfg(target_family = "wasm")]
                    {
                        match GuiEngineBridge::new_wasm(VoxidConfig::default()) {
                            Ok(new_bridge) => {
                                self.apply_reinitialized_bridge(new_bridge);
                                self.finalize_degraded_recovery_action(
                                    "Audio engine reconnected.",
                                    "Audio engine bridge is unavailable",
                                );
                                return true;
                            }
                            Err(err) => {
                                let detail = err.to_string();
                                self.degraded_diagnosis_modal.active_action = None;
                                self.last_error = Some(detail.clone());
                                self.degraded_diagnosis_modal.feedback =
                                    Some(DegradedRecoveryFeedback::Failed {
                                        message: format!(
                                            "Audio engine bridge is unavailable: {detail}"
                                        ),
                                    });
                                return false;
                            }
                        }
                    }
                }
                let bridge = self.bridge.as_mut().expect("checked above");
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
                    let message = self
                        .bridge
                        .as_ref()
                        .and_then(|b| match b.daemon_lifecycle_state() {
                            crate::tray::DaemonLifecycleState::Error { message } => {
                                Some(message.clone())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| {
                            "Audio service restart is currently unavailable.".to_string()
                        });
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
                    self.finalize_degraded_recovery_action(
                        &format!("Switched buffer size to {target_frames} frames."),
                        "Buffer size switch did not fully recover",
                    );
                    matches!(
                        self.degraded_diagnosis_modal.feedback,
                        Some(DegradedRecoveryFeedback::Succeeded { .. })
                    )
                }
            }
            DegradedAction::InstallDriver | DegradedAction::UpdateDriver => {
                if self.preflight_report.compatibility == Compatibility::NotApplicable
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
                        Some(match &self.preflight_status_message {
                            Some(msg) => DegradedRecoveryFeedback::Failed {
                                message: msg.clone(),
                            },
                            None => DegradedRecoveryFeedback::Succeeded {
                                message: "Driver operation completed.".to_string(),
                            },
                        });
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
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Requested microphone permission.".to_string(),
                        },
                    });
                true
            }
            DegradedAction::RequestSystemAudioAccess => {
                self.handle_request_system_audio_access();
                self.degraded_diagnosis_modal.feedback =
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Requested system audio recording permission.".to_string(),
                        },
                    });
                true
            }
            DegradedAction::OpenMicrophoneSettings => {
                self.handle_open_microphone_settings();
                self.degraded_diagnosis_modal.feedback =
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Opened microphone privacy settings.".to_string(),
                        },
                    });
                true
            }
            DegradedAction::OpenSystemAudioSettings => {
                self.handle_open_system_audio_settings();
                self.degraded_diagnosis_modal.feedback =
                    Some(match &self.preflight_status_message {
                        Some(msg) => DegradedRecoveryFeedback::Failed {
                            message: msg.clone(),
                        },
                        None => DegradedRecoveryFeedback::Succeeded {
                            message: "Opened system audio privacy settings.".to_string(),
                        },
                    });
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

        ModalFrame::new(ModalFrameSpec {
            backdrop_id: "degraded-diagnosis-backdrop",
            card_id: "degraded-diagnosis-modal",
            width_px: 540.0,
            max_height_px: Some(640.0),
            border_color,
        })
        .aria_label(diagnosis.headline.clone())
        .card_max_width_px(640.0)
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
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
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
                        .when(needs_file_picker_note, |c| {
                            c.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Choose a replacement file from the channel settings."),
                            )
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
            let mut row = div().flex().flex_wrap().items_center().gap_2();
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
                    div()
                        .id("degraded-details-toggle")
                        .debug_selector(|| "degraded-details-toggle".to_string())
                        .min_h(px(WCAG_TARGET_MIN_PX))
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
                            .child(crate::cpu_usage::format_audio_status_details(
                                &self.state.audio_status,
                            )),
                    );

                    adv_panel = adv_panel.child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child(format!(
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
                                .child("Detailed I/O diagnostics are unavailable from the current daemon over IPC."),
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

                    if let Some(diag) = &io_diag
                        && !diag.recent_warnings.is_empty()
                    {
                        for warn in &diag.recent_warnings {
                            adv_panel = adv_panel.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(redact_diagnostic_text(warn, &secrets)),
                            );
                        }
                    }

                    let mut adv_row = div().flex().flex_wrap().items_center().gap_2();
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
                    col.child(adv_panel.child(adv_row))
                }),
        )
    }
}
