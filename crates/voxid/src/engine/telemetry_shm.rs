//! User-scoped single-writer / multi-reader shared-memory telemetry ring
//! (`TelemetryShmRing`) for streaming [`WaveformBucket`] and meter updates from
//! the resident daemon to attached GUI/CLI clients (ADR 0162).
//!
//! Layout is completely separate from `Voxid.driver`'s `/voxid-shm-v1` audio I/O
//! arena (`SHM_PROTOCOL_VERSION = 3`). On Unix the segment is created at
//! `/voxid-telemetry-<uid>-v1` with mode `0o600`; on Windows it is the named file
//! mapping `Local\voxid-telemetry-<SID>-v1` with a current-user-only DACL
//! (root ADR 0226 section 7).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use crate::telemetry::{ChannelId, WaveformBucket};

/// Magic tag (`"VOXT"`) stored in [`TelemetryShmHeader::magic`].
pub const TELEMETRY_SHM_MAGIC: u32 = 0x564F_5854;

/// Layout version stored in [`TelemetryShmHeader::version`].
pub const TELEMETRY_SHM_VERSION: u32 = 1;

/// Fixed slot count in the telemetry ring buffer.
pub const TELEMETRY_SHM_CAPACITY: usize = 4096;

/// Bit 0 in [`TelemetryBucketSlot::flags`]: clip detected.
pub const TELEMETRY_FLAG_CLIPPED: u32 = 1;

/// Byte offset of slot array after [`TelemetryShmHeader`], aligned for [`TelemetryBucketSlot`].
const SLOTS_OFFSET: usize = {
    let hdr = core::mem::size_of::<TelemetryShmHeader>();
    let align = core::mem::align_of::<TelemetryBucketSlot>();
    (hdr + align - 1) & !(align - 1)
};

/// Total byte size of a `TelemetryShmRing` mapping.
#[must_use]
pub const fn telemetry_shm_byte_len() -> usize {
    SLOTS_OFFSET + TELEMETRY_SHM_CAPACITY * core::mem::size_of::<TelemetryBucketSlot>()
}

/// Returns the default per-user telemetry mapping name of the current user:
/// `/voxid-telemetry-<uid>-v1` on Unix and `Local\voxid-telemetry-<SID>-v1` on
/// Windows (root ADR 0226 section 7).
#[cfg(all(any(unix, windows), not(target_arch = "wasm32"), feature = "ipc"))]
#[must_use]
pub fn current_user_telemetry_shm_name() -> String {
    #[cfg(unix)]
    {
        default_telemetry_shm_name(crate::engine::ipc::transport::current_user_id())
    }
    #[cfg(windows)]
    {
        format!(
            "Local\\voxid-telemetry-{}-v1",
            crate::engine::ipc::transport::current_user_id()
        )
    }
}

/// Returns the default per-user POSIX shared-memory name (`/voxid-telemetry-<uid>-v1`).
///
/// Always strictly under macOS's 31-byte `shm_open` name limit (max 30 bytes for `u32::MAX`).
#[must_use]
pub fn default_telemetry_shm_name(uid: u32) -> String {
    format!("/voxid-telemetry-{uid}-v1")
}

/// Header at offset 0 of a `TelemetryShmRing` mapping.
#[repr(C)]
pub struct TelemetryShmHeader {
    pub magic: u32,
    pub version: u32,
    pub capacity: u32,
    pub reserved: u32,
    pub epoch: AtomicU64,
    pub write_seq: AtomicU64,
    pub engine_pid: AtomicU32,
    pub cpu_usage_pct_bits: AtomicU32,
}

/// Fixed-size seqlock-protected slot holding one [`WaveformBucket`].
#[repr(C)]
pub struct TelemetryBucketSlot {
    /// Even value (> 0) indicates stable data; odd value indicates write in progress.
    pub guard: AtomicU64,
    pub channel_id: u32,
    pub flags: u32,
    pub seq: u64,
    pub peak_l_linear: f32,
    pub peak_r_linear: f32,
    pub rms_l_linear: f32,
    pub rms_r_linear: f32,
    pub true_peak_dbtp: f32,
    pub lufs_momentary: f32,
}

/// Bounded in-process fallback ring used to answer `IpcRequest::PollTelemetry`.
#[derive(Debug, Clone)]
pub struct TelemetryHistoryBuffer {
    epoch: u64,
    next_seq: u64,
    capacity: usize,
    entries: VecDeque<(u64, WaveformBucket)>,
}

