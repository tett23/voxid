//! OS output mute state and the records needed to restore it on exit (root ADR 0240).

use voxid::io::{OsOutputMuteBackend, OsOutputMuteGuard};
use voxid::ui_state::ChannelId;

/// ハードウェアミュート非対応時に `OS Mute` から有効化した `Mute OS Direct` の復元ガード。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OsMuteTapFallbackGuard {
    pub active: bool,
    pub previous_states: Vec<(ChannelId, bool)>,
}

/// Why the mute of the OS default output device did not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputDeviceMuteError {
    /// No device to mute, or the device has no mute control.
    Unsupported(String),
    /// The OS call failed.
    Failed(String),
}

/// Mute of the OS default output device, and the `Mute OS Direct` fallback used instead of it.
pub struct OsOutputMute {
    os_output_muted: bool,
    os_output_mute_guard: OsOutputMuteGuard,
    os_mute_tap_fallback: OsMuteTapFallbackGuard,
    os_output_mute_supported: bool,
    os_output_mute_backend: Box<dyn OsOutputMuteBackend>,
}

impl OsOutputMute {
    /// Reads the current mute of the default output device through `backend`.
    #[must_use]
    pub fn new(backend: Box<dyn OsOutputMuteBackend>) -> Self {
        let (muted, supported) = probe_mute_state(backend.as_ref());
        Self {
            os_output_muted: muted,
            os_output_mute_guard: OsOutputMuteGuard::default(),
            os_mute_tap_fallback: OsMuteTapFallbackGuard::default(),
            os_output_mute_supported: supported,
            os_output_mute_backend: backend,
        }
    }

    /// Whether the OS default output device is muted.
    #[must_use]
    pub const fn is_output_muted(&self) -> bool {
        self.os_output_muted
    }

    /// Whether the OS default output device has a mute control.
    #[must_use]
    pub const fn is_output_mute_supported(&self) -> bool {
        self.os_output_mute_supported
    }

    /// Whether the current mute was applied here, so that exiting can undo it.
    #[must_use]
    pub const fn has_applied_output_mute(&self) -> bool {
        self.os_output_mute_guard.voxid_applied_mute
    }

    /// `Mute OS Direct` fallback and the channel states to restore.
    #[must_use]
    pub const fn tap_fallback(&self) -> &OsMuteTapFallbackGuard {
        &self.os_mute_tap_fallback
    }

    /// Returns the label and active state for the top-bar `OS Mute` toggle (ADR 0132, ADR 0135).
    #[must_use]
    pub const fn presentation(&self) -> (&'static str, bool) {
        if self.os_mute_tap_fallback.active {
            ("OS Mute (Tap)", true)
        } else if self.os_output_muted {
            ("OS Mute: ON", true)
        } else {
            ("OS Mute", false)
        }
    }

    /// Toggles the mute of the OS default output device and records what to restore on exit.
    pub fn toggle_output_device(&mut self) -> Result<(), OutputDeviceMuteError> {
        let Some(uid) = self.os_output_mute_backend.default_output_uid() else {
            self.os_output_mute_supported = false;
            return Err(OutputDeviceMuteError::Unsupported(
                "No OS default output device available".to_string(),
            ));
        };
        if !self.os_output_mute_backend.is_mute_settable(&uid) {
            self.os_output_mute_supported = false;
            return Err(OutputDeviceMuteError::Unsupported(format!(
                "OS default output device `{uid}` does not support mute control (use Mute OS Direct on System Audio instead)"
            )));
        }
        let current_muted = self
            .os_output_mute_backend
            .get_mute(&uid)
            .map_err(OutputDeviceMuteError::Failed)?;
        let target_muted = !current_muted;
        self.os_output_mute_backend
            .set_mute(&uid, target_muted)
            .map_err(OutputDeviceMuteError::Failed)?;
        self.os_output_muted = target_muted;
        self.os_output_mute_supported = true;
        if target_muted {
            if !self.os_output_mute_guard.voxid_applied_mute {
                self.os_output_mute_guard
                    .record_applied_mute(uid, current_muted);
            }
        } else {
            self.os_output_mute_guard.clear();
        }
        Ok(())
    }

    /// Records that `Mute OS Direct` was enabled on channels that had `previous_states`.
    pub fn activate_tap_fallback(&mut self, previous_states: Vec<(ChannelId, bool)>) {
        self.os_mute_tap_fallback = OsMuteTapFallbackGuard {
            active: true,
            previous_states,
        };
    }

    /// Ends the `Mute OS Direct` fallback and returns the channel states to restore, or `None`
    /// when it was not active.
    pub fn end_tap_fallback(&mut self) -> Option<Vec<(ChannelId, bool)>> {
        std::mem::take(&mut self.os_mute_tap_fallback.active)
            .then(|| std::mem::take(&mut self.os_mute_tap_fallback.previous_states))
    }

