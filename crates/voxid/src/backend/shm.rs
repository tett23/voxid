//! POSIX shared memory (`shm_open` / `mmap`) arena layout for macOS HAL driver
//! IPC (docs/adr/0009-gui-engine-and-metering-integration.md).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};

#[cfg(unix)]
use super::AudioBackendError;
use super::ring::{SHARED_RING_MAGIC, SHARED_RING_VERSION, SharedRingHeader};
use super::{CHANNELS, DeviceDirection, DeviceId, SAMPLE_RATE_HZ};

/// Magic tag (`"VOXA"`) stored in [`ShmArenaHeader::magic`].
pub const SHM_ARENA_MAGIC: u32 = 0x564F_5841;

/// Maximum input slots in the shared memory arena.
pub const SHM_ARENA_INPUT_SLOTS: usize = 32;

/// Maximum output slots in the shared memory arena.
pub const SHM_ARENA_OUTPUT_SLOTS: usize = 32;

/// Total slots in the shared memory arena (32 inputs + 32 outputs).
pub const SHM_ARENA_TOTAL_SLOTS: usize = SHM_ARENA_INPUT_SLOTS + SHM_ARENA_OUTPUT_SLOTS;

/// Stereo frame capacity per shared memory slot (48 kHz stereo).
pub const SHM_SLOT_FRAMES: usize = 8192;

/// Maximum UTF-8 byte length for a virtual device display name in shared memory (ADR 0050).
pub const SHM_DEVICE_NAME_MAX_BYTES: usize = 128;

/// Truncates `s` to at most `max_bytes` bytes without splitting a UTF-8 code point.
#[must_use]
pub fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Maps a [`DeviceDirection`] and [`DeviceId`] to its slot index in `0..SHM_ARENA_TOTAL_SLOTS`.
#[must_use]
pub const fn shm_slot_index(direction: DeviceDirection, id: DeviceId) -> Option<usize> {
    let idx = id.0 as usize;
    match direction {
        DeviceDirection::Input if idx < SHM_ARENA_INPUT_SLOTS => Some(idx),
        DeviceDirection::Output if idx < SHM_ARENA_OUTPUT_SLOTS => {
            Some(SHM_ARENA_INPUT_SLOTS + idx)
        }
        _ => None,
    }
}

/// Non-realtime shared memory metadata slot for virtual device display names (ADR 0050).
#[repr(C)]
pub struct ShmDeviceNameSlot {
    pub generation: AtomicU64,
    pub name_len: AtomicU32,
    pub name_utf8: [u8; SHM_DEVICE_NAME_MAX_BYTES],
}

impl ShmDeviceNameSlot {
    /// Initializes the name slot in-place without allocating.
    pub fn init(&mut self) {
        self.generation.store(0, Ordering::Release);
        self.name_len.store(0, Ordering::Release);
        self.name_utf8 = [0; SHM_DEVICE_NAME_MAX_BYTES];
    }

    /// Writes `name` (UTF-8 truncated to `SHM_DEVICE_NAME_MAX_BYTES`) from a non-realtime thread.
    pub fn write_name(&mut self, name: &str) {
        let truncated = truncate_utf8_bytes(name, SHM_DEVICE_NAME_MAX_BYTES);
        let bytes = truncated.as_bytes();
        let prev = self.generation.load(Ordering::Relaxed);
        let writing_gen = (prev & !1).wrapping_add(1);
        self.generation.store(writing_gen, Ordering::Release);
        fence(Ordering::Release);

        self.name_len.store(bytes.len() as u32, Ordering::Release);
        self.name_utf8[..bytes.len()].copy_from_slice(bytes);
        if bytes.len() < SHM_DEVICE_NAME_MAX_BYTES {
            self.name_utf8[bytes.len()..].fill(0);
        }

        fence(Ordering::Release);
        self.generation
            .store(writing_gen.wrapping_add(1), Ordering::Release);
    }

