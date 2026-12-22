//! `VoxidApp` adapters that apply [`OsOutputMute`] through the bridge (root ADR 0240).

use super::*;

impl VoxidApp {
    /// Returns the OS output mute state.
    #[must_use]
    pub const fn os_mute(&self) -> &OsOutputMute {
        &self.os_mute
    }

    /// Returns the OS output mute state for integration tests to change.
    pub const fn os_mute_mut_for_test(&mut self) -> &mut OsOutputMute {
        &mut self.os_mute
    }

    /// Replaces the OS output mute backend (for unit/GUI tests) and refreshes state.
    pub fn set_os_output_mute_backend_for_test(&mut self, backend: Box<dyn OsOutputMuteBackend>) {
        self.os_mute.replace_backend_for_test(backend);
    }

    /// Returns the label and active state for the top-bar `OS Mute` toggle (ADR 0132, ADR 0135).
    pub fn os_output_mute_presentation(&self) -> (&'static str, bool) {
        self.os_mute.presentation()
    }

    fn restore_os_mute_tap_fallback(&mut self) {
        let Some(previous_states) = self.os_mute.end_tap_fallback() else {
            return;
        };
        let mut first_err = None;
        if let Some(bridge) = &mut self.bridge {
            for (cid, prev_muted) in previous_states {
                if let Err(err) = bridge.set_system_audio_mute_direct(cid, prev_muted)
                    && first_err.is_none()
                {
                    first_err = Some(err.to_string());
                }
            }
            self.sync_desired_from_bridge();
        }
        self.last_error = first_err;
    }

    fn try_enable_os_mute_tap_fallback(&mut self, unsupported_msg: String) {
        let sys_channels: Vec<(ChannelId, bool)> = self
            .bridge
            .as_ref()
            .map(|b| {
                b.config()
                    .inputs
                    .iter()
                    .enumerate()
                    .filter(|(_, dev)| {
                        dev.source_kind == InputSourceKind::SystemAudio && dev.enabled
                    })
                    .map(|(idx, dev)| (ChannelId(idx as u32), dev.mute_system_output))
                    .collect()
            })
            .unwrap_or_default();
        if sys_channels.is_empty() {
            self.last_error = Some(unsupported_msg);
            return;
        }
        let Some(bridge) = &mut self.bridge else {
            self.last_error = Some(unsupported_msg);
            return;
        };
        let mut applied: Vec<(ChannelId, bool)> = Vec::with_capacity(sys_channels.len());
        for &(cid, prev_muted) in &sys_channels {
            if let Err(err) = bridge.set_system_audio_mute_direct(cid, true) {
                let mut msg = err.to_string();
                for &(rev_cid, rev_prev) in applied.iter().rev() {
                    if let Err(rb_err) = bridge.set_system_audio_mute_direct(rev_cid, rev_prev) {
                        msg.push_str(&format!(
                            "; rollback failed for channel {}: {rb_err}",
                            rev_cid.0
                        ));
                    }
                }
                self.sync_desired_from_bridge();
                self.last_error = Some(msg);
                return;
            }
            applied.push((cid, prev_muted));
        }
        self.sync_desired_from_bridge();
        self.os_mute.activate_tap_fallback(sys_channels);
        self.last_error = None;
    }

    /// Toggles OS output muting: prefers `Mute OS Direct` (`CATapMuted`) on enabled `SystemAudio`
    /// inputs when any enabled `SystemAudio` input is present and hardware mute is not already active,
    /// and otherwise toggles the OS default output device (`kAudioDevicePropertyMute`) with
    /// automatic fallback to `Mute OS Direct` on unsupported devices (ADR 0132, ADR 0135, ADR 0150, ADR 0154).
    pub fn toggle_os_output_mute(&mut self) {
        if self.os_mute.tap_fallback().active {
            self.restore_os_mute_tap_fallback();
            return;
        }
        if !self.os_mute.is_output_muted() && self.has_active_system_audio_input() {
            self.try_enable_os_mute_tap_fallback(
                "No System Audio input available for Mute OS Direct".to_string(),
            );
            return;
        }
        match self.os_mute.toggle_output_device() {
            Ok(()) => self.last_error = None,
            Err(OutputDeviceMuteError::Unsupported(msg)) => {
                self.try_enable_os_mute_tap_fallback(msg);
            }
            Err(OutputDeviceMuteError::Failed(err)) => self.last_error = Some(err),
        }
    }

    /// Restores the OS default output mute state (and any active tap fallback) on clean exit.
    pub fn restore_os_output_mute_on_exit(&mut self) {
        self.os_mute.restore_output_device();
        self.restore_os_mute_tap_fallback();
    }
}
