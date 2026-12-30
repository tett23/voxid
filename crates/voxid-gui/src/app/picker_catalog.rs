//! Devices and applications that the daemon lists while a device picker is open (root ADR 0278).
//!
//! The rows that a picker opened with stay where they are, so that a click cannot hit another
//! device than the one under the pointer. What is new goes to the end of the panel.

use voxid::catalog::CatalogSnapshot;
#[cfg(not(target_family = "wasm"))]
use voxid::catalog::{CatalogAppEntry, CatalogDeviceEntry};

use super::VoxidApp;

// The browser has no daemon that lists them again.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
#[derive(Debug)]
pub(super) struct PickerUpdate {
    /// The newest list, for the next time a picker opens.
    latest: CatalogSnapshot,
    /// Entries that the open picker did not have, in the order in which they were found. An entry
    /// that is gone again stays, because removing it would move the others.
    found: CatalogSnapshot,
}

#[cfg(not(target_family = "wasm"))]
impl PickerUpdate {
    fn new(shown: &CatalogSnapshot) -> Self {
        Self {
            latest: shown.clone(),
            found: CatalogSnapshot::default(),
        }
    }

    /// Takes in a newer list than `latest`. `shown` is what the picker opened with.
    fn add(&mut self, shown: &CatalogSnapshot, listed: CatalogSnapshot) {
        fn append<T: Clone>(
            shown: &[T],
            found: &mut Vec<T>,
            listed: &[T],
            is_same: impl Fn(&T, &T) -> bool,
        ) {
            for entry in listed {
                if !shown
                    .iter()
                    .chain(&*found)
                    .any(|known| is_same(known, entry))
                {
                    found.push(entry.clone());
                }
            }
        }
        let is_same_device = |a: &CatalogDeviceEntry, b: &CatalogDeviceEntry| a.uid == b.uid;
        let is_same_app = |a: &CatalogAppEntry, b: &CatalogAppEntry| {
            (a.pid, &a.bundle_id) == (b.pid, &b.bundle_id)
        };
        let found = &mut self.found;
        found.capabilities = listed.capabilities;
        append(
            &shown.physical_inputs,
            &mut found.physical_inputs,
            &listed.physical_inputs,
            is_same_device,
        );
        append(
            &shown.physical_outputs,
            &mut found.physical_outputs,
            &listed.physical_outputs,
            is_same_device,
        );
        append(
            &shown.applications,
            &mut found.applications,
            &listed.applications,
            is_same_app,
        );
        found.system_audio_available |=
            listed.system_audio_available && !shown.system_audio_available;
        self.latest = listed;
    }
}

impl VoxidApp {
    /// The newest list, which an open picker does not show in full.
    pub(super) fn latest_catalog(&self) -> &CatalogSnapshot {
        self.picker_update
            .as_ref()
            .map_or(&self.catalog_snapshot, |update| &update.latest)
    }

    /// What the open picker shows after its other rows.
    pub(super) fn found_since_picker_opened(&self) -> Option<&CatalogSnapshot> {
        self.picker_update.as_ref().map(|update| &update.found)
    }

    /// Takes over the list that came while a picker was open.
    pub(super) fn end_picker_update(&mut self) -> bool {
        let Some(update) = self.picker_update.take() else {
            return false;
        };
        self.catalog_snapshot = update.latest;
        true
    }

    /// Takes in a list from the daemon. Returns whether the screen changes.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn take_in_catalog(&mut self, listed: CatalogSnapshot) -> bool {
        if *self.latest_catalog() == listed {
            return false;
        }
        if self.ui.picker().is_none() {
            self.picker_update = None;
            self.catalog_snapshot = listed;
            return true;
        }
        let shown = &self.catalog_snapshot;
        self.picker_update
            .get_or_insert_with(|| PickerUpdate::new(shown))
            .add(shown, listed);
        true
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    fn outputs(uids: &[&str]) -> CatalogSnapshot {
        let device = |uid: &&str| CatalogDeviceEntry {
            uid: uid.to_string(),
            name: uid.to_string(),
            channels: 2,
            sample_rate_hz: 48_000,
            is_default: false,
        };
        CatalogSnapshot {
            physical_outputs: uids.iter().map(device).collect(),
            ..CatalogSnapshot::default()
        }
    }

    #[test]
    fn root_adr0278_i11_later_lists_only_append() {
        let shown = outputs(&["a", "b"]);
        let mut update = PickerUpdate::new(&shown);
        update.add(&shown, outputs(&["d", "a", "b"]));
        assert_eq!(update.found, outputs(&["d"]));
        update.add(&shown, outputs(&["y", "a"]));
        assert_eq!(update.found, outputs(&["d", "y"]));
        assert_eq!(update.latest, outputs(&["y", "a"]));
    }
}
