//! When a virtual device that is switched ON or OFF is switched in the backend
//! (docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::backend::DeviceDirection;

/// The bus fades out for up to 500 ms, and the driver returns silence at once.
const OFF_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Toggle {
    /// What the backend has been told.
    is_on: bool,
    off_since: Option<Instant>,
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
        };
        self.0.insert(device, toggle);
    }

    pub(super) fn remove(&mut self, device: &(DeviceDirection, String)) {
        self.0.remove(device);
    }

    /// Whether the backend must be told now that `device` is `wants_on`. It counts as told then,
    /// so a failure is reported once.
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
            return false;
        }
        if !wants_on {
            let since = *toggle.off_since.get_or_insert(now);
            if now.saturating_duration_since(since) < OFF_DELAY {
                return false;
            }
        }
        toggle.is_on = wants_on;
        toggle.off_since = None;
        true
    }
}
