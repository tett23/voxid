//! Unidirectional action and effect dispatch layer for `VoxidApp`
//! (root ADR 0178 Phase 5, invariant `I4`).

use voxid::config::{VoxidConfig, WindowBoundsConfig};

use super::{GRAPH_UNDO_LIMIT, VoxidApp};
pub use crate::state_actions::{SessionAudioState, StateAction, reduce, reduce_with_session};

/// Typed state transition dispatched through [`VoxidApp::dispatch_action`].
pub type AppAction = StateAction;

/// Side-effect command that does not run a `VoxidConfig` reducer transition
/// (root ADR 0178, invariant `I4`).
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeEffect {
    FlushPendingSave,
    FlushDebouncedSave,
    SaveConfigNow,
    StartDaemonRestart,
    ReloadConfigFromDisk,
    ResetHowlingGuard,
    StopFileSource(String),
    StopFoleyPreview,
    SetWindowBounds(WindowBoundsConfig),
}

/// Alias for [`BridgeEffect`] at the `VoxidApp` boundary.
pub type AppEffect = BridgeEffect;

/// Returns `true` when `inputs` changed in a way that triggers a stream rebuild and
/// `BgmDeckProcessor::new` reset on the engine side (`reconciler.rs:303-318`, ADR 0215).
fn inputs_require_stream_rebuild(a: &VoxidConfig, b: &VoxidConfig) -> bool {
    a.inputs.len() != b.inputs.len()
        || a.inputs.iter().zip(b.inputs.iter()).any(|(c, d)| {
            c.id != d.id
                || c.source_kind != d.source_kind
                || c.app_selector != d.app_selector
                || c.driver_device != d.driver_device
                || c.audio_file != d.audio_file
                || c.mute_system_output != d.mute_system_output
        })
}

impl VoxidApp {
    /// Synchronizes `self.desired_config` from `bridge.committed_config()` and re-projects `self.state`.
    pub fn sync_desired_from_bridge(&mut self) {
        let prev_graph = self.desired_config.graph.clone();
        let prev_se_queues = self.desired_config.se_queues.clone();
        if let Some(bridge) = &self.bridge {
            self.desired_config = bridge.committed_config().clone();
        }
        if self.desired_config.graph != prev_graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != prev_se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        self.project_desired_config_into_state();
    }

