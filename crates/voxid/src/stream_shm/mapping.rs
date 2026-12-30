//! Native mapping and fixed layout. Mapping creation and destruction stay off the audio thread.

use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{FACE_FRAMES, MAX_STREAMS, STREAM_SHM_MAGIC, STREAM_SHM_VERSION, Stream, StreamHeader};

static NEXT_NONCE: AtomicU64 = AtomicU64::new(0);
pub const INPUT_ID_BYTES: usize = 256;

#[repr(C)]
struct RegionMeta {
    magic: u32,
    version: u32,
    byte_len: u64,
    epoch: u64,
    stream_count: u32,
    face_frames: u32,
}

#[repr(C)]
struct StreamStorage {
    header: StreamHeader,
    frames: [[AtomicU64; FACE_FRAMES]; 2],
}

#[repr(C)]
struct InputIdEntry {
    generation: AtomicU64,
    len: AtomicU16,
    /// [`StreamKind`] as a number, or 0 when the entry is empty.
    kind: AtomicU8,
    bytes: [AtomicU8; INPUT_ID_BYTES],
}

/// What a stream carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StreamKind {
    BgmDeck,
    FoleyLoops,
    SeQueue,
}

impl StreamKind {
    const ALL: [Self; 3] = [Self::BgmDeck, Self::FoleyLoops, Self::SeQueue];

    fn to_number(kind: Option<Self>) -> u8 {
        let index = Self::ALL.iter().position(|known| Some(*known) == kind);
        index.map_or(0, |index| index as u8 + 1)
    }

    fn from_number(number: u8) -> Option<Self> {
        Self::ALL.get(usize::from(number).checked_sub(1)?).copied()
    }
}

/// What the daemon tells the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckTable {
    /// ID of the mixer input and its kind for each stream.
    pub streams: [Option<(String, StreamKind)>; MAX_STREAMS],
    /// Configuration profile in use (root ADR 0262).
    pub active_profile: Option<String>,
    /// Length of an output block, by which the daemon may read at once.
    pub block_frames: u32,
    pub sample_rate_hz: u32,
}

#[repr(C)]
struct RegionLayout {
    meta: RegionMeta,
    table_generation: AtomicU64,
    input_ids: [InputIdEntry; MAX_STREAMS],
    active_profile: InputIdEntry,
    block_frames: AtomicU32,
    sample_rate_hz: AtomicU32,
    streams: [StreamStorage; MAX_STREAMS],
}

const REGION_LEN: usize = std::mem::size_of::<RegionLayout>();

/// One mapping for all deck inputs. It owns the mapping handle, never a frame copy.
pub struct StreamRegion {
    map: native::RegionMap,
    epoch: u64,
}

impl StreamRegion {
    /// Create a new per-daemon mapping. A failed page lock is reported by `locked_bytes`.
    pub fn create() -> io::Result<Self> {
        let fallback_dir = std::env::temp_dir();
        for _ in 0..16 {
            let epoch = new_epoch();
            match Self::create_epoch(epoch, &fallback_dir) {
                Ok(region) => return Ok(region),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "unique stream mapping name unavailable",
        ))
    }

