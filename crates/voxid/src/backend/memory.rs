//! In-memory virtual audio backend for automated tests and WASI targets.

use core::sync::atomic::{AtomicU8, Ordering};

use super::ring::OwnedSharedRing;
use super::{
    AudioBackend, AudioBackendError, BackendCapabilities, DEFAULT_MAX_INPUTS, DEFAULT_MAX_OUTPUTS,
    DeviceDirection, DeviceId, DeviceLifecycleState, RealtimeAudioSlice, VirtualDeviceSpec,
};

/// Default ring buffer capacity per slot in stereo frames (8 blocks of 512 frames).
const DEFAULT_RING_FRAMES: usize = 4096;

const STATE_DISABLED: u8 = 0;
const STATE_ENABLED: u8 = 1;
const STATE_FAULTED: u8 = 2;

struct DeviceSlot {
    spec: Option<VirtualDeviceSpec>,
    state: AtomicU8,
    ring: OwnedSharedRing,
}

impl DeviceSlot {
    fn new(ring_frames: usize) -> Self {
        Self {
            spec: None,
            state: AtomicU8::new(STATE_DISABLED),
            ring: OwnedSharedRing::new(ring_frames),
        }
    }

    fn load_state(&self) -> DeviceLifecycleState {
        match self.state.load(Ordering::Acquire) {
            STATE_ENABLED => DeviceLifecycleState::Enabled,
            STATE_FAULTED => DeviceLifecycleState::Faulted,
            _ => DeviceLifecycleState::Disabled,
        }
    }

    fn store_state(&self, state: DeviceLifecycleState) {
        let code = match state {
            DeviceLifecycleState::Disabled => STATE_DISABLED,
            DeviceLifecycleState::Enabled => STATE_ENABLED,
            DeviceLifecycleState::Faulted => STATE_FAULTED,
        };
        self.state.store(code, Ordering::Release);
    }
}

/// Pre-allocated, lock-free in-memory implementation of [`AudioBackend`].
pub struct MemoryAudioBackend {
    inputs: Box<[DeviceSlot]>,
    outputs: Box<[DeviceSlot]>,
}

