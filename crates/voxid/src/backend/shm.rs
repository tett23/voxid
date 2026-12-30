//! Engine-side backend over the shared memory arena, which is in the `voxid-shm` crate
//! (docs/adr/0249-split-shared-memory-crate-from-core.md).

pub use voxid_shm::shm::*;

#[cfg(unix)]
mod restart;

#[cfg(any(unix, target_os = "windows"))]
use core::sync::atomic::Ordering;
#[cfg(unix)]
use std::sync::Arc;

#[cfg(unix)]
use super::{
    AudioBackend, AudioFormat, BackendCapabilities, DeviceLifecycleState, VirtualDeviceSpec,
};
#[cfg(any(unix, target_os = "windows"))]
use super::{AudioBackendError, CHANNELS, DeviceDirection, DeviceId};

/// Non-destructive read-only snapshot of an existing shared memory arena.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShmDiscoverySnapshot {
    pub header_valid: bool,
    pub peer_alive: bool,
    pub protocol_version: u32,
    pub engine_pid: u32,
    pub devices: Vec<VirtualDeviceSpec>,
}

/// Control-plane [`AudioBackend`] implementation backed by POSIX shared memory
/// ([`ShmArena`]) for cross-process synchronization with `Voxid.driver` (ADR 0106).
#[cfg(unix)]
pub struct MacOsShmAudioBackend {
    arena: Arc<ShmArena>,
    slots: [Option<(DeviceDirection, DeviceId, String, bool)>; SHM_ARENA_TOTAL_SLOTS],
    /// PID of the daemon that this backend belongs to.
    pid: u32,
    slots_from_device_ids: bool,
}

/// Slots of `direction` in the arena.
#[cfg(any(unix, target_os = "windows"))]
pub(super) const fn slot_range(direction: DeviceDirection) -> core::ops::Range<usize> {
    match direction {
        DeviceDirection::Input => 0..SHM_ARENA_INPUT_SLOTS,
        DeviceDirection::Output => SHM_ARENA_INPUT_SLOTS..SHM_ARENA_TOTAL_SLOTS,
    }
}

/// Slot number that `id` means in a backend that takes the `DeviceId` as the slot number.
#[cfg(any(unix, target_os = "windows"))]
pub(super) fn slot_of_device_id(
    direction: DeviceDirection,
    id: DeviceId,
) -> Result<usize, AudioBackendError> {
    let idx = id.0 as usize;
    if slot_range(direction).contains(&idx) {
        Ok(idx)
    } else {
        Err(AudioBackendError::IpcError(format!(
            "slot {idx} is not for {direction:?} devices"
        )))
    }
}

/// Makes the sound in `slot` unreadable, before a device is published there. `read_pos` of an
/// output belongs to the driver, which may be at the end of a read, so the samples are replaced.
/// The `Release` stores that publish the device make the silence visible.
#[cfg(any(unix, target_os = "windows"))]
pub(super) fn discard_unread(direction: DeviceDirection, slot: &ShmSlotRegion) {
    let write_pos = slot.header.write_pos.load(Ordering::Acquire);
    match direction {
        DeviceDirection::Input => slot.header.read_pos.store(write_pos, Ordering::Release),
        DeviceDirection::Output => {
            let read_pos = slot.header.read_pos.load(Ordering::Acquire);
            let channels = usize::from(CHANNELS);
            for pos in read_pos.max(write_pos.saturating_sub(SHM_SLOT_FRAMES as u64))..write_pos {
                let first = (pos as usize % SHM_SLOT_FRAMES) * channels;
                for sample in &slot.samples_bits[first..first + channels] {
                    sample.store(0, Ordering::Relaxed);
                }
            }
        }
    }
}

