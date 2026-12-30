//! Opens the arena when the daemon starts, without moving ring positions that the HAL driver
//! owns (docs/adr/0292-keep-ring-positions-across-daemon-starts.md).

use core::ptr::NonNull;
use core::sync::atomic::Ordering;
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::backend::{
    AudioBackendError, CHANNELS, SAMPLE_RATE_HZ, SHARED_RING_MAGIC, SHARED_RING_VERSION,
    SHM_ARENA_INPUT_SLOTS, SHM_ARENA_MAGIC, SHM_ARENA_TOTAL_SLOTS, SHM_HEADER_FLAG_WORLD_RW,
    SHM_SLOT_FRAMES, ShmArena, ShmArenaHeader, ShmArenaLayout, ShmSlotRegion,
};
use crate::driver::SHM_PROTOCOL_VERSION;

/// Where the arena is.
pub(super) enum Place<'a> {
    /// POSIX shared memory name.
    Named(&'a str),
    File(&'a Path),
}

enum ArenaState {
    Reusable(ShmArena),
    Replace(ReplaceReason),
}

/// Why an arena cannot be used. It is written to the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplaceReason {
    TooSmall,
    Magic,
    ProtocolVersion,
    /// `ShmArena::create_or_open` or `ShmArena::create_or_open_file` would replace it.
    Permissions,
    SlotHeader {
        slot: usize,
    },
    Positions {
        slot: usize,
    },
}

const MAX_OPEN_ATTEMPTS: usize = 3;

/// Opens the arena at `place` for the daemon `pid`. `name_of` gives the name of a running process
/// of this user.
pub(super) fn open(
    place: &Place<'_>,
    pid: u32,
    name_of: &dyn Fn(u32) -> Option<String>,
) -> Result<ShmArena, AudioBackendError> {
    for _ in 0..MAX_OPEN_ATTEMPTS {
        if let Some(arena) = try_open(place, pid, name_of)? {
            return Ok(arena);
        }
    }
    Err(AudioBackendError::IpcError(format!(
        "{}: other daemons keep making it",
        place.label()
    )))
}

/// `None` when another daemon made the arena after this one saw none.
fn try_open(
    place: &Place<'_>,
    pid: u32,
    name_of: &dyn Fn(u32) -> Option<String>,
) -> Result<Option<ShmArena>, AudioBackendError> {
    let Some(found) = place.find()? else {
        return place.create(pid);
    };
    let label = place.label();
    if let Some(owner) = found.living_owner(pid, name_of) {
        return match place.state(&found, false)? {
            ArenaState::Reusable(arena) => {
                eprintln!("voxid: warning: {label} is shared with the running process {owner}");
                Ok(Some(arena))
            }
            ArenaState::Replace(reason) => Err(AudioBackendError::IpcError(format!(
                "{label} belongs to the running process {owner} and cannot be shared: {reason:?}"
            ))),
        };
    }
    match place.state(&found, true)? {
        ArenaState::Reusable(mut arena) => {
            for step in TAKE_OVER {
                step(&mut arena, pid);
            }
            Ok(Some(arena))
        }
        ArenaState::Replace(reason) => {
            eprintln!("voxid: {label} is replaced: {reason:?}");
            found.release_driver();
            place.unlink()?;
            place.create(pid)
        }
    }
}

/// Name of the executable of the process `pid`, if it runs and belongs to this user.
pub(super) fn name_of_own_process(pid: u32) -> Option<String> {
    #[cfg(feature = "ipc")]
    {
        crate::engine::lock::name_of_own_process(pid)
    }
    // Without `ipc`, there is no daemon.
    #[cfg(not(feature = "ipc"))]
    {
        let _ = pid;
        None
    }
}

/// Steps that take over a usable arena. The daemon may end after any of them, because the next
/// start does all of them again. `read_pos` of an output and `write_pos` of an input belong to the
/// driver, which may be in the middle of an operation.
const TAKE_OVER: [fn(&mut ShmArena, u32); 4] = [
    hide_devices,
    skip_unread_input,
    silence_unread_output,
    publish_owner,
];

fn hide_devices(arena: &mut ShmArena, _pid: u32) {
    for idx in 0..SHM_ARENA_TOTAL_SLOTS {
        if let Some(slot) = arena.slot(idx) {
            slot.header.active.store(false, Ordering::Release);
        }
        if let Some(name) = arena.device_name_slot_mut(idx) {
            name.init();
        }
    }
}

fn skip_unread_input(arena: &mut ShmArena, _pid: u32) {
    for slot in input_slots(arena) {
        let write_pos = slot.header.write_pos.load(Ordering::Acquire);
        slot.header.read_pos.store(write_pos, Ordering::Release);
    }
}

