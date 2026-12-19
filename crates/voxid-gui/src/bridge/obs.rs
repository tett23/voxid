//! `obs` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

impl GuiEngineBridge {
    /// Returns a human-readable OBS WebSocket connection lifecycle label.
    #[must_use]
    pub fn obs_connection_state_label(&self) -> &'static str {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.obs_connection_state.label()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            if self.config.obs_websocket.enabled {
                "Disconnected"
            } else {
                "Disabled"
            }
        }
    }

    /// Returns recent redacted OBS WebSocket warnings.
    #[must_use]
    pub fn obs_warnings(&self) -> &[String] {
        &self.obs_warnings
    }

    /// Updates `[obs_websocket]` settings, validates invariants, and restarts the worker thread.
    pub fn update_obs_websocket_config(
        &mut self,
        obs_cfg: voxid::config::ObsWebSocketConfig,
    ) -> Result<(), EngineError> {
        voxid::config::validate_obs_websocket_config(&obs_cfg)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let mut next = self.config.clone();
        next.obs_websocket = obs_cfg.clone();
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config = next.normalized();
        if let Some(rt) = self.runtime.as_mut() {
            rt.sync_config(self.config.clone());
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.obs_ws_client = None;
            if obs_cfg.enabled {
                match ObsWebSocketClient::start(&obs_cfg) {
                    Ok(Some(client)) => {
                        self.obs_connection_state = client.state();
                        self.obs_ws_client = Some(client);
                    }
                    Ok(None) => {
                        self.obs_connection_state = ObsConnectionState::Disabled;
                    }
                    Err(err) => {
                        self.obs_connection_state = ObsConnectionState::Disconnected;
                        self.push_obs_warning(err.to_string());
                        self.mark_dirty();
                        return Err(err);
                    }
                }
            } else {
                self.obs_connection_state = ObsConnectionState::Disabled;
            }
        }
        self.mark_dirty();
        Ok(())
    }

    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub(super) fn push_obs_warning(&mut self, msg: String) {
        if self.obs_warnings.len() >= 16 {
            self.obs_warnings.remove(0);
        }
        self.obs_warnings.push(msg);
    }

    /// Non-blockingly drains pending OBS WebSocket events and applies scene bindings
    /// through `EngineReconciler::diff_with_crossfade` / `commit_config_on_runtime_with_crossfade`.
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn poll_obs_events(&mut self) {
        let mut events = Vec::new();
        if let Some(client) = self.obs_ws_client.as_ref() {
            client.poll(|ev| events.push(ev));
        }
        for ev in events {
            self.handle_obs_event(ev);
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn handle_obs_event(&mut self, event: ObsInboundEvent) {
        match event {
            ObsInboundEvent::StateChanged(st) => {
                self.obs_connection_state = st;
            }
            ObsInboundEvent::Warning { message } => {
                self.push_obs_warning(message);
            }
            ObsInboundEvent::Disconnected { reason } => {
                if self.obs_connection_state == ObsConnectionState::Connected {
                    self.obs_connection_state = ObsConnectionState::Disconnected;
                }
                if let Err(err) = self.apply_obs_disconnect() {
                    self.push_obs_warning(format!(
                        "OBS disconnect policy skipped ({reason}): {err}"
                    ));
                }
            }
            ObsInboundEvent::ProgramSceneChanged { scene_name } => {
                if let Err(err) = self.apply_obs_scene(&scene_name) {
                    self.push_obs_warning(format!("OBS scene `{scene_name}` switch failed: {err}"));
                }
            }
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn apply_obs_scene(&mut self, scene_name: &str) -> Result<(), EngineError> {
        let Some(binding) = find_obs_scene_binding(&self.config.obs_websocket, scene_name).cloned()
        else {
            return Ok(());
        };
        let config_profile = if let Some(ref cp_id) = binding.config_profile_id {
            Some(
                vfs::load_config_profile(&self.config_path, cp_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let snapshot = if let Some(ref snap_id) = binding.snapshot_id {
            Some(
                vfs::load_snapshot(&self.config_path, snap_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let profile = if let Some(ref prof_id) = binding.profile_id {
            Some(
                vfs::load_profile(&self.config_path, prof_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let Some(desired) = apply_obs_scene_binding_with_config_profile(
            &self.config,
            scene_name,
            config_profile.as_ref(),
            snapshot.as_ref(),
            profile.as_ref(),
        )?
        else {
            return Ok(());
        };
        let crossfade_ms = self.config.obs_websocket.crossfade_ms;
        if let Some(rt) = self.runtime.as_mut() {
            let plan = commit_config_on_runtime_with_crossfade(
                rt,
                desired.clone(),
                self.io_driver.as_mut(),
                Some(crossfade_ms),
            )?;
            if matches!(plan, voxid::engine::ReconcilePlan::Structural { .. }) {
                self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
            }
            self.config = rt.config().clone();
            self.mark_dirty();
        } else {
            self.config = desired.normalized();
            self.mark_dirty();
        }
        Ok(())
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn apply_obs_disconnect(&mut self) -> Result<(), EngineError> {
        if self.config.obs_websocket.on_disconnect
            == voxid::config::ObsDisconnectPolicy::KeepCurrent
        {
            return Ok(());
        }
        let fallback_snap = if let Some(ref snap_id) = self.config.obs_websocket.fallback_snapshot {
            Some(
                vfs::load_snapshot(&self.config_path, snap_id)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
            )
        } else {
            None
        };
        let Some(desired) = apply_obs_disconnect_policy(&self.config, fallback_snap.as_ref())?
        else {
            return Ok(());
        };
        let crossfade_ms = self.config.obs_websocket.crossfade_ms;
        if let Some(rt) = self.runtime.as_mut() {
            let plan = commit_config_on_runtime_with_crossfade(
                rt,
                desired.clone(),
                self.io_driver.as_mut(),
                Some(crossfade_ms),
            )?;
            if matches!(plan, voxid::engine::ReconcilePlan::Structural { .. }) {
                self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
            }
            self.config = rt.config().clone();
            self.mark_dirty();
        } else {
            self.config = desired.normalized();
            self.mark_dirty();
        }
        Ok(())
    }
}
