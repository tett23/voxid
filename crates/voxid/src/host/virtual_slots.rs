//! Keeps the slots of the virtual devices for the daemon
//! (docs/adr/0288-pin-virtual-device-shared-memory-slots.md).

use std::path::Path;

use crate::backend::AudioBackend;
use crate::engine::{AudioEngineRuntime, VirtualSlotFile};

use super::DaemonLogger;

/// `None` when no backend that has slots is attached.
#[derive(Default)]
pub(super) struct VirtualSlots(Option<VirtualSlotFile>);

impl VirtualSlots {
    /// Attaches `backend`, which must take the `DeviceId` as the slot number.
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    pub(super) fn attach(
        config_path: &Path,
        runtime: &mut AudioEngineRuntime,
        backend: Box<dyn AudioBackend>,
        logger: &mut DaemonLogger,
    ) -> Self {
        let (file, table, warnings) = VirtualSlotFile::open(config_path);
        for warning in warnings {
            logger.warn("virtual_slots", &warning);
        }
        runtime.attach_virtual_backend_with_slots(backend, table);
        Self(Some(file))
    }

    /// Call it after the audio devices are open again, because a write may take long.
    pub(super) fn save(&mut self, runtime: &AudioEngineRuntime, logger: &mut DaemonLogger) {
        if let Some(file) = &mut self.0
            && let Some(table) = runtime.virtual_slots()
            && let Err(err) = file.save_if_changed(table)
        {
            logger.warn("virtual_slots", &format!("not saved: {err}"));
        }
    }
}
