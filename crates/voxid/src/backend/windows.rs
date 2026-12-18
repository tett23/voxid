//! Windows virtual audio device backend using Win32 named shared memory
//! (docs/adr/0107-sync-virtual-devices-linux-and-windows-ci.md).
//!
//! Synchronizes 32 virtual input / 32 virtual output slots (generation counter,
//! presence/enabled flags, and UTF-8 display names) via `CreateFileMappingW` /
//! `MapViewOfFile`, with graceful degradation to in-memory slot management when
//! no Windows virtual audio driver is installed or shared memory is unavailable.

use core::ffi::c_void;
use core::sync::atomic::Ordering;

use super::shm::{
    SHM_ARENA_INPUT_SLOTS, SHM_ARENA_MAGIC, SHM_ARENA_OUTPUT_SLOTS, SHM_ARENA_TOTAL_SLOTS,
    SHM_DEVICE_NAME_MAX_BYTES, ShmArenaLayout, shm_slot_index, truncate_utf8_bytes,
};
use super::{
    AudioBackend, AudioBackendError, BackendCapabilities, DeviceDirection, DeviceId,
    DeviceLifecycleState, MemoryAudioBackend, RealtimeAudioSlice, VirtualDeviceSpec,
};

/// Default Win32 named shared memory mapping for the Windows virtual audio backend.
pub const DEFAULT_WINDOWS_SHM_NAME: &str = "Local\\voxid-shm-v1";

const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
const PAGE_READWRITE: u32 = 0x04;
const FILE_MAP_ALL_ACCESS: u32 = 0x000F_001F;
const ERROR_ALREADY_EXISTS: u32 = 183;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileMappingW(
        hFile: *mut c_void,
        lpFileMappingAttributes: *const c_void,
        flProtect: u32,
        dwMaximumSizeHigh: u32,
        dwMaximumSizeLow: u32,
        lpName: *const u16,
    ) -> *mut c_void;

    fn MapViewOfFile(
        hFileMappingObject: *mut c_void,
        dwDesiredAccess: u32,
        dwFileOffsetHigh: u32,
        dwFileOffsetLow: u32,
        dwNumberOfBytesToMap: usize,
    ) -> *mut c_void;

    fn UnmapViewOfFile(lpBaseAddress: *const c_void) -> i32;
    fn CloseHandle(hObject: *mut c_void) -> i32;
    fn GetLastError() -> u32;
}

struct Win32ShmMapping {
    handle: *mut c_void,
    ptr: *mut ShmArenaLayout,
}

// SAFETY: `Win32ShmMapping` owns a valid Win32 file mapping view whose fields are synchronized atomically.
unsafe impl Send for Win32ShmMapping {}
// SAFETY: Concurrent access to `ShmArenaLayout` uses atomic operations.
unsafe impl Sync for Win32ShmMapping {}