    /// Reads a consistent `(generation, name)` snapshot if a complete name is present.
    #[must_use]
    pub fn read_name(&self) -> Option<(u64, String)> {
        let gen1 = self.generation.load(Ordering::Acquire);
        if gen1 == 0 || (gen1 & 1) != 0 {
            return None;
        }
        let len = (self.name_len.load(Ordering::Acquire) as usize).min(SHM_DEVICE_NAME_MAX_BYTES);
        let mut buf = [0u8; SHM_DEVICE_NAME_MAX_BYTES];
        buf[..len].copy_from_slice(&self.name_utf8[..len]);
        fence(Ordering::Acquire);
        let gen2 = self.generation.load(Ordering::Acquire);
        if gen1 != gen2 {
            return None;
        }
        std::str::from_utf8(&buf[..len])
            .ok()
            .map(|s| (gen1, s.to_string()))
    }
}

/// Generates the macOS-compliant POSIX shared memory object name for `uid`.
///
/// Always strictly shorter than 31 bytes (macOS `shm_open` limit).
#[must_use]
pub fn shm_name_for_uid(uid: u32) -> String {
    format!("/voxid-shm-{uid}-v1")
}

/// Shared memory arena header (`voxid` engine <-> `voxid-hal-driver`).
#[repr(C)]
pub struct ShmArenaHeader {
    pub magic: u32,
    pub protocol_version: u32,
    pub max_input_slots: u16,
    pub max_output_slots: u16,
    pub engine_pid: AtomicU32,
    pub peer_alive: AtomicBool,
    pub reserved: [u8; 3],
}

/// One stereo device slot in the shared memory arena.
#[repr(C)]
pub struct ShmSlotRegion {
    pub header: SharedRingHeader,
    pub samples_bits: [AtomicU32; SHM_SLOT_FRAMES * 2],
}

impl ShmSlotRegion {
    /// Initializes the slot header in-place without allocating.
    pub fn init(&mut self) {
        self.header.magic = SHARED_RING_MAGIC;
        self.header.version = SHARED_RING_VERSION;
        self.header.sample_rate_hz = SAMPLE_RATE_HZ;
        self.header.channels = CHANNELS;
        self.header.reserved = 0;
        self.header.active.store(false, Ordering::Release);
        self.header.peer_alive.store(true, Ordering::Release);
        self.header.write_pos.store(0, Ordering::Release);
        self.header.read_pos.store(0, Ordering::Release);
        self.header.xrun_count.store(0, Ordering::Release);
    }

    /// Reads up to `out.len() / 2` stereo frames without allocating or locking.
    /// Fills any remaining frames with `0.0_f32`.
    pub fn read_frames_or_silence(&self, out: &mut [f32]) -> usize {
        let ch = CHANNELS as usize;
        let frames = out.len() / ch;
        if frames == 0 {
            return 0;
        }
        if self.header.magic != SHARED_RING_MAGIC || self.header.version != SHARED_RING_VERSION {
            out.fill(0.0_f32);
            return 0;
        }

        let read_pos = self.header.read_pos.load(Ordering::Relaxed);
        let write_pos = self.header.write_pos.load(Ordering::Acquire);
        let avail = write_pos.saturating_sub(read_pos) as usize;
        let to_read = frames.min(avail);

        for i in 0..to_read {
            let slot = ((read_pos as usize) + i) % SHM_SLOT_FRAMES;
            let base = slot * ch;
            let out_base = i * ch;
            out[out_base] = f32::from_bits(self.samples_bits[base].load(Ordering::Relaxed));
            out[out_base + 1] = f32::from_bits(self.samples_bits[base + 1].load(Ordering::Relaxed));
        }

        if to_read < frames {
            out[to_read * ch..frames * ch].fill(0.0_f32);
            self.header.xrun_count.fetch_add(1, Ordering::Relaxed);
        }

        self.header
            .read_pos
            .store(read_pos.saturating_add(to_read as u64), Ordering::Release);
        to_read
    }

