//! Linux PipeWire virtual audio device backend for `voxid`
//! (docs/adr/0002-virtual-audio-device-backend.md).
//!
//! `PipeWireBackend` is gated on `target_os = "linux"` and maps virtual inputs
//! to `Audio/Source` and virtual outputs to `Audio/Sink` via `MemoryAudioBackend`
//! slots. Live `pipewire-rs` daemon registration is stubbed and not verified on macOS.

#[cfg(target_os = "linux")]
pub mod linux {
    use voxid::backend::{
        AudioBackend, AudioBackendError, BackendCapabilities, DeviceDirection, DeviceId,
        DeviceLifecycleState, MemoryAudioBackend, RealtimeAudioSlice, VirtualDeviceSpec,
    };

    /// PipeWire `media.class` value for a virtual device direction.
    #[must_use]
    pub const fn media_class(direction: DeviceDirection) -> &'static str {
        match direction {
            DeviceDirection::Input => "Audio/Source",
            DeviceDirection::Output => "Audio/Sink",
        }
    }

    /// PipeWire virtual audio device backend (stubbed node lifecycle over [`MemoryAudioBackend`]).
    pub struct PipeWireBackend {
        inner: MemoryAudioBackend,
    }

    impl Default for PipeWireBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl PipeWireBackend {
        /// Creates a new `PipeWireBackend` with default 32-in / 32-out slot capacity.
        #[must_use]
        pub fn new() -> Self {
            Self {
                inner: MemoryAudioBackend::new(),
            }
        }

        /// Processes one PipeWire audio callback block without heap allocation or locking.
        pub fn process_audio_block(&self, slice: &mut RealtimeAudioSlice<'_>) {
            self.inner.process_realtime_slice(slice);
        }
    }

    impl AudioBackend for PipeWireBackend {
        fn capabilities(&self) -> BackendCapabilities {
            self.inner.capabilities()
        }

        fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
            self.inner.add_device(spec)
        }

        fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
            self.inner.remove_device(id)
        }

        fn set_device_enabled(
            &mut self,
            id: DeviceId,
            enabled: bool,
        ) -> Result<(), AudioBackendError> {
            self.inner.set_device_enabled(id, enabled)
        }

        fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
            self.inner.device_state(id)
        }

        fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
            self.inner.list_devices()
        }
    }
}