impl TelemetryHistoryBuffer {
    /// Creates an empty fallback buffer for `epoch` with capacity `capacity`.
    #[must_use]
    pub fn new(epoch: u64, capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            epoch,
            next_seq: 0,
            capacity: cap,
            entries: VecDeque::with_capacity(cap.min(TELEMETRY_SHM_CAPACITY)),
        }
    }

    /// Returns the current daemon telemetry epoch.
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Returns the next sequence number to be assigned (`write_seq`).
    #[must_use]
    pub const fn latest_seq(&self) -> u64 {
        self.next_seq
    }

    /// Appends a bucket, evicting the oldest entry if full.
    pub fn push(&mut self, mut bucket: WaveformBucket) -> u64 {
        let seq = self.next_seq;
        bucket.seq = seq;
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back((seq, bucket));
        self.next_seq = self.next_seq.wrapping_add(1);
        seq
    }

    /// Returns up to `max_buckets` entries with sequence `>= since_seq` (or all
    /// available entries when `epoch` changed).
    #[must_use]
    pub fn poll(
        &self,
        client_epoch: u64,
        since_seq: u64,
        max_buckets: usize,
    ) -> (u64, u64, Vec<WaveformBucket>) {
        let start = if client_epoch != self.epoch {
            0
        } else {
            since_seq
        };
        let limit = max_buckets.max(1).min(self.capacity);
        let buckets = self
            .entries
            .iter()
            .filter(|(seq, _)| *seq >= start)
            .take(limit)
            .map(|(_, b)| *b)
            .collect();
        (self.epoch, self.next_seq, buckets)
    }
}

/// Initializes a zeroed/existing ring header and slots for a new writer epoch.
///
/// # Safety
/// `base` must point to a valid, exclusively-written mapping of at least
/// [`telemetry_shm_byte_len`] bytes aligned to `align_of::<TelemetryShmHeader>()`.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
unsafe fn init_header_and_slots(base: *mut u8, pid: u32) -> u64 {
    let hdr = unsafe { &mut *(base.cast::<TelemetryShmHeader>()) };
    let prev_valid = hdr.magic == TELEMETRY_SHM_MAGIC
        && hdr.version == TELEMETRY_SHM_VERSION
        && hdr.capacity == TELEMETRY_SHM_CAPACITY as u32;
    let next_epoch = if prev_valid {
        hdr.epoch.load(Ordering::Relaxed).wrapping_add(1).max(1)
    } else {
        1
    };

    // Reset write_seq and clear slot guards before publishing the new epoch so
    // concurrent readers never mistake old-epoch slots for new-epoch data.
    hdr.write_seq.store(0, Ordering::Release);
    let slots_ptr = unsafe { base.add(SLOTS_OFFSET).cast::<TelemetryBucketSlot>() };
    for i in 0..TELEMETRY_SHM_CAPACITY {
        unsafe {
            (*slots_ptr.add(i)).guard.store(0, Ordering::Release);
        }
    }
    fence(Ordering::Release);

    hdr.magic = TELEMETRY_SHM_MAGIC;
    hdr.version = TELEMETRY_SHM_VERSION;
    hdr.capacity = TELEMETRY_SHM_CAPACITY as u32;
    hdr.reserved = 0;
    hdr.engine_pid.store(pid, Ordering::Release);
    hdr.cpu_usage_pct_bits
        .store(f32::NAN.to_bits(), Ordering::Release);
    hdr.epoch.store(next_epoch, Ordering::Release);
    next_epoch
}

/// Writes one bucket into slot `seq % TELEMETRY_SHM_CAPACITY` using seqlock ordering.
///
/// # Safety
/// `base` must point to a valid mapping initialized by [`init_header_and_slots`],
/// with at most one writer at any time.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
unsafe fn write_bucket_at(base: *mut u8, bucket: WaveformBucket) -> u64 {
    let hdr = unsafe { &*(base.cast::<TelemetryShmHeader>()) };
    let seq = hdr.write_seq.load(Ordering::Relaxed);
    let idx = (seq as usize) % TELEMETRY_SHM_CAPACITY;
    let slot = unsafe {
        &mut *(base
            .add(SLOTS_OFFSET)
            .cast::<TelemetryBucketSlot>()
            .add(idx))
    };

    let prev_guard = slot.guard.load(Ordering::Relaxed);
    let writing_guard = (prev_guard & !1).wrapping_add(1);
    slot.guard.store(writing_guard, Ordering::Release);
    fence(Ordering::Release);

    slot.channel_id = bucket.channel_id.0;
    slot.flags = if bucket.clipped {
        TELEMETRY_FLAG_CLIPPED
    } else {
        0
    };
    slot.seq = seq;
    slot.peak_l_linear = bucket.peak_l_linear;
    slot.peak_r_linear = bucket.peak_r_linear;
    slot.rms_l_linear = bucket.rms_l_linear;
    slot.rms_r_linear = bucket.rms_r_linear;
    slot.true_peak_dbtp = bucket.true_peak_dbtp;
    slot.lufs_momentary = bucket.lufs_momentary;

    fence(Ordering::Release);
    slot.guard
        .store(writing_guard.wrapping_add(1), Ordering::Release);
    hdr.write_seq.store(seq.wrapping_add(1), Ordering::Release);
    seq
}