#[cfg(unix)]
impl MacOsShmAudioBackend {
    /// Inspects an already-mapped [`ShmArena`] without mutating its header or slots.
    #[must_use]
    pub fn inspect_arena(arena: &ShmArena) -> ShmDiscoverySnapshot {
        let header = arena.header();
        let protocol_version = header.protocol_version;
        let engine_pid = header.engine_pid.load(Ordering::Acquire);
        let peer_alive = header.peer_alive.load(Ordering::Acquire);
        let header_valid = header.magic == SHM_ARENA_MAGIC
            && protocol_version == crate::driver::SHM_PROTOCOL_VERSION;

        let devices = if header_valid && peer_alive {
            (0..SHM_ARENA_TOTAL_SLOTS)
                .filter_map(|idx| {
                    let (_, present, enabled, name) =
                        arena.device_name_slot(idx)?.read_device_meta()?;
                    if !present {
                        return None;
                    }
                    let (direction, id) = if idx < SHM_ARENA_INPUT_SLOTS {
                        (DeviceDirection::Input, DeviceId(idx as u32))
                    } else {
                        (
                            DeviceDirection::Output,
                            DeviceId((idx - SHM_ARENA_INPUT_SLOTS) as u32),
                        )
                    };
                    Some(VirtualDeviceSpec {
                        id,
                        name,
                        direction,
                        format: AudioFormat::stereo_48khz(128),
                        enabled,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };

        ShmDiscoverySnapshot {
            header_valid,
            peer_alive,
            protocol_version,
            engine_pid,
            devices,
        }
    }

    /// Opens an existing named POSIX shared memory arena owned by the current effective UID
    /// and returns a read-only snapshot.
    pub fn inspect_named(name: &str) -> Result<ShmDiscoverySnapshot, AudioBackendError> {
        let arena = ShmArena::open_existing_owned(name)?;
        Ok(Self::inspect_arena(&arena))
    }

    /// Opens an existing file-backed shared memory arena at `path` and returns a read-only snapshot.
    pub fn inspect_file(
        path: impl AsRef<std::path::Path>,
    ) -> Result<ShmDiscoverySnapshot, AudioBackendError> {
        let arena = ShmArena::open_existing_file(path)?;
        Ok(Self::inspect_arena(&arena))
    }

    /// Inspects the default macOS shared memory arena (`SHM_FILE_FALLBACK_PATH`, then
    /// `SHM_ARENA_NAME`) without initializing or mutating it.
    pub fn inspect_default() -> Result<ShmDiscoverySnapshot, AudioBackendError> {
        match Self::inspect_file(SHM_FILE_FALLBACK_PATH) {
            Ok(snapshot) if snapshot.header_valid && snapshot.peer_alive => Ok(snapshot),
            Ok(fallback_snapshot) => match Self::inspect_named(SHM_ARENA_NAME) {
                Ok(named_snapshot) if named_snapshot.header_valid && named_snapshot.peer_alive => {
                    Ok(named_snapshot)
                }
                _ => Ok(fallback_snapshot),
            },
            Err(_) => Self::inspect_named(SHM_ARENA_NAME),
        }
    }
    /// Opens or creates the default POSIX shared memory arena (`SHM_ARENA_NAME`).
    ///
    /// On macOS, creates with `0o666` permissions in a short-lived `fork()` child without changing
    /// the parent process `umask` (ADR 0117, ADR 0147, ADR 0186). On other Unix platforms, uses `0o600`.
    pub fn open_default() -> Result<Self, AudioBackendError> {
        Self::open_named(SHM_ARENA_NAME)
    }

    /// Opens or creates a named shared memory arena for the current process. The ring positions of
    /// a usable arena go on (docs/adr/0292-keep-ring-positions-across-daemon-starts.md).
    pub fn open_named(name: &str) -> Result<Self, AudioBackendError> {
        Self::open_at(&restart::Place::Named(name))
    }

    /// Opens or creates a file-backed shared memory arena at `path`, like [`Self::open_named`].
    pub fn open_file(path: impl AsRef<std::path::Path>) -> Result<Self, AudioBackendError> {
        Self::open_at(&restart::Place::File(path.as_ref()))
    }

    fn open_at(place: &restart::Place<'_>) -> Result<Self, AudioBackendError> {
        let pid = std::process::id();
        let arena = restart::open(place, pid, &restart::name_of_own_process)?;
        Ok(Self::with_arena(arena, pid))
    }

    fn with_arena(arena: ShmArena, pid: u32) -> Self {
        Self {
            arena: Arc::new(arena),
            slots: core::array::from_fn(|_| None),
            pid,
            slots_from_device_ids: false,
        }
    }

    /// Takes the `DeviceId` of a new device as its slot number (`0..SHM_ARENA_TOTAL_SLOTS`, the
    /// inputs first) instead of looking for a free slot (root ADR 0288).
    #[must_use]
    pub fn with_slots_from_device_ids(mut self) -> Self {
        self.slots_from_device_ids = true;
        self
    }

    /// Returns a shared reference to the underlying [`ShmArena`].
    #[must_use]
    pub fn arena(&self) -> &ShmArena {
        &self.arena
    }

    /// Returns a cloned [`Arc`] handle to the underlying [`ShmArena`] (ADR 0145).
    #[must_use]
    pub fn shared_arena(&self) -> Arc<ShmArena> {
        Arc::clone(&self.arena)
    }

    fn find_slot_index(&self, id: DeviceId) -> Option<usize> {
        self.slots.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|(_, dev_id, _, _)| *dev_id == id)
        })
    }

    fn allocate_slot_index(&self, direction: DeviceDirection) -> Option<usize> {
        slot_range(direction).find(|&idx| self.slots[idx].is_none())
    }

    fn slot_for(&self, spec: &VirtualDeviceSpec) -> Result<usize, AudioBackendError> {
        if !self.slots_from_device_ids {
            return self
                .allocate_slot_index(spec.direction)
                .ok_or(AudioBackendError::CapacityExceeded(spec.direction));
        }
        let idx = slot_of_device_id(spec.direction, spec.id)?;
        // `spec.id` is not registered here, so a daemon with another runtime directory uses it.
        let is_taken = self
            .arena
            .device_name_slot(idx)
            .and_then(|name| name.read_device_meta())
            .is_some_and(|(_, present, ..)| present);
        if is_taken {
            return Err(AudioBackendError::IpcError(format!(
                "slot {idx} has a device of another daemon"
            )));
        }
        Ok(idx)
    }

    /// Whether no other living daemon owns the arena (root ADR 0292).
    fn is_owner(&self) -> bool {
        self.arena.header().engine_pid.load(Ordering::Acquire) == self.pid
    }
}

#[cfg(unix)]
impl AudioBackend for MacOsShmAudioBackend {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            max_inputs: SHM_ARENA_INPUT_SLOTS,
            max_outputs: SHM_ARENA_OUTPUT_SLOTS,
            supports_dynamic_hotplug: true,
        }
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        if !spec.format.is_valid() {
            return Err(AudioBackendError::UnsupportedFormat(spec.format));
        }
        if self.find_slot_index(spec.id).is_some() {
            return Err(AudioBackendError::DuplicateDeviceId(spec.id));
        }
        let idx = self.slot_for(&spec)?;
        self.slots[idx] = Some((spec.direction, spec.id, spec.name.clone(), spec.enabled));
        if let Some(slot) = self.arena.slot(idx) {
            if self.is_owner() {
                discard_unread(spec.direction, slot);
            }
            slot.header.active.store(spec.enabled, Ordering::Release);
            slot.header.peer_alive.store(true, Ordering::Release);
        }
        self.arena
            .write_device_meta(idx, true, spec.enabled, &spec.name);
        Ok(())
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        let idx = self
            .find_slot_index(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        self.slots[idx] = None;
        if let Some(slot) = self.arena.slot(idx) {
            slot.header.active.store(false, Ordering::Release);
        }
        self.arena.write_device_meta(idx, false, false, "");
        Ok(())
    }

    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
        let idx = self
            .find_slot_index(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        let enabled = if let Some((_, _, name, en)) = &mut self.slots[idx] {
            *name = new_name.to_string();
            *en
        } else {
            return Err(AudioBackendError::DeviceNotFound(id));
        };
        self.arena.write_device_meta(idx, true, enabled, new_name);
        Ok(())
    }

    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        let idx = self
            .find_slot_index(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        let name = if let Some((_, _, name, en)) = &mut self.slots[idx] {
            *en = enabled;
            name.clone()
        } else {
            return Err(AudioBackendError::DeviceNotFound(id));
        };
        if let Some(slot) = self.arena.slot(idx) {
            slot.header.active.store(enabled, Ordering::Release);
        }
        self.arena.write_device_meta(idx, true, enabled, &name);
        Ok(())
    }

    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
        let idx = self
            .find_slot_index(id)
            .ok_or(AudioBackendError::DeviceNotFound(id))?;
        let enabled = self.slots[idx].as_ref().is_some_and(|(_, _, _, en)| *en);
        if enabled {
            Ok(DeviceLifecycleState::Enabled)
        } else {
            Ok(DeviceLifecycleState::Disabled)
        }
    }

    fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.slots
            .iter()
            .flatten()
            .map(|(dir, id, name, enabled)| VirtualDeviceSpec {
                id: *id,
                name: name.clone(),
                direction: *dir,
                format: AudioFormat::stereo_48khz(128),
                enabled: *enabled,
            })
            .collect()
    }
}

