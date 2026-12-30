//! Keeps the slots of the virtual devices for the daemon
//! (docs/adr/0288-pin-virtual-device-shared-memory-slots.md).

use std::collections::VecDeque;
use std::path::Path;
use std::time::Instant;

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

/// Switches the virtual devices whose time has come (root ADR 0290), and logs a failure at once,
/// because no request or reload may follow that would.
pub(super) fn sync_virtual_toggles(
    runtime: &mut AudioEngineRuntime,
    now: Instant,
    recent_io_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) {
    runtime.sync_virtual_toggles(now);
    for warning in runtime.take_backend_warnings() {
        logger.warn("backend", &warning);
        crate::diagnostics::push_recent_io_warning(recent_io_warnings, warning);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::backend::{
        AudioBackendError, BackendCapabilities, DeviceId, DeviceLifecycleState, MemoryAudioBackend,
        VirtualDeviceSpec,
    };
    use crate::config::{OutputDevice, OutputTargetKind, VoxidConfig};
    use crate::engine::RuntimeMode;

    /// Fails to switch a device.
    struct NoSwitch(MemoryAudioBackend);

    impl AudioBackend for NoSwitch {
        fn capabilities(&self) -> BackendCapabilities {
            self.0.capabilities()
        }

        fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
            self.0.add_device(spec)
        }

        fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
            self.0.remove_device(id)
        }

        fn rename_device(&mut self, id: DeviceId, name: &str) -> Result<(), AudioBackendError> {
            self.0.rename_device(id, name)
        }

        fn set_device_enabled(&mut self, _: DeviceId, _: bool) -> Result<(), AudioBackendError> {
            Err(AudioBackendError::IpcError("no switch".to_string()))
        }

        fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
            self.0.device_state(id)
        }

        fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
            self.0.list_devices()
        }
    }

    #[test]
    fn adr0290_failed_off_is_logged_in_the_same_round() {
        let dir = std::env::temp_dir().join(format!("vx290-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut config = VoxidConfig::default();
        let mut output = OutputDevice::new("out", "out");
        output.target_kind = OutputTargetKind::Virtual;
        output.enabled = true;
        config.outputs = vec![output];
        let mut logger = DaemonLogger::open(&config, Some(&dir));
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                .unwrap();
        runtime.attach_virtual_backend(Box::new(NoSwitch(MemoryAudioBackend::new())));
        config.outputs[0].enabled = false;
        runtime.sync_config(config);

        let mut recent = VecDeque::new();
        let start = Instant::now();
        for seconds in [1, 2, 60] {
            let now = start + Duration::from_secs(seconds);
            sync_virtual_toggles(&mut runtime, now, &mut recent, &mut logger);
            let log = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
            assert_eq!(log.matches("no switch").count(), 1, "{seconds} s: {log}");
            assert_eq!(recent.len(), 1, "{seconds} s");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