    /// Create under the daemon's RuntimeLock. The fixed marker records the new epoch
    /// before the mapping exists, so a crash leaves enough information to unlink it.
    pub fn create_for_daemon(runtime_dir: &Path) -> io::Result<Self> {
        let marker_path = runtime_dir.join("stream-shm-epoch");
        let previous = match std::fs::symlink_metadata(&marker_path) {
            Ok(metadata) if metadata.file_type().is_file() && metadata.len() == 17 => {
                Some(std::fs::read_to_string(&marker_path)?)
            }
            Ok(_) => None,
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        if let Some(previous) = previous
            && previous.len() == 17
            && previous.ends_with('\n')
            && let Ok(epoch) = u64::from_str_radix(previous.trim_end(), 16)
        {
            native::cleanup_stale(epoch, runtime_dir)?;
        }
        for _ in 0..16 {
            let epoch = new_epoch();
            let temp_path = runtime_dir.join(format!(
                "stream-shm-epoch-{}-{epoch:016x}.tmp",
                std::process::id()
            ));
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut temp = options.open(&temp_path)?;
            let write_result = temp
                .write_all(format!("{epoch:016x}\n").as_bytes())
                .and_then(|()| temp.sync_all());
            drop(temp);
            if let Err(err) = write_result {
                let _ = std::fs::remove_file(&temp_path);
                return Err(err);
            }
            if let Err(err) = std::fs::rename(&temp_path, &marker_path) {
                let _ = std::fs::remove_file(&temp_path);
                return Err(err);
            }
            match Self::create_epoch(epoch, runtime_dir) {
                Ok(region) => return Ok(region),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "unique daemon stream mapping name unavailable",
        ))
    }

    fn create_epoch(epoch: u64, fallback_dir: &Path) -> io::Result<Self> {
        let name = native::name(epoch);
        let map = native::RegionMap::create(&name, REGION_LEN, fallback_dir)?;
        // SAFETY: This process exclusively created a zeroed mapping of REGION_LEN.
        let layout = unsafe { &mut *map.ptr.cast::<RegionLayout>() };
        layout.meta = RegionMeta {
            magic: STREAM_SHM_MAGIC,
            version: STREAM_SHM_VERSION,
            byte_len: REGION_LEN as u64,
            epoch,
            stream_count: MAX_STREAMS as u32,
            face_frames: FACE_FRAMES as u32,
        };
        for stream in &layout.streams {
            stream.header.idle.store(true, Ordering::Relaxed);
        }
        // The metadata and control words are initialized before publishing the name.
        let map = map.with_lock();
        Ok(Self { map, epoch })
    }

    /// Attach to a mapping advertised by Hello, rejecting a stale daemon epoch.
    pub fn open(name: &str, expected_epoch: u64) -> io::Result<Self> {
        let map = native::RegionMap::open(name, REGION_LEN)?;
        // SAFETY: Native open mapped at least REGION_LEN bytes, and metadata is immutable after creation.
        let meta = unsafe { &(*map.ptr.cast::<RegionLayout>()).meta };
        if meta.magic != STREAM_SHM_MAGIC
            || meta.version != STREAM_SHM_VERSION
            || meta.byte_len != REGION_LEN as u64
            || meta.stream_count != MAX_STREAMS as u32
            || meta.face_frames != FACE_FRAMES as u32
            || meta.epoch != expected_epoch
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "stream mapping header or epoch mismatch",
            ));
        }
        Ok(Self {
            map,
            epoch: expected_epoch,
        })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.map.name
    }

    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    #[must_use]
    pub fn locked_bytes(&self) -> usize {
        self.map.locked_bytes
    }

    #[must_use]
    pub const fn byte_len(&self) -> usize {
        REGION_LEN
    }

    #[must_use]
    pub fn stream(&self, index: usize) -> Option<Stream<'_>> {
        if index >= MAX_STREAMS {
            return None;
        }
        // SAFETY: The mapping is validated/initialized and outlives the returned view.
        let storage = unsafe { &(*self.map.ptr.cast::<RegionLayout>()).streams[index] };
        Some(Stream {
            header: &storage.header,
            frames: &storage.frames,
        })
    }

    /// Publish one fixed-capacity input ID. This is a control-thread operation.
    pub fn set_input_id(&self, index: usize, id: &str) -> io::Result<()> {
        if index >= MAX_STREAMS || id.len() > INPUT_ID_BYTES {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let entry = &self.layout().input_ids[index];
        let table_generation = self.begin_table_update()?;
        let slot_generation = entry.generation.load(Ordering::SeqCst);
        let result = if slot_generation & 1 != 0 || slot_generation > u64::MAX - 2 {
            Err(io::Error::from(io::ErrorKind::WouldBlock))
        } else {
            Self::write_input_id(entry, slot_generation, id, None);
            Ok(())
        };
        self.end_table_update(table_generation);
        result
    }

    /// Replaces everything as one table generation. Validation finishes before the first shared byte
    /// changes.
    pub fn replace_table(&self, table: &DeckTable) -> io::Result<()> {
        let layout = self.layout();
        let owners = table.streams.iter().map(|owner| {
            let owner = owner.as_ref();
            (
                owner.map_or("", |(id, _)| id.as_str()),
                owner.map(|(_, kind)| *kind),
            )
        });
        let profile = table.active_profile.as_deref().unwrap_or("");
        let entries: Vec<_> = layout
            .input_ids
            .iter()
            .zip(owners)
            .chain([(&layout.active_profile, (profile, None))])
            .collect();
        if entries.iter().any(|(_, (id, _))| id.len() > INPUT_ID_BYTES) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let table_generation = self.begin_table_update()?;
        let generations: Vec<u64> = entries
            .iter()
            .map(|(entry, _)| entry.generation.load(Ordering::SeqCst))
            .collect();
        if generations.iter().any(|g| g & 1 != 0 || *g > u64::MAX - 2) {
            self.end_table_update(table_generation);
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        for ((entry, (id, kind)), generation) in entries.into_iter().zip(generations) {
            Self::write_input_id(entry, generation, id, kind);
        }
        layout
            .block_frames
            .store(table.block_frames, Ordering::SeqCst);
        layout
            .sample_rate_hz
            .store(table.sample_rate_hz, Ordering::SeqCst);
        self.end_table_update(table_generation);
        Ok(())
    }

    /// Changes whenever the table does.
    #[must_use]
    pub fn table_generation(&self) -> u64 {
        self.layout().table_generation.load(Ordering::SeqCst)
    }

    /// Reads the table with its generation. `None` while the daemon keeps changing it.
    #[must_use]
    pub fn table(&self) -> Option<(u64, DeckTable)> {
        let layout = self.layout();
        for _ in 0..32 {
            let before = self.table_generation();
            if before & 1 != 0 {
                continue;
            }
            let read = || {
                let mut streams = std::array::from_fn(|_| None);
                for (stream, entry) in streams.iter_mut().zip(&layout.input_ids) {
                    let (id, kind) = Self::read_entry(entry)?;
                    *stream = kind.map(|kind| (id, kind));
                }
                let (profile, _) = Self::read_entry(&layout.active_profile)?;
                Some(DeckTable {
                    streams,
                    active_profile: (!profile.is_empty()).then_some(profile),
                    block_frames: layout.block_frames.load(Ordering::SeqCst),
                    sample_rate_hz: layout.sample_rate_hz.load(Ordering::SeqCst),
                })
            };
            let table = read();
            if self.table_generation() == before
                && let Some(table) = table
            {
                return Some((before, table));
            }
        }
        None
    }

    /// Read the entire table between two matching even generations.
    #[must_use]
    pub fn input_ids_snapshot(&self) -> Option<Vec<String>> {
        let generation = &self.layout().table_generation;
        for _ in 0..32 {
            let before = generation.load(Ordering::SeqCst);
            if before & 1 != 0 {
                continue;
            }
            let ids = (0..MAX_STREAMS)
                .map(|i| self.input_id(i))
                .collect::<Option<Vec<_>>>();
            let after = generation.load(Ordering::SeqCst);
            if before == after
                && let Some(ids) = ids
            {
                return Some(ids);
            }
        }
        None
    }

    fn begin_table_update(&self) -> io::Result<u64> {
        let generation = &self.layout().table_generation;
        for _ in 0..10_000 {
            let old = generation.load(Ordering::SeqCst);
            if old & 1 != 0 {
                continue;
            }
            if old > u64::MAX - 2 {
                return Err(io::Error::from(io::ErrorKind::Other));
            }
            if generation
                .compare_exchange_weak(old, old + 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                return Ok(old);
            }
        }
        Err(io::Error::from(io::ErrorKind::WouldBlock))
    }

    fn end_table_update(&self, previous: u64) {
        self.layout()
            .table_generation
            .store(previous + 2, Ordering::SeqCst);
    }

    fn write_input_id(entry: &InputIdEntry, generation: u64, id: &str, kind: Option<StreamKind>) {
        entry.generation.store(generation + 1, Ordering::SeqCst);
        for (slot, byte) in entry
            .bytes
            .iter()
            .zip(id.bytes().chain(std::iter::repeat(0)))
        {
            slot.store(byte, Ordering::SeqCst);
        }
        entry.len.store(id.len() as u16, Ordering::SeqCst);
        entry
            .kind
            .store(StreamKind::to_number(kind), Ordering::SeqCst);
        entry.generation.store(generation + 2, Ordering::SeqCst);
    }

    /// Read a stable ID, retrying if a control thread is updating the entry.
    #[must_use]
    pub fn input_id(&self, index: usize) -> Option<String> {
        let entry = self.layout().input_ids.get(index)?;
        Self::read_entry(entry).map(|(id, _)| id)
    }

    fn read_entry(entry: &InputIdEntry) -> Option<(String, Option<StreamKind>)> {
        for _ in 0..32 {
            let before = entry.generation.load(Ordering::SeqCst);
            if before & 1 != 0 {
                continue;
            }
            let len = usize::from(entry.len.load(Ordering::SeqCst));
            if len > INPUT_ID_BYTES {
                return None;
            }
            let bytes: Vec<u8> = entry.bytes[..len]
                .iter()
                .map(|byte| byte.load(Ordering::SeqCst))
                .collect();
            let kind = StreamKind::from_number(entry.kind.load(Ordering::SeqCst));
            let after = entry.generation.load(Ordering::SeqCst);
            if before == after {
                return String::from_utf8(bytes).ok().map(|id| (id, kind));
            }
        }
        None
    }

    fn layout(&self) -> &RegionLayout {
        // SAFETY: All construction paths create or validate this exact layout.
        unsafe { &*self.map.ptr.cast::<RegionLayout>() }
    }
}

fn new_epoch() -> u64 {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let seq = NEXT_NONCE.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    time ^ (u64::from(std::process::id()) << 32) ^ seq
}

#[cfg(unix)]
mod native {
    use std::ffi::CString;
    use std::fs::OpenOptions;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::ptr;

    pub(super) struct RegionMap {
        pub ptr: *mut u8,
        len: usize,
        pub name: String,
        pub locked_bytes: usize,
        owner: bool,
    }

    // SAFETY: All mutable shared data are atomics; immutable metadata is published once.
    unsafe impl Send for RegionMap {}
    unsafe impl Sync for RegionMap {}

    pub(super) fn name(epoch: u64) -> String {
        // 30 bytes at most, including the slash; macOS limits shm_open names to 31.
        let uid = unsafe { libc::geteuid() };
        format!("/vxs-{uid:08x}-{epoch:016x}")
    }

    fn fallback_path(epoch: u64, dir: &Path) -> PathBuf {
        dir.join(name(epoch).trim_start_matches('/'))
    }

    pub(super) fn cleanup_stale(epoch: u64, dir: &Path) -> io::Result<()> {
        if let Ok(c_name) = CString::new(name(epoch)) {
            let removed = unsafe { libc::shm_unlink(c_name.as_ptr()) };
            if removed != 0 {
                let err = io::Error::last_os_error();
                // macOS sandboxes can reject all POSIX SHM calls; those runs use the file fallback.
                if err.raw_os_error() != Some(libc::ENOENT)
                    && !(cfg!(target_os = "macos") && err.raw_os_error() == Some(libc::EPERM))
                {
                    return Err(err);
                }
            }
        }
        match std::fs::remove_file(fallback_path(epoch, dir)) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    impl RegionMap {
        pub fn create(name: &str, len: usize, fallback_dir: &Path) -> io::Result<Self> {
            let c_name =
                CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            // SAFETY: CString is NUL terminated; O_EXCL guarantees exclusive initialization.
            let fd = unsafe {
                libc::shm_open(
                    c_name.as_ptr(),
                    libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                    0o600,
                )
            };
            if fd >= 0 {
                let resize = unsafe { libc::ftruncate(fd, len as libc::off_t) };
                let err = io::Error::last_os_error();
                if resize != 0 {
                    unsafe {
                        libc::close(fd);
                        libc::shm_unlink(c_name.as_ptr());
                    }
                    return Err(err);
                }
                let result = Self::map_fd(fd, name.to_string(), len, true);
                unsafe {
                    libc::close(fd);
                }
                if result.is_err() {
                    unsafe {
                        libc::shm_unlink(c_name.as_ptr());
                    }
                }
                return result;
            }
            let err = io::Error::last_os_error();
            // Sandboxed macOS and Linux without usable POSIX SHM use a private file.
            if err.kind() != io::ErrorKind::AlreadyExists {
                return Self::create_file(name, len, fallback_dir);
            }
            Err(err)
        }

        fn create_file(name: &str, len: usize, fallback_dir: &Path) -> io::Result<Self> {
            let path = fallback_dir.join(name.trim_start_matches('/'));
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            if let Err(err) = file.set_len(len as u64) {
                let _ = std::fs::remove_file(&path);
                return Err(err);
            }
            let spec = format!("file:{}", path.display());
            let result = Self::map_fd(file.as_raw_fd(), spec, len, true);
            if result.is_err() {
                let _ = std::fs::remove_file(path);
            }
            result
        }

        pub fn open(name: &str, len: usize) -> io::Result<Self> {
            if let Some(path) = name.strip_prefix("file:") {
                let file = OpenOptions::new().read(true).write(true).open(path)?;
                if file.metadata()?.len() < len as u64 {
                    return Err(io::Error::from(io::ErrorKind::InvalidData));
                }
                return Self::map_fd(file.as_raw_fd(), name.to_string(), len, false);
            }
            let c_name =
                CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
            let good =
                unsafe { libc::fstat(fd, &mut stat) == 0 && stat.st_size >= len as libc::off_t };
            let result = if good {
                Self::map_fd(fd, name.to_string(), len, false)
            } else {
                Err(io::Error::from(io::ErrorKind::InvalidData))
            };
            unsafe {
                libc::close(fd);
            }
            result
        }

        fn map_fd(fd: libc::c_int, name: String, len: usize, owner: bool) -> io::Result<Self> {
            let ptr = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                ptr: ptr.cast(),
                len,
                name,
                locked_bytes: 0,
                owner,
            })
        }

        pub fn with_lock(mut self) -> Self {
            // Page-aligned prefix search. Failed candidate ranges are explicitly unlocked.
            if unsafe { libc::mlock(self.ptr.cast(), self.len) } == 0 {
                self.locked_bytes = self.len;
                return self;
            }
            unsafe {
                libc::munlock(self.ptr.cast(), self.len);
            }
            const CHUNK: usize = 64 * 1024;
            let mut locked = 0;
            let mut upper = self.len / CHUNK + 1;
            while upper > locked + 1 {
                let mid = locked + (upper - locked) / 2;
                let start = locked * CHUNK;
                let extra = (mid - locked) * CHUNK;
                let addr = unsafe { self.ptr.add(start) };
                if unsafe { libc::mlock(addr.cast(), extra) } == 0 {
                    locked = mid;
                } else {
                    unsafe {
                        libc::munlock(addr.cast(), extra);
                    }
                    upper = mid;
                }
            }
            self.locked_bytes = locked * CHUNK;
            self
        }
    }

    impl Drop for RegionMap {
        fn drop(&mut self) {
            if self.locked_bytes != 0 {
                unsafe {
                    libc::munlock(self.ptr.cast(), self.len);
                }
            }
            unsafe {
                libc::munmap(self.ptr.cast(), self.len);
            }
            if self.owner {
                if let Some(path) = self.name.strip_prefix("file:") {
                    let _ = std::fs::remove_file(path);
                } else if let Ok(c_name) = CString::new(self.name.as_str()) {
                    unsafe {
                        libc::shm_unlink(c_name.as_ptr());
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod native {
    use crate::win32::{
        CloseHandle, CreateFileMappingW, CreateFileW, ERROR_ALREADY_EXISTS, FILE_MAP_ALL_ACCESS,
        GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, MapViewOfFile,
        OpenFileMappingW, OwnedSecurityAttributes, PAGE_READWRITE, UnmapViewOfFile, to_wide,
    };
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::{Path, PathBuf};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualLock(addr: *mut core::ffi::c_void, size: usize) -> i32;
        fn VirtualUnlock(addr: *mut core::ffi::c_void, size: usize) -> i32;
    }

    pub(super) struct RegionMap {
        pub ptr: *mut u8,
        handle: HANDLE,
        len: usize,
        pub name: String,
        pub locked_bytes: usize,
        owner: bool,
    }

    // SAFETY: Shared mutable contents are atomics and mapping handle has stable lifetime.
    unsafe impl Send for RegionMap {}
    unsafe impl Sync for RegionMap {}

    pub(super) fn name(epoch: u64) -> String {
        format!(
            "Local\\voxid-stream-{}-{epoch:016x}",
            crate::engine::ipc::transport::current_user_id()
        )
    }

    fn fallback_path(epoch: u64, dir: &Path) -> PathBuf {
        let name = name(epoch);
        dir.join(name.rsplit('\\').next().unwrap_or("voxid-stream"))
    }

    fn deferred_path(epoch: u64, dir: &Path) -> PathBuf {
        dir.join(format!("stream-shm-stale-{epoch:016x}"))
    }

    fn sharing_error(err: &io::Error) -> bool {
        matches!(err.raw_os_error(), Some(5 | 32 | 1224))
    }

    fn retry_deferred(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(hex) = name
                .to_str()
                .and_then(|s| s.strip_prefix("stream-shm-stale-"))
            else {
                continue;
            };
            if hex.len() != 16 {
                continue;
            }
            let Ok(epoch) = u64::from_str_radix(hex, 16) else {
                continue;
            };
            let marker = deferred_path(epoch, dir);
            if !std::fs::symlink_metadata(&marker).is_ok_and(|m| m.file_type().is_file()) {
                continue;
            }
            match std::fs::remove_file(fallback_path(epoch, dir)) {
                Ok(()) => {
                    let _ = std::fs::remove_file(marker);
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    let _ = std::fs::remove_file(marker);
                }
                Err(_) => {}
            }
        }
    }

    pub(super) fn cleanup_stale(epoch: u64, dir: &Path) -> io::Result<()> {
        retry_deferred(dir);
        match std::fs::remove_file(fallback_path(epoch, dir)) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) if sharing_error(&err) => {
                // The old client still maps the file. Keep a path-free epoch marker for retry.
                let _ = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(deferred_path(epoch, dir));
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    impl RegionMap {
        pub fn create(name: &str, len: usize, fallback_dir: &Path) -> io::Result<Self> {
            let sa = OwnedSecurityAttributes::current_user_only()?;
            let wide = to_wide(name);
            let handle = unsafe {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    sa.as_ptr(),
                    PAGE_READWRITE,
                    (len as u64 >> 32) as u32,
                    len as u32,
                    wide.as_ptr(),
                )
            };
            if handle.is_null() {
                return Self::create_file(name, len, fallback_dir);
            }
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    CloseHandle(handle);
                }
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            Self::map(handle, name.to_string(), len, true)
        }

        fn create_file(name: &str, len: usize, fallback_dir: &Path) -> io::Result<Self> {
            let path = fallback_dir.join(name.rsplit('\\').next().unwrap_or("voxid-stream"));
            let sa = OwnedSecurityAttributes::current_user_only()?;
            let wide = to_wide(&path.to_string_lossy());
            // CREATE_NEW and a current-user-only DACL protect the fallback file.
            let raw = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0x7,
                    sa.as_ptr(),
                    1,
                    0x80,
                    std::ptr::null_mut(),
                )
            };
            if raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let file = unsafe { std::fs::File::from_raw_handle(raw.cast()) };
            if let Err(err) = file.set_len(len as u64) {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return Err(err);
            }
            let spec = format!("file:{}", path.display());
            let handle = unsafe {
                CreateFileMappingW(
                    file.as_raw_handle().cast(),
                    std::ptr::null(),
                    PAGE_READWRITE,
                    (len as u64 >> 32) as u32,
                    len as u32,
                    std::ptr::null(),
                )
            };
            if handle.is_null() {
                let err = io::Error::last_os_error();
                drop(file);
                let _ = std::fs::remove_file(path);
                return Err(err);
            }
            let result = Self::map(handle, spec, len, true);
            drop(file);
            if result.is_err() {
                let _ = std::fs::remove_file(path);
            }
            result
        }

        pub fn open(name: &str, len: usize) -> io::Result<Self> {
            if let Some(path) = name.strip_prefix("file:") {
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(Path::new(path))?;
                if file.metadata()?.len() < len as u64 {
                    return Err(io::Error::from(io::ErrorKind::InvalidData));
                }
                let handle = unsafe {
                    CreateFileMappingW(
                        file.as_raw_handle().cast(),
                        std::ptr::null(),
                        PAGE_READWRITE,
                        (len as u64 >> 32) as u32,
                        len as u32,
                        std::ptr::null(),
                    )
                };
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                return Self::map(handle, name.to_string(), len, false);
            }
            let wide = to_wide(name);
            let handle = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, wide.as_ptr()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Self::map(handle, name.to_string(), len, false)
        }

        fn map(handle: HANDLE, name: String, len: usize, owner: bool) -> io::Result<Self> {
            let ptr = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len) };
            if ptr.is_null() {
                let err = io::Error::last_os_error();
                unsafe {
                    CloseHandle(handle);
                }
                return Err(err);
            }
            Ok(Self {
                ptr: ptr.cast(),
                handle,
                len,
                name,
                locked_bytes: 0,
                owner,
            })
        }

        pub fn with_lock(mut self) -> Self {
            if unsafe { VirtualLock(self.ptr.cast(), self.len) } != 0 {
                self.locked_bytes = self.len;
                return self;
            }
            unsafe {
                VirtualUnlock(self.ptr.cast(), self.len);
            }
            const CHUNK: usize = 64 * 1024;
            let mut locked = 0;
            let mut upper = self.len / CHUNK + 1;
            while upper > locked + 1 {
                let mid = locked + (upper - locked) / 2;
                let start = locked * CHUNK;
                let extra = (mid - locked) * CHUNK;
                let addr = unsafe { self.ptr.add(start) };
                if unsafe { VirtualLock(addr.cast(), extra) } != 0 {
                    locked = mid;
                } else {
                    unsafe {
                        VirtualUnlock(addr.cast(), extra);
                    }
                    upper = mid;
                }
            }
            self.locked_bytes = locked * CHUNK;
            self
        }
    }

    impl Drop for RegionMap {
        fn drop(&mut self) {
            if self.locked_bytes != 0 {
                unsafe {
                    VirtualUnlock(self.ptr.cast(), self.len);
                }
            }
            unsafe {
                UnmapViewOfFile(self.ptr.cast());
                CloseHandle(self.handle);
            }
            if self.owner
                && let Some(path) = self.name.strip_prefix("file:")
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