    /// Writes up to `samples.len() / 2` stereo frames without allocating or locking.
    pub fn write_frames(&self, samples: &[f32]) -> usize {
        let ch = CHANNELS as usize;
        let frames = samples.len() / ch;
        if frames == 0 {
            return 0;
        }

        let write_pos = self.header.write_pos.load(Ordering::Relaxed);
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        let used = write_pos.saturating_sub(read_pos) as usize;
        let free = SHM_SLOT_FRAMES.saturating_sub(used);
        let to_write = frames.min(free);

        for i in 0..to_write {
            let slot = ((write_pos as usize) + i) % SHM_SLOT_FRAMES;
            let base = slot * ch;
            let in_base = i * ch;
            self.samples_bits[base].store(samples[in_base].to_bits(), Ordering::Relaxed);
            self.samples_bits[base + 1].store(samples[in_base + 1].to_bits(), Ordering::Relaxed);
        }

        if to_write < frames {
            self.header.xrun_count.fetch_add(1, Ordering::Relaxed);
        }

        self.header
            .write_pos
            .store(write_pos.saturating_add(to_write as u64), Ordering::Release);
        to_write
    }
}

/// Complete shared memory arena layout (`ShmArenaHeader` + 64 `ShmSlotRegion`s + 64 `ShmDeviceNameSlot`s).
#[repr(C)]
pub struct ShmArenaLayout {
    pub header: ShmArenaHeader,
    pub slots: [ShmSlotRegion; SHM_ARENA_TOTAL_SLOTS],
    pub device_names: [ShmDeviceNameSlot; SHM_ARENA_TOTAL_SLOTS],
}

/// Owned `mmap` mapping over a POSIX `shm_open` region.
#[cfg(unix)]
pub struct ShmArena {
    ptr: *mut ShmArenaLayout,
    len: usize,
}

#[cfg(unix)]
// SAFETY: `ShmArena` owns a valid `mmap` mapping whose header and slots use atomic synchronization.
unsafe impl Send for ShmArena {}
#[cfg(unix)]
// SAFETY: Concurrent access is synchronized via atomics in `ShmArenaHeader` and `ShmSlotRegion`.
unsafe impl Sync for ShmArena {}

#[cfg(unix)]
impl ShmArena {
    /// Creates or opens `name`, sizes it to `ShmArenaLayout`, and `mmap`s it read-write.
    pub fn create_or_open(name: &str) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;

        let c_name = CString::new(name)
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm name: {e}")))?;
        let len = core::mem::size_of::<ShmArenaLayout>();

