//! POSIX shared memory (`shm_open` / `mmap`) arena layout for macOS HAL driver
//! IPC (docs/adr/0009-gui-engine-and-metering-integration.md).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
#[cfg(unix)]
use std::sync::Arc;

use super::ring::{SHARED_RING_MAGIC, SHARED_RING_VERSION, SharedRingHeader};
#[cfg(unix)]
use super::{
    AudioBackend, AudioBackendError, AudioFormat, BackendCapabilities, DeviceLifecycleState,
    VirtualDeviceSpec,
};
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

/// macOS `shm_open` の 31 バイト未満制限を満たす標準共有メモリ名 (ADR 0106)。
pub const SHM_ARENA_NAME: &str = "/voxid-shm-v1";

/// File-backed shared memory path in `coreaudiod`-writable directory (ADR 0113, ADR 0115).
pub const SHM_FILE_FALLBACK_PATH: &str = "/Library/Preferences/Audio/Data/voxid-shm-v1";

/// `ShmArenaHeader::reserved[0]` に格納する、セグメントが `umask(0)` 下の `0o666` で作成済みであることを示すフラグ (ADR 0117)。
pub const SHM_HEADER_FLAG_WORLD_RW: u8 = 0x01;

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

/// Non-realtime shared memory metadata slot for virtual device display names and state (ADR 0050 / ADR 0106).
#[repr(C)]
pub struct ShmDeviceNameSlot {
    pub generation: AtomicU64,
    pub present: AtomicBool,
    pub enabled: AtomicBool,
    pub _pad: [u8; 2],
    pub name_len: AtomicU32,
    pub name_utf8: [u8; SHM_DEVICE_NAME_MAX_BYTES],
}

impl ShmDeviceNameSlot {
    /// Initializes the name slot in-place without allocating.
    pub fn init(&mut self) {
        self.generation.store(0, Ordering::Release);
        self.present.store(false, Ordering::Release);
        self.enabled.store(false, Ordering::Release);
        self._pad = [0; 2];
        self.name_len.store(0, Ordering::Release);
        self.name_utf8 = [0; SHM_DEVICE_NAME_MAX_BYTES];
    }

    /// Writes `present`, `enabled`, and `name` (UTF-8 truncated to `SHM_DEVICE_NAME_MAX_BYTES`)
    /// from a non-realtime thread using odd/even generation fencing.
    pub fn write_device_meta(&mut self, present: bool, enabled: bool, name: &str) {
        let truncated = truncate_utf8_bytes(name, SHM_DEVICE_NAME_MAX_BYTES);
        let bytes = truncated.as_bytes();
        let prev = self.generation.load(Ordering::Relaxed);
        let writing_gen = (prev & !1).wrapping_add(1);
        self.generation.store(writing_gen, Ordering::Release);
        fence(Ordering::Release);

        self.present.store(present, Ordering::Release);
        self.enabled.store(enabled, Ordering::Release);
        self.name_len.store(bytes.len() as u32, Ordering::Release);
        self.name_utf8[..bytes.len()].copy_from_slice(bytes);
        if bytes.len() < SHM_DEVICE_NAME_MAX_BYTES {
            self.name_utf8[bytes.len()..].fill(0);
        }

        fence(Ordering::Release);
        self.generation
            .store(writing_gen.wrapping_add(1), Ordering::Release);
    }

    /// Writes `name` as a present, enabled device slot from a non-realtime thread.
    pub fn write_name(&mut self, name: &str) {
        self.write_device_meta(true, true, name);
    }

    /// Reads a consistent `(generation, present, enabled, name)` snapshot.
    #[must_use]
    pub fn read_device_meta(&self) -> Option<(u64, bool, bool, String)> {
        let gen1 = self.generation.load(Ordering::Acquire);
        if gen1 == 0 || (gen1 & 1) != 0 {
            return None;
        }
        let present = self.present.load(Ordering::Acquire);
        let enabled = self.enabled.load(Ordering::Acquire);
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
            .map(|s| (gen1, present, enabled, s.to_string()))
    }

