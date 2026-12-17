//! macOS `AudioServerPlugIn` HAL driver for `voxid`
//! (docs/adr/0002-virtual-audio-device-backend.md).
//!
//! On macOS, [`macos`] exposes the `AudioServerPlugInDriverInterface` COM vtable
//! and `voxid_hal_plugin_factory` symbol for `coreaudiod`. Real-time `DoIOOperation`
//! delegates audio frames through [`voxid::backend::SharedRing`] without heap
//! allocation or locks.

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(unix)]
use core::sync::atomic::Ordering;
use voxid::backend::{
    AudioBackend, AudioBackendError, BackendCapabilities, DeviceId, DeviceLifecycleState,
    MemoryAudioBackend, RealtimeAudioSlice, VirtualDeviceSpec,
};
#[cfg(unix)]
use voxid::backend::{SHM_ARENA_INPUT_SLOTS, SHM_ARENA_MAGIC, SHM_ARENA_OUTPUT_SLOTS, ShmArena};
#[cfg(unix)]
use voxid::driver::SHM_PROTOCOL_VERSION;

/// In-driver slot and shared-ring state backing the HAL plug-in.
pub struct HalDriverState {
    inner: MemoryAudioBackend,
    #[cfg(unix)]
    shm_arena: Option<ShmArena>,
    #[cfg(unix)]
    expected_protocol: u32,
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
            #[cfg(unix)]
            shm_arena: None,
            #[cfg(unix)]
            expected_protocol: SHM_PROTOCOL_VERSION,
        }
    }

    /// Attaches to an existing POSIX `shm_open`/`mmap` arena by name (non-realtime).
    #[cfg(unix)]
    pub fn attach_shm(
        &mut self,
        name: &str,
        expected_protocol: u32,
    ) -> Result<(), AudioBackendError> {
        self.expected_protocol = expected_protocol;
        let arena = ShmArena::open_existing(name)?;
        self.shm_arena = Some(arena);
        Ok(())
    }

    /// Processes one real-time `DoIOOperation` audio block without allocating or locking.
    pub fn process_io_block(&self, slice: &mut RealtimeAudioSlice<'_>) {
        #[cfg(unix)]
        if let Some(arena) = &self.shm_arena {
            let hdr = arena.header();
            if hdr.magic != SHM_ARENA_MAGIC
                || hdr.protocol_version != self.expected_protocol
                || !hdr.peer_alive.load(Ordering::Acquire)
                || !slice.enabled
            {
                slice.samples.fill(0.0_f32);
                return;
            }
            let slot_idx = match slice.direction {
                voxid::backend::DeviceDirection::Input => {
                    let idx = slice.id.0 as usize;
                    if idx < SHM_ARENA_INPUT_SLOTS {
                        Some(idx)
                    } else {
                        None
                    }
                }
                voxid::backend::DeviceDirection::Output => {
                    let idx = slice.id.0 as usize;
                    if idx < SHM_ARENA_OUTPUT_SLOTS {
                        Some(SHM_ARENA_INPUT_SLOTS + idx)
                    } else {
                        None
                    }
                }
            };
            if let Some(slot) = slot_idx.and_then(|i| arena.slot(i)) {
                match slice.direction {
                    voxid::backend::DeviceDirection::Input => {
                        let _ = slot.write_frames(slice.samples);
                    }
                    voxid::backend::DeviceDirection::Output => {
                        let _ = slot.read_frames_or_silence(slice.samples);
                    }
                }
                return;
            }
            slice.samples.fill(0.0_f32);
            return;
        }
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