impl Default for MemoryAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryAudioBackend {
    /// Creates a backend with the default capacity (32 inputs, 32 outputs).
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_MAX_INPUTS, DEFAULT_MAX_OUTPUTS)
    }

    /// Creates a backend with explicit pre-allocated slot capacities.
    #[must_use]
    pub fn with_capacity(max_inputs: usize, max_outputs: usize) -> Self {
        let mut inputs = Vec::with_capacity(max_inputs);
        inputs.resize_with(max_inputs, || DeviceSlot::new(DEFAULT_RING_FRAMES));

        let mut outputs = Vec::with_capacity(max_outputs);
        outputs.resize_with(max_outputs, || DeviceSlot::new(DEFAULT_RING_FRAMES));

        Self {
            inputs: inputs.into_boxed_slice(),
            outputs: outputs.into_boxed_slice(),
        }
    }

    fn find_slot(&self, id: DeviceId) -> Option<&DeviceSlot> {
        self.inputs
            .iter()
            .chain(self.outputs.iter())
            .find(|slot| slot.spec.as_ref().is_some_and(|s| s.id == id))
    }

    fn find_slot_mut(&mut self, id: DeviceId) -> Option<&mut DeviceSlot> {
        self.inputs
            .iter_mut()
            .chain(self.outputs.iter_mut())
            .find(|slot| slot.spec.as_ref().is_some_and(|s| s.id == id))
    }

    /// Returns the direction of a registered device, if present.
    #[must_use]
    pub fn device_direction(&self, id: DeviceId) -> Option<DeviceDirection> {
        self.find_slot(id)
            .and_then(|slot| slot.spec.as_ref().map(|s| s.direction))
    }

    /// Writes interleaved stereo `f32` frames into a device's ring buffer.
    pub fn write_ring_frames(
        &self,
        id: DeviceId,
        samples: &[f32],
    ) -> Result<usize, AudioBackendError> {
        let slot = self
            .find_slot(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        Ok(slot.ring.as_view().write_frames(samples))
    }

    /// Reads interleaved stereo `f32` frames from a device's ring buffer.
    pub fn read_ring_frames(
        &self,
        id: DeviceId,
        out: &mut [f32],
    ) -> Result<usize, AudioBackendError> {
        let slot = self
            .find_slot(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        Ok(slot.ring.as_view().read_frames(out))
    }

    /// Sets the peer heartbeat flag for a device (used to test peer disconnect).
    pub fn set_peer_alive(&self, id: DeviceId, alive: bool) -> Result<(), AudioBackendError> {
        let slot = self
            .find_slot(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        slot.ring
            .as_view()
            .header()
            .peer_alive
            .store(alive, Ordering::Release);
        Ok(())
    }

    /// Processes a single real-time audio block without heap allocation or locking.
    pub fn process_realtime_slice(&self, slice: &mut RealtimeAudioSlice<'_>) {
        let Some(slot) = self.find_slot(slice.id) else {
            slice.samples.fill(0.0_f32);
            return;
        };

        let view = slot.ring.as_view();
        if !view.header().peer_alive.load(Ordering::Acquire) {
            slot.store_state(DeviceLifecycleState::Faulted);
            view.header().active.store(false, Ordering::Release);
            slice.samples.fill(0.0_f32);
            return;
        }

        if !slice.enabled || slot.load_state() != DeviceLifecycleState::Enabled {
            slice.samples.fill(0.0_f32);
            return;
        }

        match slice.direction {
            DeviceDirection::Input => {
                view.write_frames(slice.samples);
            }
            DeviceDirection::Output => {
                view.read_frames(slice.samples);
            }
        }
    }
}

impl AudioBackend for MemoryAudioBackend {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            max_inputs: self.inputs.len(),
            max_outputs: self.outputs.len(),
            supports_dynamic_hotplug: true,
        }
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        if !spec.format.is_valid() {
            return Err(AudioBackendError::UnsupportedFormat(spec.format));
        }

        if self.find_slot(spec.id).is_some() {
            return Err(AudioBackendError::DuplicateDeviceId(spec.id));
        }

        let pool = match spec.direction {
            DeviceDirection::Input => &mut self.inputs,
            DeviceDirection::Output => &mut self.outputs,
        };

        let slot = pool
            .iter_mut()
            .find(|s| s.spec.is_none())
            .ok_or(AudioBackendError::CapacityExceeded(spec.direction))?;

        let initial_state = if spec.enabled {
            DeviceLifecycleState::Enabled
        } else {
            DeviceLifecycleState::Disabled
        };
        slot.ring.reset(spec.enabled);
        slot.store_state(initial_state);
        slot.spec = Some(spec);
        Ok(())
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        let slot = self
            .find_slot_mut(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        slot.spec = None;
        slot.store_state(DeviceLifecycleState::Disabled);
        slot.ring.reset(false);
        Ok(())
    }

    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(AudioBackendError::IpcError(
                "device name must not be empty".to_string(),
            ));
        }
        let truncated = super::truncate_utf8_bytes(trimmed, super::SHM_DEVICE_NAME_MAX_BYTES);
        let slot = self
            .find_slot_mut(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        if let Some(spec) = slot.spec.as_mut() {
            spec.name = truncated.to_string();
        }
        Ok(())
    }

    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        let slot = self
            .find_slot_mut(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        if let Some(spec) = slot.spec.as_mut() {
            spec.enabled = enabled;
        }
        let next_state = if enabled {
            DeviceLifecycleState::Enabled
        } else {
            DeviceLifecycleState::Disabled
        };
        slot.store_state(next_state);
        slot.ring
            .as_view()
            .header()
            .active
            .store(enabled, Ordering::Release);
        Ok(())
    }

    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
        let slot = self
            .find_slot(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        Ok(slot.load_state())
    }

    fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.inputs
            .iter()
            .chain(self.outputs.iter())
            .filter_map(|slot| slot.spec.clone())
            .collect()
    }
}