#[cfg(unix)]
impl Drop for MacOsShmAudioBackend {
    fn drop(&mut self) {
        // Another daemon may own the arena, and its devices must stay.
        let is_owner = self.is_owner();
        if is_owner {
            let header = self.arena.header();
            header.peer_alive.store(false, Ordering::Release);
        }
        for (idx, published) in self.slots.iter().enumerate() {
            if (is_owner || published.is_some())
                && let Some(slot) = self.arena.slot(idx)
            {
                slot.header.active.store(false, Ordering::Release);
            }
            // The owner keeps the arena alive, so the slot would stay taken.
            if !is_owner && self.slots_from_device_ids && published.is_some() {
                self.arena.write_device_meta(idx, false, false, "");
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct TestUmaskGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prev: Option<libc::mode_t>,
    }

    impl TestUmaskGuard {
        fn lock() -> std::sync::MutexGuard<'static, ()> {
            static TEST_UMASK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
            TEST_UMASK_LOCK.lock().unwrap_or_else(|e| e.into_inner())
        }

        fn lock_only() -> Self {
            Self {
                _lock: Self::lock(),
                prev: None,
            }
        }

        fn set(mask: libc::mode_t) -> Self {
            let lock = Self::lock();
            // SAFETY: serialized by `TEST_UMASK_LOCK` within unit tests.
            let prev = unsafe { libc::umask(mask) };
            Self {
                _lock: lock,
                prev: Some(prev),
            }
        }
    }

    impl Drop for TestUmaskGuard {
        fn drop(&mut self) {
            if let Some(prev) = self.prev {
                // SAFETY: restores the original process umask before releasing `TEST_UMASK_LOCK`.
                unsafe {
                    libc::umask(prev);
                }
            }
        }
    }

    #[test]
    fn adr0147_i1_a1_open_default_uses_posix_shm_without_sip_file_creation() {
        if !crate::default_shm::default_shm_allowed("adr0147_i1") {
            return;
        }
        let _umask_guard = TestUmaskGuard::lock_only();

        let mut backend = MacOsShmAudioBackend::open_default().expect("open_default");
        #[cfg(target_os = "macos")]
        assert_ne!(
            backend.arena().header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW,
            0,
            "open_default() must set SHM_HEADER_FLAG_WORLD_RW on POSIX SHM"
        );
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "ADR0147 Default Mic".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .expect("add_device");

        let reader =
            ShmArena::open_existing(SHM_ARENA_NAME).expect("open_existing POSIX SHM_ARENA_NAME");
        assert_eq!(reader.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(
            reader.header().protocol_version,
            crate::driver::SHM_PROTOCOL_VERSION
        );
        assert_eq!(
            reader.header().engine_pid.load(Ordering::Acquire),
            std::process::id()
        );
        let slot = reader.device_name_slot(0).expect("slot 0");
        let (_gen, present, enabled, name) = slot.read_device_meta().expect("slot 0 meta");
        assert!(present);
        assert!(enabled);
        assert_eq!(name, "ADR0147 Default Mic");
    }

    #[test]
    fn adr0147_i4_a4_explicit_file_backed_shm_remains_functional() {
        use std::os::unix::fs::PermissionsExt;

        let _umask_guard = TestUmaskGuard::set(0o022);
        let path =
            std::env::temp_dir().join(format!("voxid-adr0147-i4-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let mut backend = MacOsShmAudioBackend::open_file(&path).expect("open_file");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "explicit file-backed shm must have 0o600");

        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Explicit File Mic".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .expect("add_device");

        let reader =
            ShmArena::open_existing_file(&path).expect("open_existing_file on explicit path");
        assert_eq!(reader.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(
            reader.header().protocol_version,
            crate::driver::SHM_PROTOCOL_VERSION
        );
        assert_eq!(
            reader.header().engine_pid.load(Ordering::Acquire),
            std::process::id()
        );
        let slot = reader.device_name_slot(0).expect("slot 0");
        let (_gen, present, enabled, name) = slot.read_device_meta().expect("slot 0 meta");
        assert!(present);
        assert!(enabled);
        assert_eq!(name, "Explicit File Mic");

        drop(reader);
        drop(backend);
        let _ = std::fs::remove_file(&path);
    }
}
