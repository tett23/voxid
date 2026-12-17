//! macOS `AudioServerPlugIn` HAL driver for `voxid`
//! (docs/adr/0002-virtual-audio-device-backend.md).
//!
//! On macOS, [`macos`] exposes the `AudioServerPlugInDriverInterface` COM vtable
//! and `voxid_hal_plugin_factory` symbol for `coreaudiod`. Real-time `DoIOOperation`
//! delegates audio frames through [`voxid::backend::SharedRing`] without heap
//! allocation or locks.

#[cfg(target_os = "macos")]
pub mod macos;

use voxid::backend::{
    AudioBackend, AudioBackendError, BackendCapabilities, DeviceId, DeviceLifecycleState,
    MemoryAudioBackend, RealtimeAudioSlice, VirtualDeviceSpec,
};

/// In-driver slot and shared-ring state backing the HAL plug-in.
///
/// Shared-memory IPC mapping (`shm_open` / `mmap`) between `coreaudiod` and the
/// `voxid` daemon is stubbed here via an in-process [`MemoryAudioBackend`].
pub struct HalDriverState {
    inner: MemoryAudioBackend,
}

impl Default for HalDriverState {
    fn default() -> Self {
        Self::new()
    }
}

impl HalDriverState {
    /// Creates a new driver state with 32 input and 32 output slots.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: MemoryAudioBackend::new(),
        }
    }

    /// Processes one real-time `DoIOOperation` audio block without allocating or locking.
    pub fn process_io_block(&self, slice: &mut RealtimeAudioSlice<'_>) {
        self.inner.process_realtime_slice(slice);
    }

    /// Updates peer heartbeat state for a virtual device slot.
    pub fn set_peer_alive(&self, id: DeviceId, alive: bool) -> Result<(), AudioBackendError> {
        self.inner.set_peer_alive(id, alive)
    }
}

impl AudioBackend for HalDriverState {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        self.inner.add_device(spec)
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        self.inner.remove_device(id)
    }

    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        self.inner.set_device_enabled(id, enabled)
    }

    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
        self.inner.device_state(id)
    }

    fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.inner.list_devices()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxid::backend::{AudioFormat, DeviceDirection};

    #[test]
    fn hal_driver_state_registers_and_processes_stereo_48khz_block() {
        let mut state = HalDriverState::new();
        state
            .add_device(VirtualDeviceSpec {
                id: DeviceId(1),
                name: "voxid-hal-out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();

        let mut samples = [0.5_f32; 128 * 2];
        let mut slice = RealtimeAudioSlice {
            id: DeviceId(1),
            direction: DeviceDirection::Output,
            enabled: true,
            samples: &mut samples,
        };
        state.process_io_block(&mut slice);
        // Empty ring fills silence safely.
        assert!(slice.samples.iter().all(|&s| s == 0.0_f32));
    }
}