        // SAFETY: POSIX `shm_open`, `ftruncate`, `mmap`, and `close` with validated `c_name` and `len`.
        unsafe {
            let fd = libc::shm_open(
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_RDWR,
                libc::S_IRUSR as libc::c_uint | libc::S_IWUSR as libc::c_uint,
            );
            if fd < 0 {
                return Err(AudioBackendError::IpcError(format!(
                    "shm_open({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            if libc::ftruncate(fd, len as libc::off_t) != 0 {
                let err = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(AudioBackendError::IpcError(format!(
                    "ftruncate({name}) failed: {err}"
                )));
            }
            let mapped = libc::mmap(
                core::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            libc::close(fd);
            if mapped == libc::MAP_FAILED {
                return Err(AudioBackendError::IpcError(format!(
                    "mmap({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            Ok(Self {
                ptr: mapped.cast::<ShmArenaLayout>(),
                len,
            })
        }
    }

    /// Opens an existing `shm_open` region read-write and `mmap`s it.
    pub fn open_existing(name: &str) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;

        let c_name = CString::new(name)
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm name: {e}")))?;
        let len = core::mem::size_of::<ShmArenaLayout>();

        // SAFETY: POSIX `shm_open`, `mmap`, and `close` with validated `c_name` and `len`.
        unsafe {
            let fd = libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0);
            if fd < 0 {
                return Err(AudioBackendError::IpcError(format!(
                    "shm_open({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let mapped = libc::mmap(
                core::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            libc::close(fd);
            if mapped == libc::MAP_FAILED {
                return Err(AudioBackendError::IpcError(format!(
                    "mmap({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            Ok(Self {
                ptr: mapped.cast::<ShmArenaLayout>(),
                len,
            })
        }
    }

    /// Unlinks the POSIX shared memory object `name`.
    pub fn unlink(name: &str) -> Result<(), AudioBackendError> {
        use std::ffi::CString;

        let c_name = CString::new(name)
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm name: {e}")))?;
        // SAFETY: `c_name` is a valid NUL-terminated string.
        let rc = unsafe { libc::shm_unlink(c_name.as_ptr()) };
        if rc != 0 {
            return Err(AudioBackendError::IpcError(format!(
                "shm_unlink({name}) failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    /// Initializes the arena header and all 64 slots for `protocol_version`.
    pub fn initialize_arena(&mut self, protocol_version: u32, engine_pid: u32) {
        let layout = unsafe { &mut *self.ptr };
        layout.header.magic = SHM_ARENA_MAGIC;
        layout.header.protocol_version = protocol_version;
        layout.header.max_input_slots = SHM_ARENA_INPUT_SLOTS as u16;
        layout.header.max_output_slots = SHM_ARENA_OUTPUT_SLOTS as u16;
        layout
            .header
            .engine_pid
            .store(engine_pid, Ordering::Release);
        layout.header.peer_alive.store(true, Ordering::Release);
        layout.header.reserved = [0; 3];
        for slot in &mut layout.slots {
            slot.init();
        }
        for name_slot in &mut layout.device_names {
            name_slot.init();
        }
    }

    /// Returns a shared reference to the arena header.
    #[must_use]
    pub fn header(&self) -> &ShmArenaHeader {
        // SAFETY: `self.ptr` is a valid, aligned `mmap` of `ShmArenaLayout`.
        unsafe { &(*self.ptr).header }
    }

    /// Returns a mutable reference to the arena header.
    pub fn header_mut(&mut self) -> &mut ShmArenaHeader {
        // SAFETY: `self.ptr` is a valid, aligned `mmap` of `ShmArenaLayout` with exclusive `&mut self`.
        unsafe { &mut (*self.ptr).header }
    }

    /// Returns a shared reference to slot `index` (`0..64`).
    #[must_use]
    pub fn slot(&self, index: usize) -> Option<&ShmSlotRegion> {
        if index >= SHM_ARENA_TOTAL_SLOTS {
            return None;
        }
        // SAFETY: `index < SHM_ARENA_TOTAL_SLOTS` and `self.ptr` is valid for `ShmArenaLayout`.
        Some(unsafe { &(*self.ptr).slots[index] })
    }

    /// Returns a shared reference to device name slot `index` (`0..64`).
    #[must_use]
    pub fn device_name_slot(&self, index: usize) -> Option<&ShmDeviceNameSlot> {
        if index >= SHM_ARENA_TOTAL_SLOTS {
            return None;
        }
        // SAFETY: `index < SHM_ARENA_TOTAL_SLOTS` and `self.ptr` is valid for `ShmArenaLayout`.
        Some(unsafe { &(*self.ptr).device_names[index] })
    }

    /// Returns a mutable reference to device name slot `index` (`0..64`).
    pub fn device_name_slot_mut(&mut self, index: usize) -> Option<&mut ShmDeviceNameSlot> {
        if index >= SHM_ARENA_TOTAL_SLOTS {
            return None;
        }
        // SAFETY: `index < SHM_ARENA_TOTAL_SLOTS` and `self.ptr` is valid for `ShmArenaLayout` with exclusive `&mut self`.
        Some(unsafe { &mut (*self.ptr).device_names[index] })
    }
}

#[cfg(unix)]
impl Drop for ShmArena {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` and `self.len` came from a successful `mmap`.
            unsafe {
                libc::munmap(self.ptr.cast::<libc::c_void>(), self.len);
            }
        }
    }
}
