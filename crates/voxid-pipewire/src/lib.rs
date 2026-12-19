//! Linux PipeWire virtual audio device backend for `voxid`
//! (docs/adr/0002-virtual-audio-device-backend.md,
//! docs/adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md).
//!
//! `PipeWireBackend` is gated on `target_os = "linux"`, maps virtual inputs
//! to `Audio/Sink` and virtual outputs to `Audio/Source`, and shares audio
//! frames lock-free through [`voxid::backend::VirtualRingArena`]. When the
//! `native-pipewire` feature is enabled, live PipeWire nodes are managed on a
//! dedicated `voxid-pw-loop` thread using the `pipewire` crate (`0.9`).

#[cfg(all(target_os = "linux", feature = "native-pipewire"))]
mod native;

#[cfg(target_os = "linux")]
pub mod linux {
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    use voxid::backend::{
        AudioBackend, AudioBackendError, BackendCapabilities, DEFAULT_MAX_INPUTS,
        DEFAULT_MAX_OUTPUTS, DeviceDirection, DeviceId, DeviceLifecycleState, RealtimeAudioSlice,
        SHM_DEVICE_NAME_MAX_BYTES, VirtualDeviceSpec, VirtualRingArena, truncate_utf8_bytes,
    };
    use voxid::driver::inspect::PipeWireStatus;
    #[cfg(not(feature = "native-pipewire"))]
    use voxid::driver::inspect::inspect_pipewire_status;
    use voxid::rt_workgroup::{
        AudioWorkgroup, LinuxAudioWorkgroup, RtScheduleConfig, RtWorkgroupGuard,
    };

    /// Maximum number of retained non-fatal warnings in the bounded queue.
    pub const MAX_WARNING_QUEUE_LEN: usize = 64;

    /// Appends a warning message to the bounded FIFO warning queue, dropping the
    /// oldest entry when capacity is reached. Never call from a real-time thread.
    pub(crate) fn push_bounded_warning(queue: &Arc<Mutex<VecDeque<String>>>, message: String) {
        if let Ok(mut guard) = queue.lock() {
            while guard.len() >= MAX_WARNING_QUEUE_LEN {
                let _ = guard.pop_front();
            }
            guard.push_back(message);
        }
    }

