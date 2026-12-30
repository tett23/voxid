//! When a virtual device that is switched ON or OFF is switched in the backend
//! (docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::backend::DeviceDirection;

/// The bus fades out for up to 500 ms, and the driver returns silence at once.
const OFF_DELAY: Duration = Duration::from_secs(1);

/// The pause before a switch that failed is tried again.
const RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct Toggle {
    /// What the backend has.
    is_on: bool,
    off_since: Option<Instant>,
    /// The last try, if the switch that is wanted now has failed so far.
    failed_at: Option<Instant>,
}

/// The devices that the backend publishes.
#[derive(Debug, Default)]
pub(super) struct VirtualToggles(BTreeMap<(DeviceDirection, String), Toggle>);

impl VirtualToggles {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn add(&mut self, device: (DeviceDirection, String), is_on: bool) {
        let toggle = Toggle {
            is_on,
            off_since: None,
            failed_at: None,
        };
        self.0.insert(device, toggle);
    }

    pub(super) fn remove(&mut self, device: &(DeviceDirection, String)) {
        self.0.remove(device);
    }

    /// Whether to switch `device` to `wants_on` now. Report the outcome to [`Self::switched`] or
    /// [`Self::failed`].
    pub(super) fn is_due(
        &mut self,
        device: &(DeviceDirection, String),
        wants_on: bool,
        now: Instant,
    ) -> bool {
        let Some(toggle) = self.0.get_mut(device) else {
            return false;
        };
        if toggle.is_on == wants_on {
            toggle.off_since = None;
            toggle.failed_at = None;
            return false;
        }
        if !wants_on {
            let since = *toggle.off_since.get_or_insert(now);
            if now.saturating_duration_since(since) < OFF_DELAY {
                return false;
            }
        }
        toggle
            .failed_at
            .is_none_or(|last| now.saturating_duration_since(last) >= RETRY_DELAY)
    }

    pub(super) fn switched(&mut self, device: &(DeviceDirection, String), is_on: bool) {
        self.add(device.clone(), is_on);
    }

    /// Returns whether it is the first failure of this switch.
    pub(super) fn failed(&mut self, device: &(DeviceDirection, String), now: Instant) -> bool {
        self.0
            .get_mut(device)
            .is_some_and(|toggle| toggle.failed_at.replace(now).is_none())
    }
}