impl Win32ShmMapping {
    fn create_or_open(name: &str) -> Result<Self, AudioBackendError> {
        if name.is_empty() || name.contains('\0') {
            return Err(AudioBackendError::IpcError(
                "invalid Windows shared memory mapping name".to_string(),
            ));
        }

        let wide_name: Vec<u16> = name.encode_utf16().chain(core::iter::once(0)).collect();
        let len = core::mem::size_of::<ShmArenaLayout>();
        let high = (len as u64 >> 32) as u32;
        let low = len as u32;

        // SAFETY: `wide_name` is NUL-terminated UTF-16 and `len` matches `ShmArenaLayout`.
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                core::ptr::null(),
                PAGE_READWRITE,
                high,
                low,
                wide_name.as_ptr(),
            );
            if handle.is_null() {
                return Err(AudioBackendError::IpcError(format!(
                    "CreateFileMappingW({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let mapped = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len);
            if mapped.is_null() {
                let err = std::io::Error::last_os_error();
                CloseHandle(handle);
                return Err(AudioBackendError::IpcError(format!(
                    "MapViewOfFile({name}) failed: {err}"
                )));
            }

            let ptr = mapped.cast::<ShmArenaLayout>();
            let layout = &mut *ptr;
            if !already_exists || layout.header.magic != SHM_ARENA_MAGIC {
                layout.header.magic = SHM_ARENA_MAGIC;
                layout.header.protocol_version = 1;
                layout.header.max_input_slots = SHM_ARENA_INPUT_SLOTS as u16;
                layout.header.max_output_slots = SHM_ARENA_OUTPUT_SLOTS as u16;
                layout
                    .header
                    .engine_pid
                    .store(std::process::id(), Ordering::Release);
                layout.header.peer_alive.store(true, Ordering::Release);
                layout.header.reserved = [0; 3];
                for slot in &mut layout.slots {
                    slot.init();
                }
                for name_slot in &mut layout.device_names {
                    name_slot.init();
                }
            }

            Ok(Self { handle, ptr })
        }
    }

    fn layout(&self) -> &ShmArenaLayout {
        // SAFETY: `self.ptr` is a valid, aligned mapping of `ShmArenaLayout`.
        unsafe { &*self.ptr }
    }

    fn layout_mut(&mut self) -> &mut ShmArenaLayout {
        // SAFETY: `self.ptr` is valid and `&mut self` guarantees exclusive access.
        unsafe { &mut *self.ptr }
    }
}

impl Drop for Win32ShmMapping {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.handle` came from successful `MapViewOfFile` and `CreateFileMappingW`.
        unsafe {
            if !self.ptr.is_null() {
                UnmapViewOfFile(self.ptr.cast::<c_void>());
            }
            if !self.handle.is_null() {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Windows virtual audio device backend over [`MemoryAudioBackend`] and named shared memory.
pub struct WindowsVirtualAudioBackend {
    inner: MemoryAudioBackend,
    driver_attached: bool,
    mapping_name: String,
    slots: [Option<(DeviceDirection, DeviceId)>; SHM_ARENA_TOTAL_SLOTS],
    shm: Option<Win32ShmMapping>,
}

impl WindowsVirtualAudioBackend {
    /// Opens the default Windows virtual audio backend (`Local\voxid-shm-v1`).
    ///
    /// When the Windows virtual audio driver is not installed or shared memory
    /// creation fails, degrades gracefully to in-memory slot management and
    /// returns a non-fatal warning message.
    #[must_use]
    pub fn open_default() -> (Self, Option<String>) {
        match Win32ShmMapping::create_or_open(DEFAULT_WINDOWS_SHM_NAME) {
            Ok(shm) => (
                Self {
                    inner: MemoryAudioBackend::new(),
                    driver_attached: false,
                    mapping_name: DEFAULT_WINDOWS_SHM_NAME.to_string(),
                    slots: [None; SHM_ARENA_TOTAL_SLOTS],
                    shm: Some(shm),
                },
                Some(
                    "Windows virtual audio driver is not installed; running in degraded in-memory mode"
                        .to_string(),
                ),
            ),
            Err(err) => (
                Self {
                    inner: MemoryAudioBackend::new(),
                    driver_attached: false,
                    mapping_name: DEFAULT_WINDOWS_SHM_NAME.to_string(),
                    slots: [None; SHM_ARENA_TOTAL_SLOTS],
                    shm: None,
                },
                Some(format!(
                    "Windows shared memory unavailable ({err}); running in degraded in-memory mode"
                )),
            ),
        }
    }

    /// Creates a `WindowsVirtualAudioBackend` backed by a specific Win32 named
    /// shared memory mapping (primarily for isolated tests).
    pub fn with_mapping_name(name: impl Into<String>) -> Result<Self, AudioBackendError> {
        let mapping_name = name.into();
        let shm = Win32ShmMapping::create_or_open(&mapping_name)?;
        Ok(Self {
            inner: MemoryAudioBackend::new(),
            driver_attached: true,
            mapping_name,
            slots: [None; SHM_ARENA_TOTAL_SLOTS],
            shm: Some(shm),
        })
    }

    /// Returns whether the Windows virtual audio driver is attached.
    #[must_use]
    pub const fn is_driver_attached(&self) -> bool {
        self.driver_attached
    }

    /// Returns the Win32 named shared memory mapping name.
    #[must_use]
    pub fn mapping_name(&self) -> &str {
        &self.mapping_name
    }

    /// Reads `(generation, peer_alive, active, name)` from the shared memory slot
    /// for `(direction, id)`, if mapped and populated.
    #[must_use]
    pub fn read_slot_snapshot(
        &self,
        direction: DeviceDirection,
        id: DeviceId,
    ) -> Option<(u64, bool, bool, String)> {
        let idx = shm_slot_index(direction, id)?;
        let shm = self.shm.as_ref()?;
        let layout = shm.layout();
        let peer_alive = layout.slots[idx].header.peer_alive.load(Ordering::Acquire);
        let active = layout.slots[idx].header.active.load(Ordering::Acquire);
        let (generation, name) = layout.device_names[idx].read_name()?;
        Some((generation, peer_alive, active, name))
    }

    /// Processes one real-time audio block without heap allocation, deallocation,
    /// locking, or blocking I/O.
    pub fn process_audio_block(&self, slice: &mut RealtimeAudioSlice<'_>) {
        self.inner.process_realtime_slice(slice);
    }

    fn slot_index_for_id(&self, id: DeviceId) -> Option<usize> {
        self.slots
            .iter()
            .position(|entry| matches!(entry, Some((_, dev_id)) if *dev_id == id))
    }
}

impl AudioBackend for WindowsVirtualAudioBackend {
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
        if let Some(idx) = shm_slot_index(direction, id) {
            self.slots[idx] = Some((direction, id));
            if let Some(shm) = self.shm.as_mut() {
                let layout = shm.layout_mut();
                layout.slots[idx]
                    .header
                    .peer_alive
                    .store(true, Ordering::Release);
                layout.slots[idx]
                    .header
                    .active
                    .store(enabled, Ordering::Release);
                layout.device_names[idx].write_name(&safe_name);
            }
        }
        Ok(())
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        self.inner.remove_device(id)?;
        if let Some(idx) = self.slot_index_for_id(id) {
            self.slots[idx] = None;
            if let Some(shm) = self.shm.as_mut() {
                let layout = shm.layout_mut();
                layout.slots[idx]
                    .header
                    .active
                    .store(false, Ordering::Release);
                layout.slots[idx]
                    .header
                    .peer_alive
                    .store(false, Ordering::Release);
                layout.device_names[idx].write_name("");
            }
        }
        Ok(())
    }

    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
        self.inner.rename_device(id, new_name)?;
        let safe_name = truncate_utf8_bytes(new_name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
        if let Some(idx) = self.slot_index_for_id(id)
            && let Some(shm) = self.shm.as_mut()
        {
            shm.layout_mut().device_names[idx].write_name(&safe_name);
        }
        Ok(())
    }

    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        self.inner.set_device_enabled(id, enabled)?;
        if let Some(idx) = self.slot_index_for_id(id)
            && let Some(shm) = self.shm.as_mut()
        {
            shm.layout_mut().slots[idx]
                .header
                .active
                .store(enabled, Ordering::Release);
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