/// The `Release` stores of `publish_owner` and of the device names make the silence visible.
fn silence_unread_output(arena: &mut ShmArena, _pid: u32) {
    for (_, slot) in output_slots(arena) {
        let read_pos = slot.header.read_pos.load(Ordering::Acquire);
        let write_pos = slot.header.write_pos.load(Ordering::Acquire);
        let channels = usize::from(CHANNELS);
        for pos in read_pos..write_pos {
            let first = (pos as usize % SHM_SLOT_FRAMES) * channels;
            for sample in &slot.samples_bits[first..first + channels] {
                sample.store(0, Ordering::Relaxed);
            }
        }
    }
}

fn publish_owner(arena: &mut ShmArena, pid: u32) {
    let header = arena.header();
    header.engine_pid.store(pid, Ordering::Release);
    header.peer_alive.store(true, Ordering::Release);
}

fn input_slots(arena: &ShmArena) -> impl Iterator<Item = &ShmSlotRegion> {
    (0..SHM_ARENA_INPUT_SLOTS).filter_map(|idx| arena.slot(idx))
}

fn output_slots(arena: &ShmArena) -> impl Iterator<Item = (usize, &ShmSlotRegion)> {
    (SHM_ARENA_INPUT_SLOTS..SHM_ARENA_TOTAL_SLOTS)
        .filter_map(|idx| arena.slot(idx).map(|slot| (idx, slot)))
}

/// Slot whose fixed fields are not those of this version, for example in an unfinished arena.
fn slot_with_other_header(arena: &ShmArena) -> Option<usize> {
    (0..SHM_ARENA_TOTAL_SLOTS).find(|&idx| {
        arena.slot(idx).is_none_or(|slot| {
            let header = &slot.header;
            header.magic != SHARED_RING_MAGIC
                || header.version != SHARED_RING_VERSION
                || header.sample_rate_hz != SAMPLE_RATE_HZ
                || header.channels != CHANNELS
                || header.reserved != 0
        })
    })
}

/// Output slot with an impossible number of unread frames. Without a living owner, `write_pos`
/// stands still, and `read_pos` only gets closer to it.
fn output_out_of_range(arena: &ShmArena) -> Option<usize> {
    output_slots(arena)
        .find(|(_, slot)| {
            let write_pos = slot.header.write_pos.load(Ordering::Acquire);
            let read_pos = slot.header.read_pos.load(Ordering::Acquire);
            write_pos
                .checked_sub(read_pos)
                .is_none_or(|unread| unread > SHM_SLOT_FRAMES as u64)
        })
        .map(|(idx, _)| idx)
}

impl Place<'_> {
    fn label(&self) -> String {
        match self {
            Self::Named(name) => (*name).to_string(),
            Self::File(path) => path.display().to_string(),
        }
    }

    /// Looks at what is there. `None` when there is nothing. Changes nothing.
    fn find(&self) -> Result<Option<Found>, AudioBackendError> {
        let label = self.label();
        let bytes = match self {
            Self::Named(name) => name.as_bytes(),
            Self::File(path) => path.as_os_str().as_bytes(),
        };
        let c_name = CString::new(bytes)
            .map_err(|err| AudioBackendError::IpcError(format!("invalid shm name: {err}")))?;
        // SAFETY: `c_name` is a valid NUL-terminated string.
        let fd = unsafe {
            match self {
                Self::Named(_) => libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0),
                Self::File(_) => libc::open(c_name.as_ptr(), libc::O_RDWR | libc::O_NOFOLLOW, 0),
            }
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            let message = format!("open({label}) failed: {err}");
            return match err.kind() {
                std::io::ErrorKind::NotFound => Ok(None),
                std::io::ErrorKind::PermissionDenied => {
                    Err(AudioBackendError::PermissionDenied(message))
                }
                _ => Err(AudioBackendError::IpcError(message)),
            };
        }
        // SAFETY: the call above returned this descriptor, and nothing else owns it.
        let file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let failed = |err: std::io::Error| AudioBackendError::IpcError(format!("{label}: {err}"));
        let metadata = file.metadata().map_err(failed)?;
        // SAFETY: `geteuid` has no preconditions.
        check_uid(metadata.uid(), unsafe { libc::geteuid() }, &label)?;
        let is_file = matches!(self, Self::File(_));
        if is_file && !metadata.is_file() {
            return Err(AudioBackendError::IpcError(format!(
                "shm file {label} is not a regular file"
            )));
        }
        let len = usize::try_from(metadata.len()).unwrap_or(0);
        let header = if len < size_of::<ShmArenaHeader>() {
            None
        } else {
            Some(MappedHeader::new(&file).map_err(failed)?)
        };
        Ok(Some(Found {
            len,
            is_open_to_others: is_file && metadata.mode() & 0o077 != 0,
            needs_world_rw: !is_file && cfg!(target_os = "macos"),
            header,
        }))
    }

    fn state(&self, found: &Found, check_positions: bool) -> Result<ArenaState, AudioBackendError> {
        if let Some(reason) = found.fault() {
            return Ok(ArenaState::Replace(reason));
        }
        let arena = match self {
            Self::Named(name) => ShmArena::open_existing_owned(name),
            Self::File(path) => ShmArena::open_existing_file(path),
        }?;
        if let Some(slot) = slot_with_other_header(&arena) {
            return Ok(ArenaState::Replace(ReplaceReason::SlotHeader { slot }));
        }
        if check_positions && let Some(slot) = output_out_of_range(&arena) {
            return Ok(ArenaState::Replace(ReplaceReason::Positions { slot }));
        }
        Ok(ArenaState::Reusable(arena))
    }

    fn unlink(&self) -> Result<(), AudioBackendError> {
        let result = match self {
            Self::Named(name) => ShmArena::unlink(name),
            Self::File(path) => std::fs::remove_file(path)
                .map_err(|err| AudioBackendError::IpcError(format!("{}: {err}", self.label()))),
        };
        // Someone else may have removed it.
        result.or_else(|err| {
            if self.find()?.is_none() {
                Ok(())
            } else {
                Err(err)
            }
        })
    }

    /// Makes a new arena. `None` when it is already initialized, which another daemon did.
    fn create(&self, pid: u32) -> Result<Option<ShmArena>, AudioBackendError> {
        let mut arena = match self {
            Self::Named(name) => ShmArena::create_or_open(name),
            Self::File(path) => ShmArena::create_or_open_file(path),
        }?;
        if arena.header().magic == SHM_ARENA_MAGIC {
            return Ok(None);
        }
        arena.initialize_arena(SHM_PROTOCOL_VERSION, pid);
        Ok(Some(arena))
    }
}