    pub(crate) fn commit_config_snapshot(
        &mut self,
        next: VoxidConfig,
        record_undo: bool,
    ) -> Result<(), String> {
        let prev = self.desired_config.clone();
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.commit(next.clone()) {
                let msg = err.to_string();
                self.desired_config = prev;
                self.last_error = Some(msg.clone());
                return Err(msg);
            }
            self.desired_config = bridge.committed_config().clone();
        } else {
            next.validate().map_err(|err| {
                let msg = err.to_string();
                self.last_error = Some(msg.clone());
                msg
            })?;
            self.desired_config = next.normalized();
        }
        if record_undo && prev != self.desired_config {
            self.push_config_undo(prev.clone());
        }
        if self.desired_config.graph != prev.graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != prev.se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        self.project_desired_config_into_state();
        self.last_error = None;
        self.drain_bridge_warnings();
        Ok(())
    }

    /// Reduces `action` against `(self.desired_config, self.session_audio)`, commits changes
    /// synchronously to `bridge`, projects `self.state`, and optionally records an undo snapshot
    /// (ADR 0158, root ADR 0178 `I4`).
    pub fn commit_config_with_action(&mut self, action: AppAction, record_undo: bool) -> bool {
        let prev_cfg = self.desired_config.clone();
        let prev_session = self.session_audio;
        let (next_cfg, next_session) = match reduce_with_session(&prev_cfg, &prev_session, action) {
            Ok(pair) => pair,
            Err(err) => {
                self.last_error = Some(err.to_string());
                return false;
            }
        };

        if next_session != prev_session {
            if let Some(bridge) = &mut self.bridge
                && let Err(err) = bridge.set_master_bypass(next_session.master_bypass)
            {
                self.desired_config = prev_cfg;
                self.session_audio = prev_session;
                self.state.master_bypass = prev_session.master_bypass;
                self.last_error = Some(err.to_string());
                return false;
            }
            self.session_audio = next_session;
            self.state.master_bypass = next_session.master_bypass;
        }

        if next_cfg != prev_cfg {
            if let Some(bridge) = &mut self.bridge {
                if let Err(err) = bridge.commit(next_cfg.clone()) {
                    self.desired_config = prev_cfg;
                    self.session_audio = prev_session;
                    self.state.master_bypass = prev_session.master_bypass;
                    self.last_error = Some(err.to_string());
                    return false;
                }
                self.desired_config = bridge.committed_config().clone();
            } else {
                self.desired_config = next_cfg;
            }
            if record_undo && prev_cfg != self.desired_config {
                self.push_config_undo(prev_cfg.clone());
            }
            if self.desired_config.graph != prev_cfg.graph {
                self.bump_graph_revision();
            }
            if self.desired_config.se_queues != prev_cfg.se_queues {
                let _ = self.refresh_se_queue_statuses();
            }
            self.project_desired_config_into_state();
            self.drain_bridge_warnings();
        } else {
            self.state.master_bypass = self.session_audio.master_bypass;
        }
        self.last_error = None;
        true
    }

    /// Dispatches a live state transition through `reduce_with_session` and `bridge`
    /// without pushing an undo entry (root ADR 0178, invariant `I4`).
    pub fn dispatch_action(&mut self, action: AppAction) -> bool {
        self.commit_config_with_action(action, false)
    }

    /// Dispatches `action` and records a single undo entry if `desired_config` changed (ADR 0158).
    pub fn dispatch_with_undo(&mut self, action: AppAction) -> bool {
        self.commit_config_with_action(action, true)
    }

    /// Dispatches `action` live without recording an undo entry (ADR 0158).
    pub fn commit_config_live(&mut self, action: AppAction) -> bool {
        self.dispatch_action(action)
    }

    /// Executes a non-reducer side effect against `bridge`, recording failures in `self.last_error`
    /// (root ADR 0178, invariant `I4`).
    pub fn dispatch_effect(&mut self, effect: AppEffect) -> bool {
        match effect {
            BridgeEffect::FlushPendingSave => {
                if let Some(bridge) = &mut self.bridge
                    && let Err(err) = bridge.flush_pending_save()
                {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                true
            }
            BridgeEffect::FlushDebouncedSave => {
                if let Some(bridge) = &mut self.bridge
                    && let Err(err) = bridge.flush_debounced_save()
                {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                true
            }
            BridgeEffect::SaveConfigNow => {
                if let Some(bridge) = &mut self.bridge
                    && let Err(err) = bridge.save_config_now()
                {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                true
            }
            BridgeEffect::StartDaemonRestart => self.start_daemon_restart_now(),
            BridgeEffect::ReloadConfigFromDisk => self.poll_config_watch(),
            BridgeEffect::ResetHowlingGuard => {
                let prev_tripped = self.state.audio_status.howling_tripped;
                let prev_attenuation = self.state.audio_status.current_attenuation_db;
                self.state.audio_status.howling_tripped = false;
                self.state.audio_status.current_attenuation_db = 0.0;
                if let Some(bridge) = &mut self.bridge
                    && let Err(err) = bridge.reset_howling_guard()
                {
                    self.state.audio_status.howling_tripped = prev_tripped;
                    self.state.audio_status.current_attenuation_db = prev_attenuation;
                    self.last_error = Some(err.to_string());
                    return false;
                }
                true
            }
            BridgeEffect::StopFileSource(input_id) => {
                if let Some(bridge) = &mut self.bridge
                    && let Err(err) = bridge.stop_file_source(&input_id)
                {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                true
            }
            BridgeEffect::StopFoleyPreview => {
                if let Some(bridge) = &mut self.bridge
                    && let Err(err) = bridge.stop_foley_preview()
                {
                    self.last_error = Some(err.to_string());
                    return false;
                }
                true
            }
            BridgeEffect::SetWindowBounds(bounds) => {
                if let Some(bridge) = &mut self.bridge {
                    if let Err(err) = bridge.set_window_bounds(bounds) {
                        self.last_error = Some(err.to_string());
                        return false;
                    }
                    self.sync_desired_from_bridge();
                }
                true
            }
        }
    }

    /// Undoes the most recent `VoxidConfig` transition via `bridge.commit()` (ADR 0158).
    pub fn undo_config(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        let current = self.desired_config.clone();
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.commit(prev.clone()) {
                self.undo_stack.push_back(prev);
                self.last_error = Some(err.to_string());
                return false;
            }
            self.desired_config = bridge.committed_config().clone();
        } else {
            self.desired_config = prev;
        }
        while self.redo_stack.len() >= GRAPH_UNDO_LIMIT {
            self.redo_stack.pop_front();
        }
        if self.desired_config.graph != current.graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != current.se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        if inputs_require_stream_rebuild(&current, &self.desired_config) {
            self.bgm_playing = false;
        }
        self.redo_stack.push_back(current);
        self.project_desired_config_into_state();
        self.last_error = None;
        self.drain_bridge_warnings();
        true
    }

    /// Redoes the most recently undone `VoxidConfig` transition via `bridge.commit()` (ADR 0158).
    pub fn redo_config(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop_back() else {
            return false;
        };
        let current = self.desired_config.clone();
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.commit(next.clone()) {
                self.redo_stack.push_back(next);
                self.last_error = Some(err.to_string());
                return false;
            }
            self.desired_config = bridge.committed_config().clone();
        } else {
            self.desired_config = next;
        }
        while self.undo_stack.len() >= GRAPH_UNDO_LIMIT {
            self.undo_stack.pop_front();
        }
        if self.desired_config.graph != current.graph {
            self.bump_graph_revision();
        }
        if self.desired_config.se_queues != current.se_queues {
            let _ = self.refresh_se_queue_statuses();
        }
        if inputs_require_stream_rebuild(&current, &self.desired_config) {
            self.bgm_playing = false;
        }
        self.undo_stack.push_back(current);
        self.project_desired_config_into_state();
        self.last_error = None;
        self.drain_bridge_warnings();
        true
    }
}