/// Attempts a lock-free seqlock read of `expected_seq`.
///
/// Returns `Some(bucket)` on a consistent snapshot, or `None` if the slot was
/// overwritten or empty.
///
/// # Safety
/// `base` must point to a valid read-accessible mapping of at least
/// [`telemetry_shm_byte_len`] bytes.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
unsafe fn read_slot_seqlock(base: *const u8, expected_seq: u64) -> Option<WaveformBucket> {
    let idx = (expected_seq as usize) % TELEMETRY_SHM_CAPACITY;
    let slot = unsafe {
        &*(base
            .add(SLOTS_OFFSET)
            .cast::<TelemetryBucketSlot>()
            .add(idx))
    };
    for _ in 0..8 {
        let g1 = slot.guard.load(Ordering::Acquire);
        if g1 == 0 || (g1 & 1) != 0 {
            core::hint::spin_loop();
            continue;
        }
        let channel_id = unsafe { core::ptr::read_volatile(&slot.channel_id) };
        let flags = unsafe { core::ptr::read_volatile(&slot.flags) };
        let seq = unsafe { core::ptr::read_volatile(&slot.seq) };
        let peak_l_linear = unsafe { core::ptr::read_volatile(&slot.peak_l_linear) };
        let peak_r_linear = unsafe { core::ptr::read_volatile(&slot.peak_r_linear) };
        let rms_l_linear = unsafe { core::ptr::read_volatile(&slot.rms_l_linear) };
        let rms_r_linear = unsafe { core::ptr::read_volatile(&slot.rms_r_linear) };
        let true_peak_dbtp = unsafe { core::ptr::read_volatile(&slot.true_peak_dbtp) };
        let lufs_momentary = unsafe { core::ptr::read_volatile(&slot.lufs_momentary) };
        fence(Ordering::Acquire);
        let g2 = slot.guard.load(Ordering::Acquire);
        if g1 == g2 {
            if seq != expected_seq {
                return None;
            }
            return Some(WaveformBucket {
                channel_id: ChannelId(channel_id),
                seq,
                peak_l_linear,
                peak_r_linear,
                rms_l_linear,
                rms_r_linear,
                true_peak_dbtp,
                lufs_momentary,
                clipped: (flags & TELEMETRY_FLAG_CLIPPED) != 0,
            });
        }
    }
    None
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
mod unix {
    use std::ffi::CString;
    use std::fs::{self, OpenOptions};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::ptr;

    use super::{
        TELEMETRY_SHM_CAPACITY, TELEMETRY_SHM_MAGIC, TELEMETRY_SHM_VERSION, TelemetryShmHeader,
        telemetry_shm_byte_len,
    };
    use crate::engine::EngineError;

    #[derive(Debug, Clone)]
    enum ShmBacking {
        Posix(String),
        File(PathBuf),
    }

    pub(super) struct MmapRegion {
        pub(super) ptr: *mut u8,
        len: usize,
        backing: ShmBacking,
        pub(super) writable: bool,
    }

    // SAFETY: Writer has unique ownership (`&mut self`) and reader performs only
    // atomic/volatile reads through a read-only mapping.
    unsafe impl Send for MmapRegion {}

    impl Drop for MmapRegion {
        fn drop(&mut self) {
            if !self.ptr.is_null() && self.len > 0 {
                // SAFETY: `ptr` and `len` come directly from a successful `mmap`.
                unsafe {
                    let _ = libc::munmap(self.ptr.cast::<libc::c_void>(), self.len);
                }
            }
        }
    }

    impl MmapRegion {
        pub(super) fn create_posix(name: &str) -> Result<Self, EngineError> {
            let c_name = CString::new(name)
                .map_err(|_| EngineError::Ipc(format!("invalid telemetry shm name: {name}")))?;
            let len = telemetry_shm_byte_len();
            // SAFETY: POSIX `shm_open`, `fstat`, `ftruncate`, `fchmod`, `mmap`, and `close`.
            unsafe {
                let fd = libc::shm_open(c_name.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o600);
                if fd < 0 {
                    return Err(EngineError::Ipc(format!(
                        "shm_open({name}) failed: {}",
                        std::io::Error::last_os_error()
                    )));
                }
                let _ = libc::fchmod(fd, 0o600);
                let mut stat: libc::stat = core::mem::zeroed();
                let need_trunc = if libc::fstat(fd, &mut stat) == 0 {
                    (stat.st_size as usize) < len
                } else {
                    true
                };
                if need_trunc && libc::ftruncate(fd, len as libc::off_t) != 0 {
                    let err = std::io::Error::last_os_error();
                    libc::close(fd);
                    return Err(EngineError::Ipc(format!(
                        "ftruncate({name}, {len}) failed: {err}"
                    )));
                }
                let ptr = libc::mmap(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                );
                let mmap_err = std::io::Error::last_os_error();
                libc::close(fd);
                if ptr == libc::MAP_FAILED {
                    return Err(EngineError::Ipc(format!("mmap({name}) failed: {mmap_err}")));
                }
                Ok(Self {
                    ptr: ptr.cast::<u8>(),
                    len,
                    backing: ShmBacking::Posix(name.to_string()),
                    writable: true,
                })
            }
        }

        pub(super) fn open_posix_readonly(name: &str) -> Result<Self, EngineError> {
            let c_name = CString::new(name)
                .map_err(|_| EngineError::Ipc(format!("invalid telemetry shm name: {name}")))?;
            let len = telemetry_shm_byte_len();
            // SAFETY: POSIX `shm_open(O_RDONLY)`, `fstat`, `mmap(PROT_READ)`, and `close`.
            unsafe {
                let fd = libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0);
                if fd < 0 {
                    return Err(EngineError::Ipc(format!(
                        "shm_open({name}, O_RDONLY) failed: {}",
                        std::io::Error::last_os_error()
                    )));
                }
                let mut stat: libc::stat = core::mem::zeroed();
                if libc::fstat(fd, &mut stat) != 0 || (stat.st_size as usize) < len {
                    libc::close(fd);
                    return Err(EngineError::Ipc(format!(
                        "telemetry shm {name} is smaller than expected ({len} bytes)"
                    )));
                }
                let ptr = libc::mmap(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    fd,
                    0,
                );
                let mmap_err = std::io::Error::last_os_error();
                libc::close(fd);
                if ptr == libc::MAP_FAILED {
                    return Err(EngineError::Ipc(format!(
                        "mmap({name}, PROT_READ) failed: {mmap_err}"
                    )));
                }
                Ok(Self {
                    ptr: ptr.cast::<u8>(),
                    len,
                    backing: ShmBacking::Posix(name.to_string()),
                    writable: false,
                })
            }
        }

        pub(super) fn create_file(path: &Path) -> Result<Self, EngineError> {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| EngineError::Ipc(format!("create telemetry dir: {e}")))?;
            }
            let len = telemetry_shm_byte_len();
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(path)
                .map_err(|e| EngineError::Ipc(format!("open telemetry file: {e}")))?;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
            let meta = file
                .metadata()
                .map_err(|e| EngineError::Ipc(format!("stat telemetry file: {e}")))?;
            if (meta.len() as usize) < len {
                file.set_len(len as u64)
                    .map_err(|e| EngineError::Ipc(format!("resize telemetry file: {e}")))?;
            }
            // SAFETY: `file` is open read-write and has length >= `len`.
            let ptr = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    file.as_raw_fd(),
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(EngineError::Ipc(format!(
                    "mmap({}) failed: {}",
                    path.display(),
                    std::io::Error::last_os_error()
                )));
            }
            Ok(Self {
                ptr: ptr.cast::<u8>(),
                len,
                backing: ShmBacking::File(path.to_path_buf()),
                writable: true,
            })
        }

        pub(super) fn open_file_readonly(path: &Path) -> Result<Self, EngineError> {
            let len = telemetry_shm_byte_len();
            let file = OpenOptions::new()
                .read(true)
                .open(path)
                .map_err(|e| EngineError::Ipc(format!("open telemetry file read-only: {e}")))?;
            let meta = file
                .metadata()
                .map_err(|e| EngineError::Ipc(format!("stat telemetry file: {e}")))?;
            if (meta.len() as usize) < len {
                return Err(EngineError::Ipc(format!(
                    "telemetry file {} is smaller than expected ({len} bytes)",
                    path.display()
                )));
            }
            // SAFETY: `file` is open read-only and has length >= `len`.
            let ptr = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    file.as_raw_fd(),
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(EngineError::Ipc(format!(
                    "mmap({}, PROT_READ) failed: {}",
                    path.display(),
                    std::io::Error::last_os_error()
                )));
            }
            Ok(Self {
                ptr: ptr.cast::<u8>(),
                len,
                backing: ShmBacking::File(path.to_path_buf()),
                writable: false,
            })
        }

        pub(super) fn reopen_readonly(&self) -> Result<Self, EngineError> {
            match &self.backing {
                ShmBacking::Posix(name) => Self::open_posix_readonly(name),
                ShmBacking::File(path) => Self::open_file_readonly(path),
            }
        }

        pub(super) fn header(&self) -> &TelemetryShmHeader {
            // SAFETY: Mapping is always at least `telemetry_shm_byte_len()` bytes.
            unsafe { &*(self.ptr.cast::<TelemetryShmHeader>()) }
        }

        pub(super) fn is_header_valid(&self) -> bool {
            let hdr = self.header();
            hdr.magic == TELEMETRY_SHM_MAGIC
                && hdr.version == TELEMETRY_SHM_VERSION
                && hdr.capacity == TELEMETRY_SHM_CAPACITY as u32
        }

        pub(super) fn name_string(&self) -> String {
            match &self.backing {
                ShmBacking::Posix(name) => name.clone(),
                ShmBacking::File(path) => format!("file:{}", path.display()),
            }
        }

        pub(super) fn create_named(name: &str) -> Result<Self, EngineError> {
            Self::create_posix(name)
        }

        pub(super) fn open_named_readonly(name: &str) -> Result<Self, EngineError> {
            Self::open_posix_readonly(name)
        }

        /// Removes the backing object (POSIX name or file).
        pub(super) fn unlink_backing(&self) {
            match &self.backing {
                ShmBacking::Posix(name) => unlink_telemetry_shm(name),
                ShmBacking::File(path) => {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }

    /// Removes a POSIX shared-memory object by name (best-effort cleanup).
    pub fn unlink_telemetry_shm(name: &str) {
        if let Ok(c_name) = CString::new(name) {
            // SAFETY: Valid NUL-terminated string.
            unsafe {
                let _ = libc::shm_unlink(c_name.as_ptr());
            }
        }
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
pub use unix::unlink_telemetry_shm;

#[cfg(all(windows, not(target_arch = "wasm32")))]
mod windows {
    use std::fs::OpenOptions;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};

    use super::{
        TELEMETRY_SHM_CAPACITY, TELEMETRY_SHM_MAGIC, TELEMETRY_SHM_VERSION, TelemetryShmHeader,
        telemetry_shm_byte_len,
    };
    use crate::engine::EngineError;
    use crate::win32::{
        CloseHandle, CreateFileMappingW, FILE_MAP_ALL_ACCESS, FILE_MAP_READ, HANDLE,
        INVALID_HANDLE_VALUE, MapViewOfFile, OpenFileMappingW, OwnedSecurityAttributes,
        PAGE_READONLY, PAGE_READWRITE, UnmapViewOfFile, to_wide,
    };

    #[derive(Debug, Clone)]
    enum Backing {
        Named(String),
        File(PathBuf),
    }

    /// A mapped view of the telemetry ring: a named `Local\` mapping with a
    /// current-user-only DACL, or a file-backed mapping (root ADR 0226 section 7).
    pub(super) struct MappingRegion {
        pub(super) ptr: *mut u8,
        mapping: HANDLE,
        backing: Backing,
        pub(super) writable: bool,
    }

    // SAFETY: Writer has unique ownership (`&mut self`) and reader performs only
    // atomic/volatile reads through a read-only view.
    unsafe impl Send for MappingRegion {}

    impl Drop for MappingRegion {
        fn drop(&mut self) {
            // SAFETY: `ptr` and `mapping` come from successful `MapViewOfFile` /
            // `CreateFileMappingW` / `OpenFileMappingW` calls.
            unsafe {
                if !self.ptr.is_null() {
                    let _ = UnmapViewOfFile(self.ptr.cast());
                }
                if !self.mapping.is_null() {
                    let _ = CloseHandle(self.mapping);
                }
            }
        }
    }

    fn map_view(mapping: HANDLE, access: u32, what: &str) -> Result<*mut u8, EngineError> {
        // SAFETY: `mapping` is a valid section handle of at least the ring size.
        let view = unsafe { MapViewOfFile(mapping, access, 0, 0, telemetry_shm_byte_len()) };
        if view.is_null() {
            let err = std::io::Error::last_os_error();
            // SAFETY: `mapping` is owned here and not used after closing.
            unsafe {
                let _ = CloseHandle(mapping);
            }
            return Err(EngineError::Ipc(format!(
                "MapViewOfFile({what}) failed: {err}"
            )));
        }
        Ok(view.cast())
    }

    fn section_size() -> (u32, u32) {
        let len = telemetry_shm_byte_len() as u64;
        ((len >> 32) as u32, len as u32)
    }

    impl MappingRegion {
        pub(super) fn create_named(name: &str) -> Result<Self, EngineError> {
            if name.is_empty() || name.contains('\0') {
                return Err(EngineError::Ipc(format!(
                    "invalid telemetry mapping name: {name}"
                )));
            }
            let sa = OwnedSecurityAttributes::current_user_only()
                .map_err(|e| EngineError::Ipc(format!("telemetry mapping DACL: {e}")))?;
            let wide = to_wide(name);
            let (high, low) = section_size();
            // SAFETY: `wide` is NUL-terminated UTF-16 and `sa` outlives the call.
            let mapping = unsafe {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    sa.as_ptr(),
                    PAGE_READWRITE,
                    high,
                    low,
                    wide.as_ptr(),
                )
            };
            if mapping.is_null() {
                return Err(EngineError::Ipc(format!(
                    "CreateFileMappingW({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let ptr = map_view(mapping, FILE_MAP_ALL_ACCESS, name)?;
            Ok(Self {
                ptr,
                mapping,
                backing: Backing::Named(name.to_string()),
                writable: true,
            })
        }

        pub(super) fn open_named_readonly(name: &str) -> Result<Self, EngineError> {
            let wide = to_wide(name);
            // SAFETY: `wide` is NUL-terminated UTF-16.
            let mapping = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr()) };
            if mapping.is_null() {
                return Err(EngineError::Ipc(format!(
                    "OpenFileMappingW({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let ptr = map_view(mapping, FILE_MAP_READ, name)?;
            Ok(Self {
                ptr,
                mapping,
                backing: Backing::Named(name.to_string()),
                writable: false,
            })
        }

        fn map_file(path: &Path, writable: bool) -> Result<Self, EngineError> {
            if writable && let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| EngineError::Ipc(format!("create telemetry dir: {e}")))?;
            }
            let len = telemetry_shm_byte_len() as u64;
            let file = OpenOptions::new()
                .read(true)
                .write(writable)
                .create(writable)
                .truncate(false)
                .open(path)
                .map_err(|e| EngineError::Ipc(format!("open telemetry file: {e}")))?;
            let size = file
                .metadata()
                .map_err(|e| EngineError::Ipc(format!("stat telemetry file: {e}")))?
                .len();
            if size < len {
                if !writable {
                    return Err(EngineError::Ipc(format!(
                        "telemetry file {} is smaller than expected ({len} bytes)",
                        path.display()
                    )));
                }
                file.set_len(len)
                    .map_err(|e| EngineError::Ipc(format!("resize telemetry file: {e}")))?;
            }
            let (high, low) = section_size();
            let (protect, access) = if writable {
                (PAGE_READWRITE, FILE_MAP_ALL_ACCESS)
            } else {
                (PAGE_READONLY, FILE_MAP_READ)
            };
            // SAFETY: `file` stays open for the call; the section keeps its own reference.
            let mapping = unsafe {
                CreateFileMappingW(
                    file.as_raw_handle().cast(),
                    core::ptr::null(),
                    protect,
                    high,
                    low,
                    core::ptr::null(),
                )
            };
            if mapping.is_null() {
                return Err(EngineError::Ipc(format!(
                    "CreateFileMappingW({}) failed: {}",
                    path.display(),
                    std::io::Error::last_os_error()
                )));
            }
            let ptr = map_view(mapping, access, &path.display().to_string())?;
            Ok(Self {
                ptr,
                mapping,
                backing: Backing::File(path.to_path_buf()),
                writable,
            })
        }

        pub(super) fn create_file(path: &Path) -> Result<Self, EngineError> {
            Self::map_file(path, true)
        }

        pub(super) fn open_file_readonly(path: &Path) -> Result<Self, EngineError> {
            Self::map_file(path, false)
        }

        pub(super) fn reopen_readonly(&self) -> Result<Self, EngineError> {
            match &self.backing {
                Backing::Named(name) => Self::open_named_readonly(name),
                Backing::File(path) => Self::open_file_readonly(path),
            }
        }

        pub(super) fn header(&self) -> &TelemetryShmHeader {
            // SAFETY: The view always spans `telemetry_shm_byte_len()` bytes.
            unsafe { &*(self.ptr.cast::<TelemetryShmHeader>()) }
        }

        pub(super) fn is_header_valid(&self) -> bool {
            let hdr = self.header();
            hdr.magic == TELEMETRY_SHM_MAGIC
                && hdr.version == TELEMETRY_SHM_VERSION
                && hdr.capacity == TELEMETRY_SHM_CAPACITY as u32
        }

        pub(super) fn name_string(&self) -> String {
            match &self.backing {
                Backing::Named(name) => name.clone(),
                Backing::File(path) => format!("file:{}", path.display()),
            }
        }

        /// Named mappings vanish with their last handle; files are removed best-effort.
        pub(super) fn unlink_backing(&self) {
            if let Backing::File(path) = &self.backing {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

#[cfg(all(any(unix, windows), not(target_arch = "wasm32")))]
mod handles {
    use std::path::Path;
    use std::sync::atomic::Ordering;

    #[cfg(unix)]
    use super::unix::MmapRegion as Region;
    #[cfg(windows)]
    use super::windows::MappingRegion as Region;
    use super::{
        TELEMETRY_SHM_CAPACITY, init_header_and_slots, read_slot_seqlock, write_bucket_at,
    };
    use crate::engine::EngineError;
    use crate::telemetry::WaveformBucket;

    /// Single-writer handle to a `TelemetryShmRing` owned by the resident daemon.
    pub struct TelemetryShmWriter {
        region: Region,
        epoch: u64,
        unlink_on_drop: bool,
    }

    impl TelemetryShmWriter {
        /// Creates or opens the named segment (Unix: POSIX SHM with `0o600`;
        /// Windows: a `Local\` file mapping with a current-user-only DACL) and
        /// starts a new epoch.
        pub fn create_or_open(name: &str) -> Result<Self, EngineError> {
            let region = Region::create_named(name)?;
            // SAFETY: `region` is writable and exclusively initialized here.
            let epoch = unsafe { init_header_and_slots(region.ptr, std::process::id()) };
            Ok(Self {
                region,
                epoch,
                unlink_on_drop: false,
            })
        }

        /// Creates or opens a file-backed telemetry ring (`0o600` on Unix), primarily for isolated tests.
        pub fn create_file(path: &Path) -> Result<Self, EngineError> {
            let region = Region::create_file(path)?;
            // SAFETY: `region` is writable and exclusively initialized here.
            let epoch = unsafe { init_header_and_slots(region.ptr, std::process::id()) };
            Ok(Self {
                region,
                epoch,
                unlink_on_drop: false,
            })
        }

        /// Creates or opens either a named segment or a `file:<path>` backing.
        pub fn create_from_spec(spec: &str) -> Result<Self, EngineError> {
            if let Some(path) = spec.strip_prefix("file:") {
                Self::create_file(Path::new(path))
            } else {
                Self::create_or_open(spec)
            }
        }

        /// Enables unlinking the backing object when dropped (tests).
        #[must_use]
        pub fn with_unlink_on_drop(mut self, unlink: bool) -> Self {
            self.unlink_on_drop = unlink;
            self
        }

        /// Returns the segment identifier advertised in `IpcResponse::Hello`.
        #[must_use]
        pub fn shm_name(&self) -> String {
            self.region.name_string()
        }

        /// Returns the current writer epoch.
        #[must_use]
        pub const fn epoch(&self) -> u64 {
            self.epoch
        }

        /// Returns the next sequence number (`write_seq`).
        #[must_use]
        pub fn write_seq(&self) -> u64 {
            self.region.header().write_seq.load(Ordering::Acquire)
        }

        /// Updates the daemon CPU usage telemetry field.
        pub fn set_cpu_usage_pct(&mut self, pct: f32) {
            self.region
                .header()
                .cpu_usage_pct_bits
                .store(pct.to_bits(), Ordering::Release);
        }

        /// Simulates a daemon restart on the same mapping by bumping `epoch`,
        /// resetting `write_seq` to `0`, and updating `engine_pid`.
        pub fn restart_epoch(&mut self, new_pid: u32) -> u64 {
            // SAFETY: Unique `&mut self` writer access.
            self.epoch = unsafe { init_header_and_slots(self.region.ptr, new_pid) };
            self.epoch
        }

        /// Writes one [`WaveformBucket`] into the ring and returns its assigned `seq`.
        pub fn push(&mut self, bucket: WaveformBucket) -> u64 {
            debug_assert!(self.region.writable);
            // SAFETY: Unique `&mut self` writer access to initialized writable mapping.
            unsafe { write_bucket_at(self.region.ptr, bucket) }
        }
    }

    impl Drop for TelemetryShmWriter {
        fn drop(&mut self) {
            if self.unlink_on_drop {
                self.region.unlink_backing();
            }
        }
    }

    /// Independent read-only consumer attached to a `TelemetryShmRing`.
    pub struct TelemetryShmReader {
        region: Region,
        last_epoch: u64,
        last_pid: u32,
        last_seq: u64,
    }

    impl TelemetryShmReader {
        /// Opens an existing named segment read-only.
        pub fn open(name: &str) -> Result<Self, EngineError> {
            let region = Region::open_named_readonly(name)?;
            Self::from_region(region)
        }

        /// Opens an existing file-backed telemetry ring read-only.
        pub fn open_file(path: &Path) -> Result<Self, EngineError> {
            let region = Region::open_file_readonly(path)?;
            Self::from_region(region)
        }

        /// Opens either a named segment or a `file:<path>` backing read-only.
        pub fn open_from_spec(spec: &str) -> Result<Self, EngineError> {
            if let Some(path) = spec.strip_prefix("file:") {
                Self::open_file(Path::new(path))
            } else {
                Self::open(spec)
            }
        }

        fn from_region(region: Region) -> Result<Self, EngineError> {
            if !region.is_header_valid() {
                return Err(EngineError::Ipc(
                    "telemetry shm header magic/version/capacity mismatch".to_string(),
                ));
            }
            let hdr = region.header();
            let last_epoch = hdr.epoch.load(Ordering::Acquire);
            let last_pid = hdr.engine_pid.load(Ordering::Acquire);
            Ok(Self {
                region,
                last_epoch,
                last_pid,
                last_seq: 0,
            })
        }

        /// Returns the reader's current cursor sequence number.
        #[must_use]
        pub const fn last_seq(&self) -> u64 {
            self.last_seq
        }

        /// Returns the last observed daemon epoch.
        #[must_use]
        pub const fn last_epoch(&self) -> u64 {
            self.last_epoch
        }

        /// Returns the daemon CPU usage percentage, if available.
        #[must_use]
        pub fn cpu_usage_pct(&self) -> Option<f32> {
            let bits = self
                .region
                .header()
                .cpu_usage_pct_bits
                .load(Ordering::Acquire);
            let val = f32::from_bits(bits);
            val.is_finite().then_some(val)
        }

        /// Drains all unread [`WaveformBucket`]s into `f`, handling writer restart
        /// (`epoch` / `engine_pid` changes) and ring overflow safely without panicking.
        pub fn drain_into(&mut self, mut f: impl FnMut(WaveformBucket)) -> usize {
            let (cur_epoch, cur_pid) = {
                let hdr = self.region.header();
                (
                    hdr.epoch.load(Ordering::Acquire),
                    hdr.engine_pid.load(Ordering::Acquire),
                )
            };

            if cur_epoch != self.last_epoch
                || (cur_pid != 0 && self.last_pid != 0 && cur_pid != self.last_pid)
            {
                if let Ok(reopened) = self.region.reopen_readonly()
                    && reopened.is_header_valid()
                {
                    self.region = reopened;
                }
                let hdr = self.region.header();
                self.last_epoch = hdr.epoch.load(Ordering::Acquire);
                self.last_pid = hdr.engine_pid.load(Ordering::Acquire);
                self.last_seq = 0;
            }

            let write_seq = self.region.header().write_seq.load(Ordering::Acquire);
            if write_seq <= self.last_seq {
                return 0;
            }

            let cap = TELEMETRY_SHM_CAPACITY as u64;
            let mut seq = if write_seq.saturating_sub(self.last_seq) > cap {
                write_seq - cap
            } else {
                self.last_seq
            };

            let mut count = 0usize;
            while seq < write_seq {
                // SAFETY: `region.ptr` is a valid read-only mapping of `telemetry_shm_byte_len()`.
                if let Some(bucket) = unsafe { read_slot_seqlock(self.region.ptr, seq) } {
                    f(bucket);
                    count += 1;
                }
                seq += 1;
                // Re-check write_seq in case writer lapped us mid-drain.
                let latest = self.region.header().write_seq.load(Ordering::Acquire);
                if latest.saturating_sub(seq) > cap {
                    seq = latest - cap;
                }
            }
            self.last_seq = seq;
            count
        }
    }
}

#[cfg(all(any(unix, windows), not(target_arch = "wasm32")))]
pub use handles::{TelemetryShmReader, TelemetryShmWriter};
