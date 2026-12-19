//! Linux PipeWire virtual audio device backend for `voxid`
//! (docs/adr/0002-virtual-audio-device-backend.md).
//!
//! `PipeWireBackend` is gated on `target_os = "linux"` and maps virtual inputs
//! to `Audio/Source` and virtual outputs to `Audio/Sink` via `MemoryAudioBackend`
//! slots. Live `pipewire-rs` daemon registration is stubbed and not verified on macOS.

#[cfg(target_os = "linux")]
pub mod linux {
    use std::collections::HashMap;
    use voxid::backend::{
        AudioBackend, AudioBackendError, BackendCapabilities, DeviceDirection, DeviceId,
        DeviceLifecycleState, MemoryAudioBackend, RealtimeAudioSlice, SHM_DEVICE_NAME_MAX_BYTES,
        VirtualDeviceSpec, truncate_utf8_bytes,
    };

    use voxid::driver::inspect::{PipeWireStatus, inspect_pipewire_status};

    /// PipeWire `media.class` value for a virtual device direction.
    #[must_use]
    pub const fn media_class(direction: DeviceDirection) -> &'static str {
        match direction {
            DeviceDirection::Input => "Audio/Source",
            DeviceDirection::Output => "Audio/Sink",
        }
    }

    /// Tracked PipeWire virtual node metadata for a registered device.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PipeWireNodeProperties {
        pub stable_node_id: u64,
        pub media_class: &'static str,
        pub node_description: String,
        pub node_nick: String,
        pub enabled: bool,
        pub reregister_count: u64,
    }

    /// PipeWire virtual audio device backend over [`MemoryAudioBackend`].
    pub struct PipeWireBackend {
        inner: MemoryAudioBackend,
        nodes: HashMap<DeviceId, PipeWireNodeProperties>,
        next_stable_node_id: u64,
        dynamic_property_update_supported: bool,
        daemon_connected: bool,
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
                nodes: HashMap::new(),
                next_stable_node_id: 1,
                dynamic_property_update_supported: true,
                daemon_connected: false,
            }
        }

        /// Opens the default PipeWire backend, probing daemon availability.
        ///
        /// When the PipeWire daemon is unavailable or unreachable, degrades
        /// gracefully to in-memory slot management and returns a non-fatal warning.
        #[must_use]
        pub fn open_default() -> (Self, Option<String>) {
            Self::from_probe(inspect_pipewire_status())
        }

        /// Builds a `PipeWireBackend` from an explicit [`PipeWireStatus`] probe result.
        #[must_use]
        pub fn from_probe(status: Option<PipeWireStatus>) -> (Self, Option<String>) {
            match status {
                Some(PipeWireStatus::Connected { .. }) => {
                    let mut backend = Self::new();
                    backend.daemon_connected = true;
                    (backend, None)
                }
                Some(PipeWireStatus::Unreachable { reason }) => (
                    Self::new(),
                    Some(format!(
                        "PipeWire daemon unavailable ({reason}); running in degraded in-memory mode"
                    )),
                ),
                None => (
                    Self::new(),
                    Some(
                        "PipeWire daemon status unavailable; running in degraded in-memory mode"
                            .to_string(),
                    ),
                ),
            }
        }

        /// Returns whether a live PipeWire daemon connection was detected on startup.
        #[must_use]
        pub const fn is_daemon_connected(&self) -> bool {
            self.daemon_connected
        }

        /// Configures whether dynamic PipeWire node property updates are supported
        /// or whether re-registration with a preserved stable node ID is required.
        pub fn set_dynamic_property_update_supported(&mut self, supported: bool) {
            self.dynamic_property_update_supported = supported;
        }

        /// Returns tracked PipeWire node properties for `id`, if registered.
        #[must_use]
        pub fn node_properties(&self, id: DeviceId) -> Option<&PipeWireNodeProperties> {
            self.nodes.get(&id)
        }

        /// Processes one PipeWire audio callback block without heap allocation or locking.
        pub fn process_audio_block(&self, slice: &mut RealtimeAudioSlice<'_>) {
            self.inner.process_realtime_slice(slice);
        }

        /// Enters real-time thread scheduling using [`voxid::rt_workgroup::LinuxAudioWorkgroup::new`].
        #[must_use]
        pub fn enter_rt_thread(
            &self,
            config: &voxid::rt_workgroup::RtScheduleConfig,
        ) -> voxid::rt_workgroup::RtWorkgroupGuard<voxid::rt_workgroup::LinuxAudioWorkgroup>
        {
            self.enter_rt_thread_with(voxid::rt_workgroup::LinuxAudioWorkgroup::new(), config)
        }

        /// Enters real-time thread scheduling using an injected [`voxid::rt_workgroup::AudioWorkgroup`].
        #[must_use]
        pub fn enter_rt_thread_with<W: voxid::rt_workgroup::AudioWorkgroup>(
            &self,
            workgroup: W,
            config: &voxid::rt_workgroup::RtScheduleConfig,
        ) -> voxid::rt_workgroup::RtWorkgroupGuard<W> {
            voxid::rt_workgroup::RtWorkgroupGuard::enter(workgroup, config)
        }
    }

    impl AudioBackend for PipeWireBackend {
        fn capabilities(&self) -> BackendCapabilities {
            self.inner.capabilities()
        }

        fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
            let id = spec.id;
            let direction = spec.direction;
            let enabled = spec.enabled;
            let safe_name =
                truncate_utf8_bytes(spec.name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
            self.inner.add_device(spec)?;
            let stable_node_id = self.next_stable_node_id;
            self.next_stable_node_id = self.next_stable_node_id.saturating_add(1);
            self.nodes.insert(
                id,
                PipeWireNodeProperties {
                    stable_node_id,
                    media_class: media_class(direction),
                    node_description: safe_name.clone(),
                    node_nick: safe_name,
                    enabled,
                    reregister_count: 0,
                },
            );
            Ok(())
        }

        fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
            self.inner.remove_device(id)?;
            self.nodes.remove(&id);
            Ok(())
        }

        fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
            self.inner.rename_device(id, new_name)?;
            let safe_name =
                truncate_utf8_bytes(new_name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
            if let Some(node) = self.nodes.get_mut(&id) {
                node.node_description = safe_name.clone();
                node.node_nick = safe_name;
                if !self.dynamic_property_update_supported {
                    // Preserve `stable_node_id` across safe non-audio-thread re-registration.
                    node.reregister_count = node.reregister_count.saturating_add(1);
                }
            }
            Ok(())
        }

        fn set_device_enabled(
            &mut self,
            id: DeviceId,
            enabled: bool,
        ) -> Result<(), AudioBackendError> {
            self.inner.set_device_enabled(id, enabled)?;
            if let Some(node) = self.nodes.get_mut(&id) {
                node.enabled = enabled;
            }
            Ok(())
        }

        fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
            self.inner.device_state(id)
        }

        fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
            self.inner.list_devices()
        }
    }
}