    /// PipeWire `media.class` value for a virtual device direction (ADR 0190).
    ///
    /// - `DeviceDirection::Input` (`InputSourceKind::Virtual`, apps play audio
    ///   into `voxid`): `"Audio/Sink"`.
    /// - `DeviceDirection::Output` (`OutputTargetKind::Virtual`, `voxid` supplies
    ///   mixed audio to apps such as OBS Studio as a microphone): `"Audio/Source"`.
    #[must_use]
    pub const fn media_class(direction: DeviceDirection) -> &'static str {
        match direction {
            DeviceDirection::Input => "Audio/Sink",
            DeviceDirection::Output => "Audio/Source",
        }
    }

    /// Returns the stable PipeWire `node.name` identifier (`voxid.in.<id>` or
    /// `voxid.out.<id>`) that remains invariant across display name changes.
    #[must_use]
    pub fn stable_node_name(direction: DeviceDirection, id: DeviceId) -> String {
        let tag = match direction {
            DeviceDirection::Input => "in",
            DeviceDirection::Output => "out",
        };
        format!("voxid.{tag}.{}", id.0)
    }

    /// Tracked PipeWire virtual node metadata for a registered device.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PipeWireNodeProperties {
        pub stable_node_id: u64,
        pub pipewire_node_id: Option<u32>,
        pub media_class: &'static str,
        pub node_description: String,
        pub node_nick: String,
        pub enabled: bool,
        pub reregister_count: u64,
    }

    /// Outcome of renaming a PipeWire virtual node on the control thread.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NameUpdateOutcome {
        UpdatedDynamically,
        Reregistered { pipewire_node_id: Option<u32> },
    }

    /// Non-real-time control driver boundary for managing PipeWire virtual nodes.
    pub trait PipeWireSessionDriver: Send {
        fn is_connected(&self) -> bool;
        fn server_version(&self) -> Option<&str>;
        fn create_node(
            &mut self,
            spec: &VirtualDeviceSpec,
            stable_node_id: u64,
            slot_index: usize,
            arena: &Arc<VirtualRingArena>,
        ) -> Result<Option<u32>, AudioBackendError>;
        fn update_node_name(
            &mut self,
            id: DeviceId,
            new_name: &str,
        ) -> Result<NameUpdateOutcome, AudioBackendError>;
        fn set_node_enabled(
            &mut self,
            id: DeviceId,
            enabled: bool,
        ) -> Result<(), AudioBackendError>;
        fn remove_node(&mut self, id: DeviceId) -> Result<(), AudioBackendError>;
        fn drain_warnings(&mut self) -> Vec<String>;
        fn shutdown(&mut self);
    }

    /// Registered node state owned by [`PipeWireBackend`].
    pub struct PipeWireNodeRecord {
        pub spec: VirtualDeviceSpec,
        pub slot_index: usize,
        pub props: PipeWireNodeProperties,
    }

    /// In-memory mock implementation of [`PipeWireSessionDriver`] used for
    /// degraded fallback mode and automated tests without a live daemon.
    pub struct MockPipeWireDriver {
        connected: bool,
        server_version: Option<String>,
        dynamic_property_update_supported: bool,
        next_node_id: u32,
        fail_create_message: Option<String>,
        nodes: HashMap<DeviceId, (VirtualDeviceSpec, usize, Option<u32>)>,
        removed_ids: Vec<DeviceId>,
        shutdown_called: bool,
        warnings: Vec<String>,
    }

    impl Default for MockPipeWireDriver {
        fn default() -> Self {
            Self::new(false, None)
        }
    }

    impl MockPipeWireDriver {
        #[must_use]
        pub fn new(connected: bool, server_version: Option<String>) -> Self {
            Self {
                connected,
                server_version,
                dynamic_property_update_supported: true,
                next_node_id: 100,
                fail_create_message: None,
                nodes: HashMap::new(),
                removed_ids: Vec::new(),
                shutdown_called: false,
                warnings: Vec::new(),
            }
        }

        pub fn set_dynamic_property_update_supported(&mut self, supported: bool) {
            self.dynamic_property_update_supported = supported;
        }

        pub fn set_fail_create(&mut self, message: Option<String>) {
            self.fail_create_message = message;
        }

        pub fn push_warning(&mut self, message: impl Into<String>) {
            self.warnings.push(message.into());
        }

        #[must_use]
        pub fn registered_node_count(&self) -> usize {
            self.nodes.len()
        }

        #[must_use]
        pub fn removed_ids(&self) -> &[DeviceId] {
            &self.removed_ids
        }

        #[must_use]
        pub const fn was_shutdown_called(&self) -> bool {
            self.shutdown_called
        }
    }

    impl PipeWireSessionDriver for MockPipeWireDriver {
        fn is_connected(&self) -> bool {
            self.connected
        }

        fn server_version(&self) -> Option<&str> {
            self.server_version.as_deref()
        }

        fn create_node(
            &mut self,
            spec: &VirtualDeviceSpec,
            _stable_node_id: u64,
            slot_index: usize,
            _arena: &Arc<VirtualRingArena>,
        ) -> Result<Option<u32>, AudioBackendError> {
            if let Some(ref msg) = self.fail_create_message {
                return Err(AudioBackendError::IpcError(msg.clone()));
            }
            let node_id = if self.connected {
                let id = self.next_node_id;
                self.next_node_id = self.next_node_id.saturating_add(1);
                Some(id)
            } else {
                None
            };
            self.nodes
                .insert(spec.id, (spec.clone(), slot_index, node_id));
            Ok(node_id)
        }

        fn update_node_name(
            &mut self,
            id: DeviceId,
            new_name: &str,
        ) -> Result<NameUpdateOutcome, AudioBackendError> {
            let entry = self
                .nodes
                .get_mut(&id)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            entry.0.name = new_name.to_string();
            if self.dynamic_property_update_supported {
                Ok(NameUpdateOutcome::UpdatedDynamically)
            } else {
                let new_node_id = if self.connected {
                    let nid = self.next_node_id;
                    self.next_node_id = self.next_node_id.saturating_add(1);
                    Some(nid)
                } else {
                    None
                };
                entry.2 = new_node_id;
                Ok(NameUpdateOutcome::Reregistered {
                    pipewire_node_id: new_node_id,
                })
            }
        }

        fn set_node_enabled(
            &mut self,
            id: DeviceId,
            enabled: bool,
        ) -> Result<(), AudioBackendError> {
            let entry = self
                .nodes
                .get_mut(&id)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            entry.0.enabled = enabled;
            Ok(())
        }

        fn remove_node(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
            if self.nodes.remove(&id).is_none() {
                return Err(AudioBackendError::DeviceNotFound(id));
            }
            self.removed_ids.push(id);
            Ok(())
        }

        fn drain_warnings(&mut self) -> Vec<String> {
            core::mem::take(&mut self.warnings)
        }

        fn shutdown(&mut self) {
            self.shutdown_called = true;
            self.connected = false;
        }
    }

    thread_local! {
        static PW_DATA_THREAD_RT_GUARD: RefCell<Option<RtWorkgroupGuard<LinuxAudioWorkgroup>>> =
            const { RefCell::new(None) };
    }

    /// Evaluates whether the calling scheduling policy already provides real-time
    /// priority (`SCHED_FIFO` or `SCHED_RR`) and must not be overwritten.
    #[must_use]
    pub const fn is_realtime_sched_policy(policy: libc::c_int) -> bool {
        policy == libc::SCHED_FIFO || policy == libc::SCHED_RR
    }

    /// Testable core of [`ensure_pipewire_rt_thread`]: invokes `enter_fn` only
    /// when `policy` is not already `SCHED_FIFO` or `SCHED_RR`.
    pub fn ensure_pipewire_rt_thread_for_policy<F>(policy: libc::c_int, enter_fn: F) -> bool
    where
        F: FnOnce(),
    {
        if is_realtime_sched_policy(policy) {
            return false;
        }
        enter_fn();
        true
    }

    /// Ensures the current PipeWire data thread has real-time scheduling without
    /// overwriting an existing `SCHED_FIFO` or `SCHED_RR` policy (ADR 0184, ADR 0190).
    ///
    /// When the thread is currently `SCHED_OTHER`, enters [`LinuxAudioWorkgroup`]
    /// and retains the [`RtWorkgroupGuard`] inside a data-thread `thread_local!`
    /// so it is never moved to or dropped from the control thread.
    pub fn ensure_pipewire_rt_thread(config: &RtScheduleConfig) -> bool {
        let already_entered = PW_DATA_THREAD_RT_GUARD.with(|slot| slot.borrow().is_some());
        if already_entered {
            return false;
        }
        let mut policy: libc::c_int = libc::SCHED_OTHER;
        let mut param = libc::sched_param { sched_priority: 0 };
        // SAFETY: querying the calling pthread's own scheduling policy.
        let rc = unsafe {
            libc::pthread_getschedparam(libc::pthread_self(), &raw mut policy, &raw mut param)
        };
        if rc != 0 {
            return false;
        }
        ensure_pipewire_rt_thread_for_policy(policy, || {
            let guard = RtWorkgroupGuard::enter(LinuxAudioWorkgroup::new(), config);
            PW_DATA_THREAD_RT_GUARD.with(|slot| {
                *slot.borrow_mut() = Some(guard);
            });
        })
    }

    /// PipeWire virtual audio device backend backed directly by [`VirtualRingArena`]
    /// and a pluggable [`PipeWireSessionDriver`].
    pub struct PipeWireBackend {
        arena: Arc<VirtualRingArena>,
        nodes: HashMap<DeviceId, PipeWireNodeRecord>,
        driver: Box<dyn PipeWireSessionDriver>,
        warnings: Arc<Mutex<VecDeque<String>>>,
        next_stable_node_id: u64,
        daemon_connected: bool,
    }

    impl Default for PipeWireBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl PipeWireBackend {
        /// Creates a new disconnected `PipeWireBackend` with default 32-in / 32-out
        /// [`VirtualRingArena`] capacity.
        #[must_use]
        pub fn new() -> Self {
            Self::with_driver(Box::new(MockPipeWireDriver::default()))
        }

        /// Creates a `PipeWireBackend` using the injected [`PipeWireSessionDriver`].
        #[must_use]
        pub fn with_driver(driver: Box<dyn PipeWireSessionDriver>) -> Self {
            let connected = driver.is_connected();
            Self {
                arena: Arc::new(VirtualRingArena::new()),
                nodes: HashMap::new(),
                driver,
                warnings: Arc::new(Mutex::new(VecDeque::new())),
                next_stable_node_id: 1,
                daemon_connected: connected,
            }
        }

        /// Creates a `PipeWireBackend` sharing an explicit `arena`, `warnings`
        /// queue, and `driver`.
        #[must_use]
        pub fn with_driver_and_arena(
            driver: Box<dyn PipeWireSessionDriver>,
            arena: Arc<VirtualRingArena>,
            warnings: Arc<Mutex<VecDeque<String>>>,
        ) -> Self {
            let connected = driver.is_connected();
            Self {
                arena,
                nodes: HashMap::new(),
                driver,
                warnings,
                next_stable_node_id: 1,
                daemon_connected: connected,
            }
        }

        /// Opens the default PipeWire backend, probing daemon availability without
        /// failing or hanging when PipeWire is unavailable.
        ///
        /// When `native-pipewire` is enabled, connects directly via the PipeWire
        /// socket (`PIPEWIRE_REMOTE` / `$XDG_RUNTIME_DIR/pipewire-0`). Otherwise
        /// falls back to [`inspect_pipewire_status`] and in-memory degraded mode.
        #[must_use]
        pub fn open_default() -> (Self, Option<String>) {
            #[cfg(feature = "native-pipewire")]
            {
                let arena = Arc::new(VirtualRingArena::new());
                let warnings = Arc::new(Mutex::new(VecDeque::new()));
                match crate::native::NativePipeWireDriver::connect_default(
                    Arc::clone(&arena),
                    Arc::clone(&warnings),
                ) {
                    Ok(driver) => {
                        let backend =
                            Self::with_driver_and_arena(Box::new(driver), arena, warnings);
                        (backend, None)
                    }
                    Err(reason) => {
                        let warning = format!(
                            "PipeWire daemon unavailable ({reason}); running in degraded in-memory mode"
                        );
                        push_bounded_warning(&warnings, warning.clone());
                        let backend = Self::with_driver_and_arena(
                            Box::new(MockPipeWireDriver::new(false, None)),
                            arena,
                            warnings,
                        );
                        (backend, Some(warning))
                    }
                }
            }
            #[cfg(not(feature = "native-pipewire"))]
            {
                Self::from_probe(inspect_pipewire_status())
            }
        }

        /// Builds a `PipeWireBackend` from an explicit [`PipeWireStatus`] probe result.
        #[must_use]
        pub fn from_probe(status: Option<PipeWireStatus>) -> (Self, Option<String>) {
            match status {
                Some(PipeWireStatus::Connected { server_version }) => {
                    let backend = Self::with_driver(Box::new(MockPipeWireDriver::new(
                        true,
                        Some(server_version),
                    )));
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

        /// Returns a shared handle to the underlying [`VirtualRingArena`] so
        /// `PlatformAudioIoDriver` can exchange frames lock-free.
        #[must_use]
        pub fn virtual_ring_arena(&self) -> Arc<VirtualRingArena> {
            Arc::clone(&self.arena)
        }

        /// Returns whether a live PipeWire daemon connection is active.
        #[must_use]
        pub fn is_daemon_connected(&self) -> bool {
            self.daemon_connected && self.driver.is_connected()
        }

        /// Returns the negotiated PipeWire server version string, if connected.
        #[must_use]
        pub fn server_version(&self) -> Option<&str> {
            self.driver.server_version()
        }

        /// Returns tracked PipeWire node properties for `id`, if registered.
        #[must_use]
        pub fn node_properties(&self, id: DeviceId) -> Option<&PipeWireNodeProperties> {
            self.nodes.get(&id).map(|rec| &rec.props)
        }

        /// Returns the fixed [`VirtualRingArena`] slot index for `id`, if registered.
        #[must_use]
        pub fn slot_index(&self, id: DeviceId) -> Option<usize> {
            self.nodes.get(&id).map(|rec| rec.slot_index)
        }

        /// Transitions all registered slots to [`DeviceLifecycleState::Faulted`],
        /// marks `daemon_connected = false`, and records a non-fatal warning.
        pub fn simulate_daemon_disconnect(&mut self, reason: &str) {
            self.daemon_connected = false;
            self.arena.mark_all_faulted();
            push_bounded_warning(
                &self.warnings,
                format!("PipeWire daemon disconnected ({reason}); virtual devices muted"),
            );
        }

        /// Processes one PipeWire audio callback block without heap allocation or locking.
        ///
        /// When the device is `Disabled` or `Faulted` (or not streaming-ready),
        /// output slices are filled with `0.0_f32` without calling `read_frames`
        /// so `xrun_count` is not incremented.
        pub fn process_audio_block(&self, slice: &mut RealtimeAudioSlice<'_>) {
            let Some((_, _, slot)) = self.arena.find_slot(slice.id) else {
                if slice.direction == DeviceDirection::Output {
                    slice.samples.fill(0.0_f32);
                }
                return;
            };
            if !slice.enabled || !slot.is_streaming_ready() {
                if slice.direction == DeviceDirection::Output {
                    slice.samples.fill(0.0_f32);
                }
                return;
            }
            match slice.direction {
                DeviceDirection::Input => {
                    let _ = slot.ring.as_view().write_frames(slice.samples);
                }
                DeviceDirection::Output => {
                    let _ = slot.ring.as_view().read_frames(slice.samples);
                }
            }
        }

        /// Enters real-time thread scheduling using [`LinuxAudioWorkgroup::new`].
        #[must_use]
        pub fn enter_rt_thread(
            &self,
            config: &RtScheduleConfig,
        ) -> RtWorkgroupGuard<LinuxAudioWorkgroup> {
            self.enter_rt_thread_with(LinuxAudioWorkgroup::new(), config)
        }

        /// Enters real-time thread scheduling using an injected [`AudioWorkgroup`].
        #[must_use]
        pub fn enter_rt_thread_with<W: AudioWorkgroup>(
            &self,
            workgroup: W,
            config: &RtScheduleConfig,
        ) -> RtWorkgroupGuard<W> {
            RtWorkgroupGuard::enter(workgroup, config)
        }
    }

    impl Drop for PipeWireBackend {
        fn drop(&mut self) {
            let ids: Vec<DeviceId> = self.nodes.keys().copied().collect();
            for id in ids {
                let _ = self.driver.remove_node(id);
            }
            self.driver.shutdown();
        }
    }

    impl AudioBackend for PipeWireBackend {
        fn capabilities(&self) -> BackendCapabilities {
            BackendCapabilities {
                max_inputs: DEFAULT_MAX_INPUTS,
                max_outputs: DEFAULT_MAX_OUTPUTS,
                supports_dynamic_hotplug: true,
            }
        }

        fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
            if !spec.format.is_valid() {
                return Err(AudioBackendError::UnsupportedFormat(spec.format));
            }
            if self.nodes.contains_key(&spec.id) {
                return Err(AudioBackendError::DuplicateDeviceId(spec.id));
            }
            let safe_name =
                truncate_utf8_bytes(spec.name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
            let mut normalized_spec = spec;
            normalized_spec.name = safe_name.clone();

            let slot_index = self.arena.allocate_slot(
                normalized_spec.direction,
                normalized_spec.id,
                normalized_spec.enabled,
            )?;
            let stable_node_id = self.next_stable_node_id;
            let pipewire_node_id = match self.driver.create_node(
                &normalized_spec,
                stable_node_id,
                slot_index,
                &self.arena,
            ) {
                Ok(node_id) => node_id,
                Err(err) => {
                    let _ = self
                        .arena
                        .release_slot(normalized_spec.direction, normalized_spec.id);
                    return Err(err);
                }
            };

            self.next_stable_node_id = self.next_stable_node_id.saturating_add(1);
            let props = PipeWireNodeProperties {
                stable_node_id,
                pipewire_node_id,
                media_class: media_class(normalized_spec.direction),
                node_description: safe_name.clone(),
                node_nick: safe_name,
                enabled: normalized_spec.enabled,
                reregister_count: 0,
            };
            self.nodes.insert(
                normalized_spec.id,
                PipeWireNodeRecord {
                    spec: normalized_spec,
                    slot_index,
                    props,
                },
            );
            Ok(())
        }

        fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
            let record = self
                .nodes
                .remove(&id)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            let driver_res = self.driver.remove_node(id);
            let _ = self.arena.release_slot(record.spec.direction, id);
            driver_res
        }

        fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
            let record = self
                .nodes
                .get_mut(&id)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            let safe_name = truncate_utf8_bytes(new_name.trim(), SHM_DEVICE_NAME_MAX_BYTES);
            let outcome = self.driver.update_node_name(id, safe_name)?;
            record.spec.name = safe_name.to_string();
            record.props.node_description = safe_name.to_string();
            record.props.node_nick = safe_name.to_string();
            if let NameUpdateOutcome::Reregistered { pipewire_node_id } = outcome {
                record.props.pipewire_node_id = pipewire_node_id;
                record.props.reregister_count = record.props.reregister_count.saturating_add(1);
            }
            Ok(())
        }

        fn set_device_enabled(
            &mut self,
            id: DeviceId,
            enabled: bool,
        ) -> Result<(), AudioBackendError> {
            let record = self
                .nodes
                .get_mut(&id)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            let slot = self
                .arena
                .slot(record.spec.direction, record.slot_index)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            slot.set_active(enabled);
            if slot.load_state() != DeviceLifecycleState::Faulted {
                slot.store_state(if enabled {
                    DeviceLifecycleState::Enabled
                } else {
                    DeviceLifecycleState::Disabled
                });
            }
            record.spec.enabled = enabled;
            record.props.enabled = enabled;
            self.driver.set_node_enabled(id, enabled)
        }

        fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
            let record = self
                .nodes
                .get(&id)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            let slot = self
                .arena
                .slot(record.spec.direction, record.slot_index)
                .ok_or(AudioBackendError::DeviceNotFound(id))?;
            Ok(slot.load_state())
        }

        fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
            let mut items: Vec<VirtualDeviceSpec> =
                self.nodes.values().map(|rec| rec.spec.clone()).collect();
            items.sort_by_key(|s| s.id.0);
            items
        }

        fn take_warnings(&mut self) -> Vec<String> {
            let mut out = self.driver.drain_warnings();
            if let Ok(mut guard) = self.warnings.lock() {
                out.extend(guard.drain(..));
            }
            out
        }
    }
}
