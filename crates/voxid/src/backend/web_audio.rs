//! Browser WebAudio / AudioWorklet backend bridge (`wasm32-unknown-unknown`).
//!
//! Runtime execution in a browser `AudioWorklet` is not verified in CI.

use super::memory::MemoryAudioBackend;
use super::{
    AudioBackend, AudioBackendError, BackendCapabilities, DeviceDirection, DeviceId,
    DeviceLifecycleState, RealtimeAudioSlice, VirtualDeviceSpec,
};

/// WebAudio backend managing virtual device slots and an `AudioWorklet` sample bridge.
pub struct WebAudioBackend {
    inner: MemoryAudioBackend,
}

impl Default for WebAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WebAudioBackend {
    /// Creates a new `WebAudioBackend` with default slot capacities.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: MemoryAudioBackend::new(),
        }
    }

    /// Pumps one `AudioWorklet` render quantum (typically 128 frames, interleaved stereo `f32`)
    /// without heap allocation or locking.
    pub fn process_worklet_block(
        &self,
        id: DeviceId,
        direction: DeviceDirection,
        enabled: bool,
        interleaved_stereo: &mut [f32],
    ) {
        let mut slice = RealtimeAudioSlice {
            id,
            direction,
            enabled,
            samples: interleaved_stereo,
        };
        self.inner.process_realtime_slice(&mut slice);
    }

    /// Pushes microphone samples captured by WebAudio into an input device ring.
    pub fn push_capture_frames(
        &self,
        id: DeviceId,
        interleaved_stereo: &[f32],
    ) -> Result<usize, AudioBackendError> {
        self.inner.write_ring_frames(id, interleaved_stereo)
    }

    /// Pulls mixed output samples for WebAudio playback from an output device ring.
    pub fn pull_playback_frames(
        &self,
        id: DeviceId,
        interleaved_stereo: &mut [f32],
    ) -> Result<usize, AudioBackendError> {
        self.inner.read_ring_frames(id, interleaved_stereo)
    }
}

impl AudioBackend for WebAudioBackend {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        self.inner.add_device(spec)
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        self.inner.remove_device(id)
    }

    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
        self.inner.rename_device(id, new_name)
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