fn check_uid(actual: u32, own: u32, label: &str) -> Result<(), AudioBackendError> {
    if actual == own {
        return Ok(());
    }
    Err(AudioBackendError::PermissionDenied(format!(
        "{label} is owned by uid {actual}, expected {own}"
    )))
}

/// Shared memory that is already there. It may be too small for a [`ShmArena`].
struct Found {
    len: usize,
    is_open_to_others: bool,
    needs_world_rw: bool,
    header: Option<MappedHeader>,
}

impl Found {
    /// Why it is unusable, as far as its header tells.
    fn fault(&self) -> Option<ReplaceReason> {
        let header = match &self.header {
            Some(header) if self.len >= size_of::<ShmArenaLayout>() => header.get(),
            _ => return Some(ReplaceReason::TooSmall),
        };
        if header.magic != SHM_ARENA_MAGIC {
            Some(ReplaceReason::Magic)
        } else if header.protocol_version != SHM_PROTOCOL_VERSION {
            Some(ReplaceReason::ProtocolVersion)
        } else if self.is_open_to_others
            || (self.needs_world_rw && header.reserved[0] & SHM_HEADER_FLAG_WORLD_RW == 0)
        {
            Some(ReplaceReason::Permissions)
        } else {
            None
        }
    }

    fn valid_header(&self) -> Option<&ShmArenaHeader> {
        let header = self.header.as_ref()?.get();
        (header.magic == SHM_ARENA_MAGIC).then_some(header)
    }

    /// PID of another daemon that still uses it.
    fn living_owner(&self, pid: u32, name_of: &dyn Fn(u32) -> Option<String>) -> Option<u32> {
        let header = self.valid_header()?;
        let owner = header.engine_pid.load(Ordering::Acquire);
        let is_living = header.peer_alive.load(Ordering::Acquire)
            && owner != pid
            && name_of(owner).is_some_and(|name| name_of(pid) == Some(name));
        is_living.then_some(owner)
    }

    /// Makes the driver leave it, and look for the name again.
    fn release_driver(&self) {
        if let Some(header) = self.valid_header() {
            header.peer_alive.store(false, Ordering::Release);
        }
    }
}

struct MappedHeader(NonNull<ShmArenaHeader>);

impl MappedHeader {
    /// `file` must be at least as long as the header.
    fn new(file: &File) -> std::io::Result<Self> {
        // SAFETY: a new shared mapping of an open descriptor.
        let mapped = unsafe {
            libc::mmap(
                core::ptr::null_mut(),
                size_of::<ShmArenaHeader>(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        NonNull::new(mapped.cast())
            .map(Self)
            .ok_or_else(|| std::io::Error::other("mmap returned null"))
    }

    fn get(&self) -> &ShmArenaHeader {
        // SAFETY: the mapping is page-aligned and holds a header until `self` is dropped.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for MappedHeader {
    fn drop(&mut self) {
        // SAFETY: `new` made this mapping with this length.
        unsafe {
            libc::munmap(self.0.as_ptr().cast(), size_of::<ShmArenaHeader>());
        }
    }
}

#[cfg(test)]
mod tests;
