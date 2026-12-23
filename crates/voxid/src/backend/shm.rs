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

    /// Validates that `actual_uid` matches `expected_uid`, returning `PermissionDenied` otherwise.
    fn verify_uid_owner(
        actual_uid: libc::uid_t,
        expected_uid: libc::uid_t,
        label: &str,
    ) -> Result<(), AudioBackendError> {
        if actual_uid != expected_uid {
            return Err(AudioBackendError::PermissionDenied(format!(
                "{label} is owned by uid {actual_uid}, expected {expected_uid}"
            )));
        }
        Ok(())
    }

    /// Calls `fstat` on an open file descriptor without closing it.
    ///
    /// # Safety
    ///
    /// `fd` must be a valid open file descriptor.
    unsafe fn fstat_fd(fd: libc::c_int, label: &str) -> Result<libc::stat, AudioBackendError> {
        // SAFETY: caller guarantees `fd` is valid; zeroed `stat` is populated by `fstat`.
        unsafe {
            let mut st: libc::stat = core::mem::zeroed();
            if libc::fstat(fd, &mut st) != 0 {
                let err = std::io::Error::last_os_error();
                return Err(AudioBackendError::IpcError(format!(
                    "fstat({label}) failed: {err}"
                )));
            }
            Ok(st)
        }
    }

    /// Validates that a file-backed SHM descriptor refers to a regular file owned by `expected_uid`.
    fn validate_regular_file_stat(
        st: &libc::stat,
        expected_uid: libc::uid_t,
        label: &str,
    ) -> Result<(), AudioBackendError> {
        if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
            return Err(AudioBackendError::IpcError(format!(
                "shm file {label} is not a regular file"
            )));
        }
        Self::verify_uid_owner(st.st_uid, expected_uid, label)
    }

    /// Maps an `shm_open` error to `PermissionDenied` for `EACCES`/`EPERM`, or `IpcError` otherwise.
    fn map_open_error(op_name: &str, label: &str, err: std::io::Error) -> AudioBackendError {
        match err.raw_os_error() {
            Some(libc::EACCES | libc::EPERM) => {
                AudioBackendError::PermissionDenied(format!("{op_name}({label}) failed: {err}"))
            }
            _ => AudioBackendError::IpcError(format!("{op_name}({label}) failed: {err}")),
        }
    }

    /// Applies `mode` permissions and `len` size to a newly created/opened `fd`.
    ///
    /// # Safety
    ///
    /// `fd` must be a valid open file descriptor.
    unsafe fn configure_rw_fd(
        fd: libc::c_int,
        len: usize,
        label: &str,
        mode: libc::mode_t,
    ) -> Result<(), AudioBackendError> {
        // SAFETY: caller guarantees `fd` is valid.
        unsafe {
            if libc::fchmod(fd, mode) != 0 {
                let err = std::io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::EPERM) => {
                        libc::close(fd);
                        return Err(AudioBackendError::PermissionDenied(format!(
                            "fchmod({label}, {mode:#o}) failed: {err}"
                        )));
                    }
                    // macOS XNU returns EINVAL for fchmod on POSIX shm descriptors, while
                    // shm_open(..., mode) already creates the segment with the requested mode.
                    Some(libc::EINVAL) => {}
                    _ => {
                        libc::close(fd);
                        return Err(AudioBackendError::IpcError(format!(
                            "fchmod({label}, {mode:#o}) failed: {err}"
                        )));
                    }
                }
            }
            let st = match Self::fstat_fd(fd, label) {
                Ok(st) => st,
                Err(e) => {
                    libc::close(fd);
                    return Err(e);
                }
            };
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

    /// Configures `fd` as `0o666`, maps `ShmArenaLayout`, and sets `SHM_HEADER_FLAG_WORLD_RW` in `reserved[0]`.
    ///
    /// # Safety
    ///
    /// `fd` must be a valid open descriptor for a newly created `0o666` shared memory object.
    #[cfg(target_os = "macos")]
    unsafe fn map_world_rw_fd(
        fd: libc::c_int,
        len: usize,
        label: &str,
    ) -> Result<Self, AudioBackendError> {
        // SAFETY: caller guarantees `fd` is a valid open descriptor.
        unsafe {
            Self::configure_rw_fd(fd, len, label, 0o666)?;
            let mut arena = Self::map_and_close_fd(fd, len, label)?;
            arena.header_mut().reserved[0] |= SHM_HEADER_FLAG_WORLD_RW;
            Ok(arena)
        }
    }

    /// Creates a `0o666` POSIX shared memory object in a short-lived `fork()` child so the
    /// parent process `umask` is never mutated (ADR 0186).
    ///
    /// Returns `Ok(true)` when created, `Ok(false)` when `EEXIST`, and `Err` on failure.
    ///
    /// # Safety
    ///
    /// `c_name` must be a valid NUL-terminated POSIX shared memory name.
    #[cfg(target_os = "macos")]
    unsafe fn create_world_rw_shm_in_child(
        c_name: &std::ffi::CStr,
        label: &str,
    ) -> Result<bool, AudioBackendError> {
        // SAFETY: Child executes only async-signal-safe syscalls (`umask`, `shm_open`, `close`, `_exit`).
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(AudioBackendError::IpcError(format!(
                "fork({label}) failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        if pid == 0 {
            unsafe {
                libc::umask(0);
                let fd = libc::shm_open(
                    c_name.as_ptr(),
                    libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                    0o666,
                );
                if fd >= 0 {
                    let _ = libc::close(fd);
                    libc::_exit(0);
                }
                let errno = *libc::__error();
                if errno == libc::EEXIST {
                    libc::_exit(1);
                }
                libc::_exit(2);
            }
        }
        let mut status: libc::c_int = 0;
        loop {
            let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
            if waited < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(AudioBackendError::IpcError(format!(
                    "waitpid({label}) failed: {err}"
                )));
            }
            break;
        }
        if !libc::WIFEXITED(status) {
            return Err(AudioBackendError::IpcError(format!(
                "shm_open child({label}) terminated abnormally (status={status})"
            )));
        }
        match libc::WEXITSTATUS(status) {
            0 => Ok(true),
            1 => Ok(false),
            code => Err(AudioBackendError::IpcError(format!(
                "shm_open child({label}) failed with exit code {code}"
            ))),
        }
    }

    /// Opens an existing POSIX shared memory descriptor, verifies `st_uid == geteuid()`, and returns `(fd, len)`.
    ///
    /// # Safety
    ///
    /// `c_name` must be a valid NUL-terminated POSIX shared memory name.
    unsafe fn open_owned_shm_fd(
        c_name: &std::ffi::CStr,
        label: &str,
    ) -> Result<libc::c_int, AudioBackendError> {
        unsafe {
            let fd = libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0);
            if fd < 0 {
                return Err(Self::map_open_error(
                    "shm_open",
                    label,
                    std::io::Error::last_os_error(),
                ));
            }
            let st = match Self::fstat_fd(fd, label) {
                Ok(st) => st,
                Err(e) => {
                    libc::close(fd);
                    return Err(e);
                }
            };
            if let Err(e) = Self::verify_uid_owner(st.st_uid, libc::geteuid(), label) {
                libc::close(fd);
                return Err(e);
            }
            Ok(fd)
        }
    }

    /// Creates or opens a private `0o600` POSIX shared memory region without changing process `umask`.
    pub fn create_or_open_private(name: &str) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;

        let c_name = CString::new(name)
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm name: {e}")))?;
        let len = core::mem::size_of::<ShmArenaLayout>();

        // SAFETY: `c_name` is a valid NUL-terminated POSIX shm name.
        unsafe {
            let fd = libc::shm_open(
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600,
            );
            if fd >= 0 {
                Self::configure_rw_fd(fd, len, name, 0o600)?;
                return Self::map_and_close_fd(fd, len, name);
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EEXIST) {
                return Err(Self::map_open_error("shm_open", name, err));
            }
            let fd = Self::open_owned_shm_fd(&c_name, name)?;
            Self::configure_rw_fd(fd, len, name, 0o600)?;
            Self::map_and_close_fd(fd, len, name)
        }
    }

    /// Creates or opens `name`, sizes it to `ShmArenaLayout`, and `mmap`s it read-write.
    ///
    /// On macOS, isolates `umask(0)` in a short-lived `fork()` child so `_coreaudiod` can attach
    /// to `/voxid-shm-v1` without mutating the parent process `umask` (ADR 0186). On other Unix
    /// platforms, delegates to [`Self::create_or_open_private`] (`0o600`).
    pub fn create_or_open(name: &str) -> Result<Self, AudioBackendError> {
        #[cfg(not(target_os = "macos"))]
        {
            Self::create_or_open_private(name)
        }
        #[cfg(target_os = "macos")]
        {
            use std::ffi::CString;

            let c_name = CString::new(name)
                .map_err(|e| AudioBackendError::IpcError(format!("invalid shm name: {e}")))?;
            let len = core::mem::size_of::<ShmArenaLayout>();

            // SAFETY: `c_name` is a valid NUL-terminated POSIX shm name.
            unsafe {
                if Self::create_world_rw_shm_in_child(&c_name, name)? {
                    let fd = Self::open_owned_shm_fd(&c_name, name)?;
                    return Self::map_world_rw_fd(fd, len, name);
                }

                // Existing segment: verify UID ownership before any unlink or mmap.
                let fd = Self::open_owned_shm_fd(&c_name, name)?;
                Self::configure_rw_fd(fd, len, name, 0o666)?;
                let arena = Self::map_and_close_fd(fd, len, name)?;
                if (arena.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW) != 0 {
                    return Ok(arena);
                }

                // Stale segment owned by current UID without `SHM_HEADER_FLAG_WORLD_RW`.
                drop(arena);
                if libc::shm_unlink(c_name.as_ptr()) != 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() != Some(libc::ENOENT) {
                        return Err(AudioBackendError::IpcError(format!(
                            "shm_unlink({name}) failed: {err}"
                        )));
                    }
                }
                if !Self::create_world_rw_shm_in_child(&c_name, name)? {
                    return Err(AudioBackendError::IpcError(format!(
                        "shm_open({name}) failed: segment still exists after unlink"
                    )));
                }
                let fd = Self::open_owned_shm_fd(&c_name, name)?;
                Self::map_world_rw_fd(fd, len, name)
            }
        }
    }

    /// Creates or opens a file-backed shared memory arena at `path` with `0o600` permissions,
    /// `O_NOFOLLOW`, regular-file check, and effective-UID verification (ADR 0186).
    pub fn create_or_open_file(
        path: impl AsRef<std::path::Path>,
    ) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let path = path.as_ref();
        let label = path.display().to_string();
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm file path: {e}")))?;
        let len = core::mem::size_of::<ShmArenaLayout>();

        // SAFETY: `c_path` is a valid NUL-terminated file path.
        unsafe {
            let fd = libc::open(
                c_path.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR | libc::O_NOFOLLOW,
                0o600,
            );
            if fd >= 0 {
                Self::configure_rw_fd(fd, len, &label, 0o600)?;
                return Self::map_and_close_fd(fd, len, &label);
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EEXIST) {
                return Err(AudioBackendError::IpcError(format!(
                    "open({label}) failed: {err}"
                )));
            }

            // Existing entry: open with O_NOFOLLOW and verify regular file + owner before unlink/mmap.
            let fd = libc::open(c_path.as_ptr(), libc::O_RDWR | libc::O_NOFOLLOW, 0);
            if fd < 0 {
                return Err(AudioBackendError::IpcError(format!(
                    "open({label}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let st = match Self::fstat_fd(fd, &label) {
                Ok(st) => st,
                Err(e) => {
                    libc::close(fd);
                    return Err(e);
                }
            };
            if let Err(e) = Self::validate_regular_file_stat(&st, libc::geteuid(), &label) {
                libc::close(fd);
                return Err(e);
            }
            if (st.st_mode & 0o077) == 0 {
                Self::configure_rw_fd(fd, len, &label, 0o600)?;
                return Self::map_and_close_fd(fd, len, &label);
            }

            // Same-UID regular file with group/other bits set: unlink and recreate as `0o600`.
            libc::close(fd);
            if libc::unlink(c_path.as_ptr()) != 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::ENOENT) {
                    return Err(AudioBackendError::IpcError(format!(
                        "unlink({label}) failed: {err}"
                    )));
                }
            }
            let fd = libc::open(
                c_path.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR | libc::O_NOFOLLOW,
                0o600,
            );
            if fd < 0 {
                return Err(AudioBackendError::IpcError(format!(
                    "open({label}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            Self::configure_rw_fd(fd, len, &label, 0o600)?;
            Self::map_and_close_fd(fd, len, &label)
        }
    }

    /// Opens an existing `shm_open` region read-write and `mmap`s it without checking UID
    /// ownership (used by the `_coreaudiod` HAL driver to attach to user-owned `/voxid-shm-v1`).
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

    /// Opens an existing POSIX shared memory region owned by the current effective UID.
    pub fn open_existing_owned(name: &str) -> Result<Self, AudioBackendError> {
        use std::ffi::CString;

        let c_name = CString::new(name)
            .map_err(|e| AudioBackendError::IpcError(format!("invalid shm name: {e}")))?;
        let len = core::mem::size_of::<ShmArenaLayout>();

        // SAFETY: `c_name` is a valid NUL-terminated POSIX shm name; ownership is verified via `fstat`.
        unsafe {
            let fd = Self::open_owned_shm_fd(&c_name, name)?;
            Self::map_and_close_fd(fd, len, name)
        }
    }

    /// Opens an existing file-backed shared memory arena at `path` read-write and `mmap`s it,
    /// enforcing `O_NOFOLLOW`, `S_ISREG`, current effective UID ownership, and mode `0o600`.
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
            let fd = libc::open(c_path.as_ptr(), libc::O_RDWR | libc::O_NOFOLLOW, 0);
            if fd < 0 {
                return Err(AudioBackendError::IpcError(format!(
                    "open({label}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let st = match Self::fstat_fd(fd, &label) {
                Ok(st) => st,
                Err(e) => {
                    libc::close(fd);
                    return Err(e);
                }
            };
            if let Err(e) = Self::validate_regular_file_stat(&st, libc::geteuid(), &label) {
                libc::close(fd);
                return Err(e);
            }
            if (st.st_mode & 0o077) != 0 {
                libc::close(fd);
                return Err(AudioBackendError::PermissionDenied(format!(
                    "shm file {label} has overly permissive mode {:#o}",
                    st.st_mode & 0o777
                )));
            }
            let file_len = usize::try_from(st.st_size).unwrap_or(0);
            if file_len < len {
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
        assert_eq!(mode, 0o600, "file-backed shm must have 0o600 permissions");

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
        #[cfg(target_os = "macos")]
        assert_ne!(
            arena.header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW,
            0,
            "newly created segment must have SHM_HEADER_FLAG_WORLD_RW set"
        );
        #[cfg(not(target_os = "macos"))]
        {
            use std::ffi::CString;
            let c_name = CString::new(shm_name.as_str()).unwrap();
            let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0) };
            assert!(fd >= 0);
            let st = unsafe { ShmArena::fstat_fd(fd, &shm_name) }.expect("fstat");
            unsafe { libc::close(fd) };
            assert_eq!(st.st_mode & 0o777, 0o600);
        }

        // Verify process umask remained 0o022.
        let current_umask = unsafe { libc::umask(0o022) };
        assert_eq!(
            current_umask, 0o022,
            "process umask must remain 0o022 after create_or_open"
        );

        // Verify initialize_arena preserves SHM_HEADER_FLAG_WORLD_RW and zeroes reserved[1..].
        arena.header_mut().reserved[1] = 0xAA;
        arena.header_mut().reserved[2] = 0x55;
        arena.initialize_arena(crate::driver::SHM_PROTOCOL_VERSION, 12345);
        #[cfg(target_os = "macos")]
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

    #[cfg(target_os = "macos")]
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
            ShmArena::configure_rw_fd(fd, len, &shm_name, 0o666).expect("configure stale fd");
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

    #[cfg(target_os = "macos")]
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
        use std::os::unix::fs::PermissionsExt;

        let _umask_guard = TestUmaskGuard::set(0o022);
        let dir = std::env::temp_dir().join(format!("voxid-t125-i7-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("voxid-shm-test");
        let _ = std::fs::remove_file(&path);

        // 1. Fresh file creation uses 0o600 and leaves parent umask at 0o022.
        let mut fresh = ShmArena::create_or_open_file(&path).expect("fresh create_or_open_file");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "fresh file-backed arena must be 0o600");
        let current_umask = unsafe {
            let m = libc::umask(0o022);
            libc::umask(m);
            m
        };
        assert_eq!(
            current_umask, 0o022,
            "process umask must remain 0o022 after create_or_open_file"
        );

        // 2. Simulate a stale same-UID file with group/other permission bits set (0o644).
        fresh.header_mut().magic = SHM_ARENA_MAGIC;
        drop(fresh);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("chmod stale file to 0o644");

        let recreated =
            ShmArena::create_or_open_file(&path).expect("recreate stale file-backed arena");
        let recreated_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            recreated_mode, 0o600,
            "recreated file-backed arena must be 0o600"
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

    #[test]
    fn adr0186_i1_a1_shm_create_does_not_mutate_parent_umask() {
        use std::sync::atomic::AtomicBool;

        let _umask_guard = TestUmaskGuard::set(0o022);
        let stop = Arc::new(AtomicBool::new(false));
        let observed_zero = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let zero_bg = Arc::clone(&observed_zero);
        let watcher = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                let m = unsafe { libc::umask(0o022) };
                if m == 0 {
                    zero_bg.store(true, Ordering::Relaxed);
                }
                if m != 0o022 {
                    unsafe { libc::umask(0o022) };
                }
            }
        });

        let pid = std::process::id();
        let shm_pub = format!("/voxid-t186-p-{pid}");
        let shm_priv = format!("/voxid-t186-r-{pid}");
        let file_path = std::env::temp_dir().join(format!("voxid-t186-f-{pid}.bin"));
        let _ = ShmArena::unlink(&shm_pub);
        let _ = ShmArena::unlink(&shm_priv);
        let _ = std::fs::remove_file(&file_path);

        for _ in 0..8 {
            let a = ShmArena::create_or_open(&shm_pub).expect("create_or_open");
            drop(a);
            let _ = ShmArena::unlink(&shm_pub);

            let b = ShmArena::create_or_open_private(&shm_priv).expect("create_or_open_private");
            drop(b);
            let _ = ShmArena::unlink(&shm_priv);

            let c = ShmArena::create_or_open_file(&file_path).expect("create_or_open_file");
            drop(c);
            let _ = std::fs::remove_file(&file_path);
        }

        stop.store(true, Ordering::Relaxed);
        watcher.join().expect("watcher thread");

        let final_umask = unsafe { libc::umask(0o022) };
        assert_eq!(final_umask, 0o022);
        assert!(
            !observed_zero.load(Ordering::Relaxed),
            "parent process umask must never become 0 during SHM creation"
        );
    }

    #[test]
    fn adr0186_i2_a1_file_shm_enforces_0600_and_rejects_symlinks() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{PermissionsExt, symlink};

        let _umask_guard = TestUmaskGuard::set(0o022);
        let dir = std::env::temp_dir().join(format!("voxid-t186-i2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let target = dir.join("target.bin");
        let sym = dir.join("link.bin");
        let fifo = dir.join("pipe.fifo");
        let regular = dir.join("regular.bin");

        std::fs::write(&target, b"placeholder").expect("create target");
        symlink(&target, &sym).expect("create symlink");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

        // Symlinks must be rejected with IpcError and not unlinked.
        assert!(matches!(
            ShmArena::create_or_open_file(&sym),
            Err(AudioBackendError::IpcError(_))
        ));
        assert!(sym.symlink_metadata().is_ok());
        assert!(matches!(
            ShmArena::open_existing_file(&sym),
            Err(AudioBackendError::IpcError(_))
        ));

        // Non-regular files (FIFO) must be rejected with IpcError and not unlinked.
        assert!(matches!(
            ShmArena::create_or_open_file(&fifo),
            Err(AudioBackendError::IpcError(_))
        ));
        assert!(fifo.exists());
        assert!(matches!(
            ShmArena::open_existing_file(&fifo),
            Err(AudioBackendError::IpcError(_))
        ));

        // Fresh regular file must be created with 0o600.
        let mut arena = ShmArena::create_or_open_file(&regular).expect("create regular");
        arena.header_mut().magic = SHM_ARENA_MAGIC;
        drop(arena);
        assert_eq!(
            std::fs::metadata(&regular).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // open_existing_file must reject (st_mode & 0o077) != 0 with PermissionDenied.
        std::fs::set_permissions(&regular, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            ShmArena::open_existing_file(&regular),
            Err(AudioBackendError::PermissionDenied(_))
        ));

        // create_or_open_file must unlink same-UID stale file with 0o077 bits and recreate at 0o600.
        let recreated = ShmArena::create_or_open_file(&regular).expect("recreate stale file");
        assert_eq!(recreated.header().magic, 0);
        assert_eq!(
            std::fs::metadata(&regular).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(recreated);

        // Shared regular-file stat validator rejects wrong UID with PermissionDenied.
        let mut fake_stat: libc::stat = unsafe { core::mem::zeroed() };
        fake_stat.st_mode = libc::S_IFREG | 0o600;
        fake_stat.st_uid = unsafe { libc::geteuid() }.wrapping_add(1);
        assert!(matches!(
            ShmArena::validate_regular_file_stat(&fake_stat, unsafe { libc::geteuid() }, "test"),
            Err(AudioBackendError::PermissionDenied(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0186_i2_i3_a1_private_posix_shm_and_uid_validation() {
        use std::ffi::CString;

        let _umask_guard = TestUmaskGuard::set(0o022);
        let shm_name = format!("/voxid-t186-priv-{}", std::process::id());
        assert!(shm_name.len() < 31, "shm name too long: {shm_name}");
        let _ = ShmArena::unlink(&shm_name);

        let mut arena =
            ShmArena::create_or_open_private(&shm_name).expect("create_or_open_private");
        arena.initialize_arena(crate::driver::SHM_PROTOCOL_VERSION, 77777);

        let c_name = CString::new(shm_name.as_str()).unwrap();
        let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0) };
        assert!(fd >= 0);
        let st = unsafe { ShmArena::fstat_fd(fd, &shm_name) }.expect("fstat");
        unsafe { libc::close(fd) };
        assert_eq!(st.st_mode & 0o777, 0o600, "private POSIX shm must be 0o600");

        // open_existing_owned succeeds for the same effective UID.
        let owned = ShmArena::open_existing_owned(&shm_name).expect("open_existing_owned");
        assert_eq!(owned.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(owned.header().engine_pid.load(Ordering::Acquire), 77777);

        // Shared UID ownership validator rejects mismatched UID with PermissionDenied.
        let current_uid = unsafe { libc::geteuid() };
        assert!(matches!(
            ShmArena::verify_uid_owner(current_uid.wrapping_add(1), current_uid, &shm_name),
            Err(AudioBackendError::PermissionDenied(_))
        ));
        assert!(ShmArena::verify_uid_owner(current_uid, current_uid, &shm_name).is_ok());

        drop(owned);
        drop(arena);
        let _ = ShmArena::unlink(&shm_name);
    }
}