    /// Restores the mute of the OS default output device if it was applied here.
    pub fn restore_output_device(&mut self) {
        self.os_output_mute_guard
            .restore(self.os_output_mute_backend.as_ref());
    }

    /// Replaces the backend, reads its state, and forgets what to restore.
    pub fn replace_backend_for_test(&mut self, backend: Box<dyn OsOutputMuteBackend>) {
        let (muted, supported) = probe_mute_state(backend.as_ref());
        self.os_output_mute_backend = backend;
        self.os_output_muted = muted;
        self.os_output_mute_supported = supported;
        self.os_output_mute_guard.clear();
    }
}

/// Returns `(muted, supported)` of the OS default output device.
fn probe_mute_state(backend: &dyn OsOutputMuteBackend) -> (bool, bool) {
    let Some(uid) = backend.default_output_uid() else {
        return (false, false);
    };
    if !backend.is_mute_settable(&uid) {
        return (false, false);
    }
    match backend.get_mute(&uid) {
        Ok(muted) => (muted, true),
        Err(_) => (false, false),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    struct FakeBackend {
        uid: Option<&'static str>,
        settable: bool,
        fail_set: bool,
        muted: Rc<Cell<bool>>,
    }

    impl OsOutputMuteBackend for FakeBackend {
        fn default_output_uid(&self) -> Option<String> {
            self.uid.map(str::to_string)
        }

        fn is_mute_settable(&self, _uid: &str) -> bool {
            self.settable
        }

        fn get_mute(&self, _uid: &str) -> Result<bool, String> {
            Ok(self.muted.get())
        }

        fn set_mute(&self, _uid: &str, muted: bool) -> Result<(), String> {
            if self.fail_set {
                return Err("denied".to_string());
            }
            self.muted.set(muted);
            Ok(())
        }
    }

    fn mute(
        uid: Option<&'static str>,
        settable: bool,
        fail_set: bool,
        initially_muted: bool,
    ) -> (OsOutputMute, Rc<Cell<bool>>) {
        let muted = Rc::new(Cell::new(initially_muted));
        let state = OsOutputMute::new(Box::new(FakeBackend {
            uid,
            settable,
            fail_set,
            muted: Rc::clone(&muted),
        }));
        (state, muted)
    }

    #[test]
    fn adr0240_a4_output_mute_is_restored_once() {
        let (mut state, device) = mute(Some("spk"), true, false, false);
        assert_eq!(state.toggle_output_device(), Ok(()));
        assert!(device.get() && state.is_output_muted() && state.has_applied_output_mute());
        assert_eq!(state.presentation(), ("OS Mute: ON", true));

        state.restore_output_device();
        assert!(!device.get() && !state.has_applied_output_mute());
        device.set(true);
        state.restore_output_device();
        assert!(device.get(), "a second restore does nothing");
    }

    #[test]
    fn adr0240_a4_unmuting_a_device_muted_elsewhere_leaves_nothing_to_restore() {
        let (mut state, device) = mute(Some("spk"), true, false, true);
        assert!(state.is_output_muted());
        assert_eq!(state.toggle_output_device(), Ok(()));
        assert!(!device.get() && !state.has_applied_output_mute());
    }

    #[test]
    fn adr0240_a4_output_mute_errors_keep_the_mute() {
        for (uid, settable) in [(None, true), (Some("hdmi"), false)] {
            let (mut state, _) = mute(uid, settable, false, false);
            assert!(!state.is_output_mute_supported());
            assert!(matches!(
                state.toggle_output_device(),
                Err(OutputDeviceMuteError::Unsupported(_))
            ));
            assert!(!state.is_output_muted());
        }
        let (mut state, _) = mute(Some("spk"), true, true, false);
        assert_eq!(
            state.toggle_output_device(),
            Err(OutputDeviceMuteError::Failed("denied".to_string()))
        );
        assert!(!state.is_output_muted() && !state.has_applied_output_mute());
    }

    #[test]
    fn adr0240_a4_tap_fallback_returns_previous_states_once() {
        let (mut state, _) = mute(None, false, false, false);
        assert_eq!(state.end_tap_fallback(), None);
        let previous = vec![(ChannelId(0), false), (ChannelId(2), true)];
        state.activate_tap_fallback(previous.clone());
        assert_eq!(state.presentation(), ("OS Mute (Tap)", true));
        assert_eq!(state.end_tap_fallback(), Some(previous));
        assert_eq!(*state.tap_fallback(), OsMuteTapFallbackGuard::default());
        assert_eq!(state.end_tap_fallback(), None);
    }
}
