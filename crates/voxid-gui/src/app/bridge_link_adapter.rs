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

    /// Collects the answers of the daemon that have arrived since the last tick, without waiting
    /// (root ADR 0243).
    pub(crate) fn receive_daemon_answers(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        {
            let now_ms = self.now_ms();
            if let Some(bridge) = &mut self.bridge {
                bridge.receive_daemon_answers(now_ms);
            }
        }
    }

    /// Returns `true` while a question to the daemon has no answer yet (root ADR 0243).
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn is_waiting_for_daemon_for_test(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_waiting_for_daemon)
    }

    /// Runs ticks until every question to the daemon is answered, and returns whether any of them
    /// asked for a redraw. For tests whose daemon answers.
    #[cfg(not(target_family = "wasm"))]
    pub fn tick_ui_until_answered_for_test(&mut self) -> bool {
        let mut dirty = self.tick_ui_outcome().app_dirty;
        while self.is_waiting_for_daemon_for_test() {
            std::thread::sleep(std::time::Duration::from_millis(1));
            dirty |= self.tick_ui_outcome().app_dirty;
        }
        dirty
    }

    /// Returns `true` when asynchronous bridge reinitialization is running (root ADR 0218).
    #[must_use]
    pub fn is_bridge_reinit_in_progress(&self) -> bool {
        self.bridge_link.is_reinit_in_progress()
    }

    /// Starts bridge reinitialization using the single shared path for both the diagnosis
    /// modal (`RetryAudioIo`) and tray/modal `RestartDaemon` when `self.bridge` is `None`
    /// (root ADR 0218, root ADR 0220). `force` is a daemon to end first if it does not exit when asked,
    /// after the user confirmed it (root ADR 0255).
    pub(crate) fn start_bridge_reinit(
        &mut self,
        active_action: Option<DegradedAction>,
        in_progress_message: Option<&str>,
        force: Option<voxid::daemon::ExpectedDaemon>,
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
            self.bridge_link.start_reinit(op_id, force);
            true
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = force;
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
                return self.poll_auto_attach();
            };
            if let Some(op_id) = op_id {
                self.state.loading_tracker.finish(op_id);
            }
            match result {
                Ok(prepared) => self.attach_prepared_bridge(prepared, None),
                Err(ReinitFailure {
                    message: detail,
                    remaining,
                }) => {
                    let should_update_modal = self.should_show_attach_result();
                    self.degraded_diagnosis_modal.active_action = None;
                    self.last_error = Some(detail.clone());
                    self.bridge_link.record_attach_error(Some(detail.clone()));
                    if should_update_modal {
                        self.degraded_diagnosis_modal.feedback =
                            Some(DegradedRecoveryFeedback::Failed {
                                message: format!("Audio engine bridge is unavailable: {detail}"),
                            });
                    }
                    if let Some(daemon) = remaining {
                        let _ = self.ask_to_force_restart(daemon);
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

    #[cfg(not(target_family = "wasm"))]
    fn should_show_attach_result(&self) -> bool {
        self.ui.is_degraded_diagnosis_open()
            || self.degraded_diagnosis_modal.active_action.is_some()
    }

    /// Takes over a prepared bridge. `kept_error` stays shown before what the bridge reports.
    #[cfg(not(target_family = "wasm"))]
    fn attach_prepared_bridge(
        &mut self,
        prepared: crate::bridge::PreparedBridgeReinit,
        kept_error: Option<String>,
    ) {
        let should_update_modal = self.should_show_attach_result();
        self.bridge_link.record_attach_error(None);
        self.apply_reinitialized_bridge(GuiEngineBridge::finish_reinit(prepared));
        let reported = self.last_error.take();
        self.last_error = join_messages(kept_error, reported.as_deref());
        if should_update_modal {
            self.show_degraded_recovery_result(
                "Audio engine reconnected.",
                "Audio engine reconnected with a problem",
            );
        }
    }

    /// Attaches to a daemon that answers while no bridge is connected, without an operation of the
    /// user, and returns `true` when something shown has changed (root ADR 0253).
    #[cfg(not(target_family = "wasm"))]
    fn poll_auto_attach(&mut self) -> bool {
        if self.bridge.is_some()
            || self.is_bridge_reinit_in_progress()
            || self.resident.is_quit_committed()
        {
            self.bridge_link.stop_auto_attach();
            return false;
        }
        match self.bridge_link.poll_auto_attach() {
            None => false,
            Some(AutoAttachEvent::Attached(prepared)) => {
                let not_running = voxid::engine::EngineError::NotRunning.to_string();
                let unrelated = self.last_error.take().filter(|message| {
                    *message != not_running && !self.bridge_link.is_attach_error(message)
                });
                self.bridge_link.record_reinit_outcome(None);
                self.attach_prepared_bridge(*prepared, unrelated);
                true
            }
            Some(AutoAttachEvent::Refused(err)) => {
                let changed = self.bridge_link.record_refusal(&err);
                let is_replaceable = self
                    .last_error
                    .as_deref()
                    .is_none_or(|message| self.bridge_link.is_attach_error(message));
                let message = err.to_string();
                if !is_replaceable || self.last_error.as_ref() == Some(&message) {
                    return changed;
                }
                self.last_error = Some(message.clone());
                self.bridge_link.record_attach_error(Some(message));
                true
            }
        }
    }

    /// Shows a daemon that stopped, came back, or changed whether it responds, without the GUI
    /// asking for it, and returns `true` when it did (ADR 0174, root ADR 0243). Asks nothing while
    /// the daemon stays the same.
    pub(crate) fn follow_daemon(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(bridge) = self.bridge.as_mut() else {
                return false;
            };
            let silence_changed = bridge.take_silence_change();
            if silence_changed
                && self
                    .last_error
                    .as_deref()
                    .is_some_and(crate::bridge::daemon_poll::is_not_responding_message)
            {
                self.last_error = None;
            }
            let change = self.bridge_link.observe_daemon(
                bridge.daemon_lifecycle_state(),
                bridge.daemon_reconnect_count(),
            );
            let reattached = bridge.take_reattached();
            match change {
                Some(DaemonChange::Lost) => {
                    let status = &mut self.state.audio_status;
                    status.running = false;
                    status.recording_active = false;
                    status.howling_tripped = false;
                    status.current_attenuation_db = 0.0;
                    self.deck.forget_playback();
                    // The next daemon reads `config.toml` when it starts.
                    let _ = self.dispatch_effect(BridgeEffect::FlushPendingSave);
                    return true;
                }
                Some(DaemonChange::Returned) => {}
                Some(DaemonChange::Reconnected) if !reattached => {
                    bridge.begin_reattach();
                    return silence_changed;
                }
                _ if !reattached => return silence_changed,
                _ => {}
            }
            if let Some(status) = bridge.last_attached_status() {
                self.recording_status_notice = status.recording_error.clone();
                self.state.audio_status = status;
            }
            self.show_bridge_config();
            self.invalidate_playback_state();
            // Left by an operation that found no daemon; it would keep the state `DEGRADED`.
            let not_running = voxid::engine::EngineError::NotRunning.to_string();
            if self.last_error.as_ref() == Some(&not_running) {
                self.last_error = None;
            }
            self.clear_ipc_timeout_messages();
            true
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Removes the messages about a missing answer, for when the daemon has answered again and its
    /// configuration is shown.
    #[cfg(not(target_family = "wasm"))]
    fn clear_ipc_timeout_messages(&mut self) {
        use voxid::engine::is_ipc_timeout_message;
        if self
            .last_error
            .as_deref()
            .is_some_and(is_ipc_timeout_message)
        {
            self.last_error = None;
        }
        if let Some(DegradedRecoveryFeedback::Failed { message }) =
            &self.degraded_diagnosis_modal.feedback
            && is_ipc_timeout_message(message)
        {
            self.degraded_diagnosis_modal.feedback = None;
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
