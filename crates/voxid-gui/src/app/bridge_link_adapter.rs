//! `VoxidApp` adapters that connect [`BridgeLink`] to the bridge and the shell state
//! (root ADR 0240).

use super::*;

impl VoxidApp {
    /// Returns the reconnection state.
    #[must_use]
    pub const fn bridge_link(&self) -> &BridgeLink {
        &self.bridge_link
    }

    /// Returns the reconnection state for integration tests to change.
    pub const fn bridge_link_mut_for_test(&mut self) -> &mut BridgeLink {
        &mut self.bridge_link
    }

    /// Returns `true` when asynchronous bridge reinitialization is running (root ADR 0218).
    #[must_use]
    pub fn is_bridge_reinit_in_progress(&self) -> bool {
        self.bridge_link.is_reinit_in_progress()
    }

    /// Starts bridge reinitialization using the single shared path for both the diagnosis
    /// modal (`RetryAudioIo`) and tray/modal `RestartDaemon` when `self.bridge` is `None`
    /// (root ADR 0218, root ADR 0220).
    pub(crate) fn start_bridge_reinit(
        &mut self,
        active_action: Option<DegradedAction>,
        in_progress_message: Option<&str>,
    ) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.is_bridge_reinit_in_progress() {
                return false;
            }
            let op_id =
                self.state
                    .loading_tracker
                    .start("Reconnecting audio engine", self.now_ms(), false);
            if let Some(action) = active_action {
                self.degraded_diagnosis_modal.active_action = Some(action);
            }
            if let Some(message) = in_progress_message {
                self.degraded_diagnosis_modal.feedback =
                    Some(DegradedRecoveryFeedback::InProgress {
                        message: message.to_string(),
                    });
            }
            self.bridge_link.start_reinit(op_id);
            true
        }
        #[cfg(target_family = "wasm")]
        {
            let update_modal = active_action.is_some() || in_progress_message.is_some();
            if let Some(action) = active_action {
                self.degraded_diagnosis_modal.active_action = Some(action);
            }
            match GuiEngineBridge::new_wasm(VoxidConfig::default()) {
                Ok(new_bridge) => {
                    self.bridge_link.record_reinit_outcome(None);
                    self.apply_reinitialized_bridge(new_bridge);
                    if update_modal {
                        self.finalize_degraded_recovery_action(
                            "Audio engine reconnected.",
                            "Audio engine bridge is unavailable",
                        );
                    }
                    true
                }
                Err(err) => {
                    let detail = err.to_string();
                    if update_modal {
                        self.degraded_diagnosis_modal.active_action = None;
                    }
                    self.last_error = Some(detail.clone());
                    self.bridge_link.record_reinit_outcome(Some(&detail));
                    if update_modal {
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::Failed {
                                message: format!("Audio engine bridge is unavailable: {detail}"),
                            });
                    }
                    false
                }
            }
        }
    }

    pub(crate) fn poll_bridge_reinit(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(BridgeReinitCompletion { op_id, result }) = self.bridge_link.poll_reinit()
            else {
                return false;
            };
            if let Some(op_id) = op_id {
                self.state.loading_tracker.finish(op_id);
            }
            let should_update_modal = self.degraded_diagnosis_modal.open
                || self.degraded_diagnosis_modal.active_action.is_some();
            match result {
                Ok(prepared) => {
                    let new_bridge = GuiEngineBridge::finish_reinit(prepared);
                    self.apply_reinitialized_bridge(new_bridge);
                    if should_update_modal {
                        self.finalize_degraded_recovery_action(
                            "Audio engine reconnected.",
                            "Audio engine bridge is unavailable",
                        );
                    }
                }
                Err(detail) => {
                    self.degraded_diagnosis_modal.active_action = None;
                    self.last_error = Some(detail.clone());
                    if should_update_modal {
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::Failed {
                                message: format!("Audio engine bridge is unavailable: {detail}"),
                            });
                    }
                }
            }
            true
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Replaces the fallback daemon log opener used when `self.bridge` is `None` (ADR 0182).
    pub fn set_daemon_log_opener_for_test(
        &mut self,
        opener: Box<dyn crate::bridge::DaemonLogOpener>,
    ) {
        self.bridge_link.set_log_opener_for_test(opener);
    }

    /// Opens the daemon diagnostic log file (or its parent directory) via the OS opener (ADR 0182).
    pub fn open_daemon_logs(&mut self) -> Result<(), String> {
        if let Some(bridge) = &mut self.bridge {
            return bridge.open_daemon_logs();
        }
        let paths = voxid::diagnostics::default_daemon_log_paths(None).ok_or_else(|| {
            "could not resolve daemon log directory (VOXID_LOG_DIR / HOME / XDG_STATE_HOME / LOCALAPPDATA unset)".to_string()
        })?;
        self.bridge_link.open_logs(&paths)
    }
}