    /// Reads a consistent `(generation, name)` snapshot if a complete name is present.
    #[must_use]
    pub fn read_name(&self) -> Option<(u64, String)> {
        self.read_device_meta()
            .filter(|(_, present, _, _)| *present)
            .map(|(generation, _, _, name)| (generation, name))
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

/// Process-wide lock serializing `umask(0)` around `shm_open(O_CREAT | O_EXCL, 0o666)` (ADR 0117).
#[cfg(unix)]
static SHM_UMASK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    /// Maps an open file descriptor to `ShmArenaLayout` and closes `fd`.
    ///
    /// # Safety
    ///
    /// `fd` must be a valid open file descriptor sized to at least `len` bytes.
    unsafe fn map_and_close_fd(
        fd: libc::c_int,
        len: usize,
        label: &str,
    ) -> Result<Self, AudioBackendError> {
        // SAFETY: caller guarantees `fd` is valid and sized to at least `len`.
        unsafe {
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
                    "mmap({label}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            Ok(Self {
                ptr: mapped.cast::<ShmArenaLayout>(),
                len,
            })
        }
    }

    /// Applies `0o666` permissions and `len` size to a newly created/opened `fd`.
    ///
    /// # Safety
    ///
    /// `fd` must be a valid open file descriptor.
    unsafe fn configure_rw_fd(
        fd: libc::c_int,
        len: usize,
        label: &str,
    ) -> Result<(), AudioBackendError> {
        // SAFETY: caller guarantees `fd` is valid.
        unsafe {
            if libc::fchmod(fd, 0o666) != 0 {
                let err = std::io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::EPERM) => {
                        libc::close(fd);
                        return Err(AudioBackendError::PermissionDenied(format!(
                            "fchmod({label}, 0o666) failed: {err}"
                        )));
                    }
                    // macOS XNU returns EINVAL for fchmod on POSIX shm descriptors, while
                    // shm_open(..., 0o666) already creates the segment with 0o666 mode.
                    Some(libc::EINVAL) => {}
                    _ => {
                        libc::close(fd);
                        return Err(AudioBackendError::IpcError(format!(
                            "fchmod({label}, 0o666) failed: {err}"
                        )));
                    }
                }
            }
            let mut st: libc::stat = core::mem::zeroed();
            if libc::fstat(fd, &mut st) != 0 {
                let err = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(AudioBackendError::IpcError(format!(
                    "fstat({label}) failed: {err}"
                )));
            }
            let current_len = usize::try_from(st.st_size).unwrap_or(0);
            if current_len < len && libc::ftruncate(fd, len as libc::off_t) != 0 {
                let err = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(AudioBackendError::IpcError(format!(
                    "ftruncate({label}) failed: {err}"
                )));
            }
            Ok(())
        }
    }

    /// Executes `op` under `SHM_UMASK_LOCK` with `umask(0)`, restoring the previous `umask`.
    ///
    /// # Safety
    ///
    /// Caller must ensure `op` is safe to invoke with `umask(0)`.
    unsafe fn with_zero_umask<F>(op: F) -> Result<libc::c_int, std::io::Error>
    where
        F: FnOnce() -> libc::c_int,
    {
        let _guard = SHM_UMASK_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: Serialized by `SHM_UMASK_LOCK` so `umask` is modified and restored
        // without racing other `with_zero_umask` callers in this process.
        unsafe {
            let prev_umask = libc::umask(0);
            let fd = op();
            let err = (fd < 0).then(std::io::Error::last_os_error);
            libc::umask(prev_umask);
            match err {
                Some(e) => Err(e),
                None => Ok(fd),
            }
        }
    }

    /// Configures `fd`, maps `ShmArenaLayout`, and sets `SHM_HEADER_FLAG_WORLD_RW` in `reserved[0]`.
    ///
    /// # Safety
    ///
    /// `fd` must be a valid open descriptor for a newly created `0o666` shared memory object.
    unsafe fn map_world_rw_fd(
        fd: libc::c_int,
        len: usize,
        label: &str,
    ) -> Result<Self, AudioBackendError> {
        // SAFETY: caller guarantees `fd` is a valid open descriptor.
        unsafe {
            Self::configure_rw_fd(fd, len, label)?;
            let mut arena = Self::map_and_close_fd(fd, len, label)?;
            arena.header_mut().reserved[0] |= SHM_HEADER_FLAG_WORLD_RW;
            Ok(arena)
        }
    }

    /// Shared `O_CREAT | O_EXCL` + stale-unlinking recreate flow for POSIX SHM and file-backed SHM.
    ///
    /// # Safety
    ///
    /// `open_excl`, `open_existing`, and `unlink_stale` must perform valid POSIX fd/unlink operations.
    unsafe fn create_or_open_world_rw<FE, FX, FU>(
        op_name: &str,
        label: &str,
        mut open_excl: FE,
        open_existing: FX,
        unlink_stale: FU,
    ) -> Result<Self, AudioBackendError>
    where
        FE: FnMut() -> libc::c_int,
        FX: FnOnce() -> libc::c_int,
        FU: FnOnce() -> libc::c_int,
    {
        let len = core::mem::size_of::<ShmArenaLayout>();

        match unsafe { Self::with_zero_umask(&mut open_excl) } {
            Ok(fd) => return unsafe { Self::map_world_rw_fd(fd, len, label) },
            Err(err) if err.raw_os_error() == Some(libc::EEXIST) => {}
            Err(err) => {
                return Err(AudioBackendError::IpcError(format!(
                    "{op_name}({label}) failed: {err}"
                )));
            }
        }

        // Existing segment/file: open and inspect `SHM_HEADER_FLAG_WORLD_RW`.
        let fd = open_existing();
        if fd < 0 {
            return Err(AudioBackendError::IpcError(format!(
                "{op_name}({label}) failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let arena = unsafe {
            Self::configure_rw_fd(fd, len, label)?;
            Self::map_and_close_fd(fd, len, label)?
        };
        if (arena.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW) != 0 {
            return Ok(arena);
        }

        // Stale segment/file without `SHM_HEADER_FLAG_WORLD_RW`: unmap, unlink, and recreate as `0o666`.
        drop(arena);
        if unlink_stale() != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ENOENT) {
                return Err(AudioBackendError::IpcError(format!(
                    "unlink({label}) failed: {err}"
                )));
            }
        }
        let fd = unsafe { Self::with_zero_umask(open_excl) }.map_err(|err| {
            AudioBackendError::IpcError(format!("{op_name}({label}) failed: {err}"))
        })?;
        unsafe { Self::map_world_rw_fd(fd, len, label) }
    }

    /// Creates or opens `name`, sizes it to `ShmArenaLayout`, and `mmap`s it read-write.
    pub fn create_or_open(name: &str) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;

        let c_name = CString::new(name)
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm name: {e}")))?;
        // SAFETY: `c_name` is a valid NUL-terminated POSIX shm name.
        unsafe {
            Self::create_or_open_world_rw(
                "shm_open",
                name,
                || {
                    libc::shm_open(
                        c_name.as_ptr(),
                        libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                        0o666,
                    )
                },
                || libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0),
                || libc::shm_unlink(c_name.as_ptr()),
            )
        }
    }

    /// Creates or opens a file-backed shared memory arena at `path` with `0o666` permissions.
    pub fn create_or_open_file(
        path: impl AsRef<std::path::Path>,
    ) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let path = path.as_ref();
        let label = path.display().to_string();
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm file path: {e}")))?;

        // SAFETY: `c_path` is a valid NUL-terminated file path.
        unsafe {
            Self::create_or_open_world_rw(
                "open",
                &label,
                || {
                    libc::open(
                        c_path.as_ptr(),
                        libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                        0o666,
                    )
                },
                || libc::open(c_path.as_ptr(), libc::O_RDWR, 0),
                || libc::unlink(c_path.as_ptr()),
            )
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
            Self::map_and_close_fd(fd, len, name)
        }
    }

    /// Opens an existing file-backed shared memory arena at `path` read-write and `mmap`s it.
    pub fn open_existing_file(
        path: impl AsRef<std::path::Path>,
    ) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let path = path.as_ref();
        let label = path.display().to_string();
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm file path: {e}")))?;
        let len = core::mem::size_of::<ShmArenaLayout>();

        // SAFETY: POSIX `open`, `fstat`, `mmap`, and `close` with validated `c_path` and `len`.
        unsafe {
            let fd = libc::open(c_path.as_ptr(), libc::O_RDWR, 0);
            if fd < 0 {
                return Err(AudioBackendError::IpcError(format!(
                    "open({label}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let mut st: libc::stat = core::mem::zeroed();
            if libc::fstat(fd, &mut st) != 0 {
                let err = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(AudioBackendError::IpcError(format!(
                    "fstat({label}) failed: {err}"
                )));
            }
            if (st.st_size as usize) < len {
                libc::close(fd);
                return Err(AudioBackendError::IpcError(format!(
                    "shm file {label} too small: {} < {len}",
                    st.st_size
                )));
            }
            Self::map_and_close_fd(fd, len, &label)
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
        layout.header.reserved[0] &= SHM_HEADER_FLAG_WORLD_RW;
        layout.header.reserved[1] = 0;
        layout.header.reserved[2] = 0;
        for slot in &mut layout.slots {
            slot.init();
        }
        for name_slot in &mut layout.device_names {
            name_slot.init();
        }
    }

    /// Returns the raw pointer to the mapped [`ShmArenaLayout`].
    #[must_use]
    pub fn as_layout_ptr(&self) -> *const ShmArenaLayout {
        self.ptr.cast_const()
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

    /// Writes `present`, `enabled`, and `name` into device name slot `index` (`0..64`)
    /// through a shared `&ShmArena` reference using odd/even generation fencing.
    ///
    /// Callers must serialize concurrent writers (for example, via `&mut MacOsShmAudioBackend`).
    pub fn write_device_meta(&self, index: usize, present: bool, enabled: bool, name: &str) {
        if index >= SHM_ARENA_TOTAL_SLOTS {
            return;
        }
        let truncated = truncate_utf8_bytes(name, SHM_DEVICE_NAME_MAX_BYTES);
        let bytes = truncated.as_bytes();
        // SAFETY: `index < SHM_ARENA_TOTAL_SLOTS` and `self.ptr` is valid for `ShmArenaLayout`.
        // Atomic fields are accessed via shared references; `name_utf8` is written under the
        // odd/even `generation` fence without creating an intermediate `&mut` to the whole slot.
        unsafe {
            let slot_ptr = core::ptr::addr_of_mut!((*self.ptr).device_names[index]);
            let generation = &*core::ptr::addr_of!((*slot_ptr).generation);
            let present_atom = &*core::ptr::addr_of!((*slot_ptr).present);
            let enabled_atom = &*core::ptr::addr_of!((*slot_ptr).enabled);
            let name_len = &*core::ptr::addr_of!((*slot_ptr).name_len);
            let utf8_ptr = core::ptr::addr_of_mut!((*slot_ptr).name_utf8).cast::<u8>();

            let prev = generation.load(Ordering::Relaxed);
            let writing_gen = (prev & !1).wrapping_add(1);
            generation.store(writing_gen, Ordering::Release);
            fence(Ordering::Release);

            present_atom.store(present, Ordering::Release);
            enabled_atom.store(enabled, Ordering::Release);
            name_len.store(bytes.len() as u32, Ordering::Release);
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), utf8_ptr, bytes.len());
            if bytes.len() < SHM_DEVICE_NAME_MAX_BYTES {
                core::ptr::write_bytes(
                    utf8_ptr.add(bytes.len()),
                    0,
                    SHM_DEVICE_NAME_MAX_BYTES - bytes.len(),
                );
            }

            fence(Ordering::Release);
            generation.store(writing_gen.wrapping_add(1), Ordering::Release);
        }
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

    /// Opens an existing named POSIX shared memory arena and returns a read-only snapshot.
    pub fn inspect_named(name: &str) -> Result<ShmDiscoverySnapshot, AudioBackendError> {
        let arena = ShmArena::open_existing(name)?;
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
    /// Opens or creates the default cross-user POSIX shared memory arena (`SHM_ARENA_NAME`)
    /// with `0o666` permissions under `umask(0)` (ADR 0117, ADR 0147).
    pub fn open_default() -> Result<Self, AudioBackendError> {
        Self::open_named(SHM_ARENA_NAME)
    }

    /// Opens or creates a named shared memory arena and initializes it for the current process.
    pub fn open_named(name: &str) -> Result<Self, AudioBackendError> {
        let mut arena = ShmArena::create_or_open(name)?;
        arena.initialize_arena(crate::driver::SHM_PROTOCOL_VERSION, std::process::id());
        Ok(Self {
            arena: Arc::new(arena),
            slots: core::array::from_fn(|_| None),
        })
    }

    /// Opens or creates a file-backed shared memory arena at `path` and initializes it.
    pub fn open_file(path: impl AsRef<std::path::Path>) -> Result<Self, AudioBackendError> {
        let mut arena = ShmArena::create_or_open_file(path)?;
        arena.initialize_arena(crate::driver::SHM_PROTOCOL_VERSION, std::process::id());
        Ok(Self {
            arena: Arc::new(arena),
            slots: core::array::from_fn(|_| None),
        })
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
        let range = match direction {
            DeviceDirection::Input => 0..SHM_ARENA_INPUT_SLOTS,
            DeviceDirection::Output => SHM_ARENA_INPUT_SLOTS..SHM_ARENA_TOTAL_SLOTS,
        };
        range.into_iter().find(|&idx| self.slots[idx].is_none())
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
        let idx = self
            .allocate_slot_index(spec.direction)
            .ok_or(AudioBackendError::CapacityExceeded(spec.direction))?;
        self.slots[idx] = Some((spec.direction, spec.id, spec.name.clone(), spec.enabled));
        if let Some(slot) = self.arena.slot(idx) {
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
        self.arena
            .header()
            .peer_alive
            .store(false, Ordering::Release);
        for idx in 0..SHM_ARENA_TOTAL_SLOTS {
            if let Some(slot) = self.arena.slot(idx) {
                slot.header.active.store(false, Ordering::Release);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn adr0115_i1_a1_shm_arena_create_or_open_succeeds_on_existing_region_without_einval() {
        let _umask_guard = TestUmaskGuard::lock_only();
        let shm_name = format!("/voxid-t115-i1-{}", std::process::id());
        assert!(shm_name.len() < 31, "shm name too long: {shm_name}");
        let _ = ShmArena::unlink(&shm_name);

        let mut first = ShmArena::create_or_open(&shm_name).expect("first create_or_open");
        first.initialize_arena(3, 12345);
        assert_eq!(first.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(first.header().protocol_version, 3);
        assert_eq!(first.header().engine_pid.load(Ordering::Acquire), 12345);

        // Second call on the same existing POSIX shm region must skip ftruncate (avoiding EINVAL on macOS)
        // and preserve the existing header.
        let second = ShmArena::create_or_open(&shm_name).expect("second create_or_open");
        assert_eq!(second.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(second.header().protocol_version, 3);
        assert_eq!(second.header().engine_pid.load(Ordering::Acquire), 12345);

        drop(second);
        drop(first);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0115_i2_fallback_path_is_inside_coreaudiod_sandbox_writable_dir_with_0666() {
        use std::os::unix::fs::PermissionsExt;

        let path =
            std::env::temp_dir().join(format!("voxid-adr0115-i2-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let _umask_guard = TestUmaskGuard::set(0o022);
        let first = ShmArena::create_or_open_file(&path);
        let mut first = first.expect("first create_or_open_file");
        first.initialize_arena(3, 54321);

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o666, "file-backed shm must have 0o666 permissions");

        // Second create_or_open_file on existing file must also succeed and preserve header.
        let second = ShmArena::create_or_open_file(&path).expect("second create_or_open_file");
        assert_eq!(second.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(second.header().engine_pid.load(Ordering::Acquire), 54321);

        drop(second);
        drop(first);
        let _ = std::fs::remove_file(&path);
    }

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
    fn adr0117_i1_i2_a1_create_or_open_sets_world_rw_flag_and_restores_umask() {
        let _umask_guard = TestUmaskGuard::set(0o022);
        let shm_name = format!("/voxid-t117-a1-{}", std::process::id());
        assert!(shm_name.len() < 31, "shm name too long: {shm_name}");
        let _ = ShmArena::unlink(&shm_name);

        let mut arena = ShmArena::create_or_open(&shm_name).expect("create_or_open");
        assert_ne!(
            arena.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW,
            0,
            "newly created segment must have SHM_HEADER_FLAG_WORLD_RW set"
        );

        // Verify process umask was restored to 0o022.
        let current_umask = unsafe { libc::umask(0o022) };
        assert_eq!(
            current_umask, 0o022,
            "process umask must be restored to 0o022 after create_or_open"
        );

        // Verify initialize_arena preserves SHM_HEADER_FLAG_WORLD_RW and zeroes reserved[1..].
        arena.header_mut().reserved[1] = 0xAA;
        arena.header_mut().reserved[2] = 0x55;
        arena.initialize_arena(crate::driver::SHM_PROTOCOL_VERSION, 12345);
        assert_ne!(
            arena.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW,
            0,
            "initialize_arena must preserve SHM_HEADER_FLAG_WORLD_RW"
        );
        assert_eq!(arena.header().reserved[1..], [0, 0]);
        assert_eq!(crate::driver::SHM_PROTOCOL_VERSION, 3);

        drop(arena);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0117_i2_i3_a2_create_or_open_recreates_stale_segment_without_world_rw_flag() {
        use std::ffi::CString;

        let _umask_guard = TestUmaskGuard::lock_only();
        let shm_name = format!("/voxid-t117-a2-{}", std::process::id());
        assert!(shm_name.len() < 31, "shm name too long: {shm_name}");
        let _ = ShmArena::unlink(&shm_name);

        // Simulate a stale segment created without SHM_HEADER_FLAG_WORLD_RW (e.g. 0o644).
        let c_name = CString::new(shm_name.as_str()).unwrap();
        let len = core::mem::size_of::<ShmArenaLayout>();
        let stale = unsafe {
            let fd = libc::shm_open(
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o644,
            );
            assert!(
                fd >= 0,
                "stale shm_open failed: {}",
                std::io::Error::last_os_error()
            );
            ShmArena::configure_rw_fd(fd, len, &shm_name).expect("configure stale fd");
            let mut arena = ShmArena::map_and_close_fd(fd, len, &shm_name).expect("map stale fd");
            arena.initialize_arena(crate::driver::SHM_PROTOCOL_VERSION, 99999);
            arena.header_mut().reserved[0] = 0;
            arena
        };
        assert_eq!(stale.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW, 0);
        drop(stale);

        let recreated = ShmArena::create_or_open(&shm_name).expect("recreate stale segment");
        assert_ne!(
            recreated.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW,
            0,
            "recreated segment must have SHM_HEADER_FLAG_WORLD_RW set"
        );
        assert_eq!(
            recreated.header().engine_pid.load(Ordering::Acquire),
            0,
            "stale segment must have been unlinked and zero-initialized"
        );

        drop(recreated);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0117_i4_a3_create_or_open_preserves_existing_world_rw_segment() {
        let _umask_guard = TestUmaskGuard::lock_only();
        let shm_name = format!("/voxid-t117-a3-{}", std::process::id());
        assert!(shm_name.len() < 31, "shm name too long: {shm_name}");
        let _ = ShmArena::unlink(&shm_name);

        let mut first = ShmArena::create_or_open(&shm_name).expect("first create_or_open");
        first.initialize_arena(crate::driver::SHM_PROTOCOL_VERSION, 42424);
        assert_ne!(first.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW, 0);

        let second = ShmArena::create_or_open(&shm_name).expect("second create_or_open");
        assert_eq!(second.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(
            second.header().protocol_version,
            crate::driver::SHM_PROTOCOL_VERSION
        );
        assert_eq!(second.header().engine_pid.load(Ordering::Acquire), 42424);
        assert_ne!(second.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW, 0);

        drop(second);
        drop(first);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0125_i7_a2_create_or_open_file_sets_world_rw_restores_umask_and_recreates_stale() {
        let _umask_guard = TestUmaskGuard::set(0o022);
        let dir = std::env::temp_dir().join(format!("voxid-t125-i7-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("voxid-shm-test");
        let _ = std::fs::remove_file(&path);

        // 1. Fresh file creation sets SHM_HEADER_FLAG_WORLD_RW and restores umask to 0o022.
        let mut fresh = ShmArena::create_or_open_file(&path).expect("fresh create_or_open_file");
        assert_ne!(
            fresh.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW,
            0,
            "newly created file-backed arena must have SHM_HEADER_FLAG_WORLD_RW set"
        );
        let current_umask = unsafe {
            let m = libc::umask(0o022);
            libc::umask(m);
            m
        };
        assert_eq!(
            current_umask, 0o022,
            "process umask must be restored to 0o022 after create_or_open_file"
        );

        // 2. Simulate a stale file without SHM_HEADER_FLAG_WORLD_RW.
        fresh.header_mut().reserved[0] = 0;
        fresh.header_mut().magic = SHM_ARENA_MAGIC;
        drop(fresh);

        let recreated =
            ShmArena::create_or_open_file(&path).expect("recreate stale file-backed arena");
        assert_ne!(
            recreated.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW,
            0,
            "recreated file-backed arena must have SHM_HEADER_FLAG_WORLD_RW set"
        );
        assert_eq!(
            recreated.header().magic,
            0,
            "stale file must have been unlinked and zero-initialized"
        );

        drop(recreated);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn adr0147_i1_a1_open_default_uses_posix_shm_without_sip_file_creation() {
        let _umask_guard = TestUmaskGuard::lock_only();

        let mut backend = MacOsShmAudioBackend::open_default().expect("open_default");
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
        assert_eq!(mode, 0o666, "explicit file-backed shm must have 0o666");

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
