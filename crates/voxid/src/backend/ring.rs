//! Lock-free single-producer single-consumer (SPSC) shared ring buffer.

use core::mem::{align_of, size_of};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::{AudioBackendError, CHANNELS, SAMPLE_RATE_HZ};

/// Magic tag (`"VOXI"`) stored in [`SharedRingHeader::magic`].
pub const SHARED_RING_MAGIC: u32 = 0x564F_5849;

/// Layout version stored in [`SharedRingHeader::version`].
pub const SHARED_RING_VERSION: u32 = 1;

/// Per-slot lock-free ring buffer header placed in shared memory.
#[repr(C)]
pub struct SharedRingHeader {
    pub magic: u32,
    pub version: u32,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub reserved: u16,
    /// Whether the device is active and streaming.
    pub active: AtomicBool,
    /// Heartbeat flag indicating whether the peer process is alive.
    pub peer_alive: AtomicBool,
    /// Monotonic count of frames written.
    pub write_pos: AtomicU64,
    /// Monotonic count of frames read.
    pub read_pos: AtomicU64,
    /// Total overrun and underrun count.
    pub xrun_count: AtomicU64,
}

/// Borrowed view over a byte buffer formatted as [`SharedRingHeader`] followed
/// by interleaved stereo `f32` samples stored in `AtomicU32` slots.
pub struct SharedRing<'a> {
    header: &'a SharedRingHeader,
    samples: &'a [AtomicU32],
    capacity_frames: usize,
}

impl<'a> SharedRing<'a> {
    /// Returns the minimum byte length required for `capacity_frames` stereo frames.
    #[must_use]
    pub const fn required_bytes(capacity_frames: usize) -> usize {
        size_of::<SharedRingHeader>()
            + capacity_frames * (CHANNELS as usize) * size_of::<AtomicU32>()
    }

    /// Initializes a new [`SharedRing`] inside `buf` for `capacity_frames` frames.
    pub fn init_in_bytes(
        buf: &'a mut [u8],
        capacity_frames: usize,
    ) -> Result<Self, AudioBackendError> {
        validate_buffer(buf, capacity_frames)?;
        buf.fill(0);

        let header_ptr = buf.as_mut_ptr().cast::<SharedRingHeader>();
        // SAFETY: `validate_buffer` verified alignment and length.
        let header = unsafe {
            header_ptr.write(SharedRingHeader {
                magic: SHARED_RING_MAGIC,
                version: SHARED_RING_VERSION,
                sample_rate_hz: SAMPLE_RATE_HZ,
                channels: CHANNELS,
                reserved: 0,
                active: AtomicBool::new(false),
                peer_alive: AtomicBool::new(true),
                write_pos: AtomicU64::new(0),
                read_pos: AtomicU64::new(0),
                xrun_count: AtomicU64::new(0),
            });
            &*header_ptr
        };

        let sample_count = capacity_frames * (CHANNELS as usize);
        let samples_ptr = unsafe {
            buf.as_ptr()
                .add(size_of::<SharedRingHeader>())
                .cast::<AtomicU32>()
        };
        // SAFETY: `samples_ptr` is 4-byte aligned (after 8-byte aligned header) and within `buf`.
        let samples = unsafe { core::slice::from_raw_parts(samples_ptr, sample_count) };

        Ok(Self {
            header,
            samples,
            capacity_frames,
        })
    }

    /// Attaches to an already-initialized [`SharedRing`] in `buf`.
    pub fn attach_bytes(buf: &'a [u8], capacity_frames: usize) -> Result<Self, AudioBackendError> {
        validate_buffer(buf, capacity_frames)?;

        let header_ptr = buf.as_ptr().cast::<SharedRingHeader>();
        // SAFETY: `validate_buffer` verified alignment and length.
        let header = unsafe { &*header_ptr };
        if header.magic != SHARED_RING_MAGIC || header.version != SHARED_RING_VERSION {
            return Err(AudioBackendError::IpcError(
                "invalid shared ring header magic or version".to_string(),
            ));
        }

        let sample_count = capacity_frames * (CHANNELS as usize);
        let samples_ptr = unsafe {
            buf.as_ptr()
                .add(size_of::<SharedRingHeader>())
                .cast::<AtomicU32>()
        };
        // SAFETY: `samples_ptr` is 4-byte aligned and within `buf`.
        let samples = unsafe { core::slice::from_raw_parts(samples_ptr, sample_count) };

        Ok(Self {
            header,
            samples,
            capacity_frames,
        })
    }

    /// Returns a reference to the shared header.
    #[must_use]
    pub const fn header(&self) -> &SharedRingHeader {
        self.header
    }

    /// Returns the ring capacity in stereo frames.
    #[must_use]
    pub const fn capacity_frames(&self) -> usize {
        self.capacity_frames
    }

    /// Returns the number of readable stereo frames currently stored in the ring.
    #[must_use]
    pub fn available_frames(&self) -> usize {
        let write_pos = self.header.write_pos.load(Ordering::Acquire);
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        (write_pos.saturating_sub(read_pos) as usize).min(self.capacity_frames)
    }

    /// Discards up to `frames` oldest stereo frames from the consumer side and returns
    /// the number of frames actually discarded.
    pub fn discard_frames(&self, frames: usize) -> usize {
        if frames == 0 {
            return 0;
        }
        let read_pos = self.header.read_pos.load(Ordering::Relaxed);
        let write_pos = self.header.write_pos.load(Ordering::Acquire);
        let avail = write_pos.saturating_sub(read_pos) as usize;
        let to_discard = frames.min(avail);
        if to_discard > 0 {
            self.header
                .read_pos
                .store(read_pos + to_discard as u64, Ordering::Release);
        }
        to_discard
    }

    /// Writes up to `samples.len() / 2` stereo frames into the ring without allocating or blocking.
    /// If the ring cannot fit all frames, writes as many complete frames as fit and increments
    /// `xrun_count` without overwriting unread frames.
    pub fn write_frames(&self, samples: &[f32]) -> usize {
        let ch = CHANNELS as usize;
        let frames = samples.len() / ch;
        if frames == 0 {
            return 0;
        }

        let write_pos = self.header.write_pos.load(Ordering::Relaxed);
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        let used = write_pos.saturating_sub(read_pos) as usize;
        let free = self.capacity_frames.saturating_sub(used);
        let to_write = frames.min(free);

        for i in 0..to_write {
            let slot = ((write_pos as usize) + i) % self.capacity_frames;
            let base_src = i * ch;
            let base_dst = slot * ch;
            self.samples[base_dst].store(samples[base_src].to_bits(), Ordering::Relaxed);
            self.samples[base_dst + 1].store(samples[base_src + 1].to_bits(), Ordering::Relaxed);
        }

        if to_write > 0 {
            self.header
                .write_pos
                .store(write_pos + to_write as u64, Ordering::Release);
        }

        if to_write < frames {
            self.header.xrun_count.fetch_add(1, Ordering::Relaxed);
        }

        to_write
    }

    /// Reads up to `out.len() / 2` stereo frames into `out` without allocating or blocking.
    /// If `peer_alive` is `false`, fills `out` with silence (`0.0_f32`) and returns `0`.
    /// On underrun, fills remaining samples with silence and increments `xrun_count`.
    pub fn read_frames(&self, out: &mut [f32]) -> usize {
        if !self.header.peer_alive.load(Ordering::Acquire) {
            out.fill(0.0_f32);
            return 0;
        }

        let ch = CHANNELS as usize;
        let frames = out.len() / ch;
        if frames == 0 {
            out.fill(0.0_f32);
            return 0;
        }

        let read_pos = self.header.read_pos.load(Ordering::Relaxed);
        let write_pos = self.header.write_pos.load(Ordering::Acquire);
        let avail = write_pos.saturating_sub(read_pos) as usize;
        let to_read = frames.min(avail);

        for i in 0..to_read {
            let slot = ((read_pos as usize) + i) % self.capacity_frames;
            let base_src = slot * ch;
            let base_dst = i * ch;
            out[base_dst] = f32::from_bits(self.samples[base_src].load(Ordering::Relaxed));
            out[base_dst + 1] = f32::from_bits(self.samples[base_src + 1].load(Ordering::Relaxed));
        }

        if to_read > 0 {
            self.header
                .read_pos
                .store(read_pos + to_read as u64, Ordering::Release);
        }

        if to_read < frames {
            out[to_read * ch..].fill(0.0_f32);
            self.header.xrun_count.fetch_add(1, Ordering::Relaxed);
        }

        to_read
    }
}

/// Owned, 8-byte-aligned backing storage for a [`SharedRing`].
pub struct OwnedSharedRing {
    header: SharedRingHeader,
    samples: Box<[AtomicU32]>,
    capacity_frames: usize,
}

impl OwnedSharedRing {
    /// Allocates a new ring buffer with `capacity_frames` stereo frames.
    #[must_use]
    pub fn new(capacity_frames: usize) -> Self {
        let count = capacity_frames * (CHANNELS as usize);
        let mut samples = Vec::with_capacity(count);
        samples.resize_with(count, || AtomicU32::new(0));
        Self {
            header: SharedRingHeader {
                magic: SHARED_RING_MAGIC,
                version: SHARED_RING_VERSION,
                sample_rate_hz: SAMPLE_RATE_HZ,
                channels: CHANNELS,
                reserved: 0,
                active: AtomicBool::new(false),
                peer_alive: AtomicBool::new(true),
                write_pos: AtomicU64::new(0),
                read_pos: AtomicU64::new(0),
                xrun_count: AtomicU64::new(0),
            },
            samples: samples.into_boxed_slice(),
            capacity_frames,
        }
    }

    /// Resets ring positions and flags for slot reuse without reallocating.
    pub fn reset(&self, active: bool) {
        self.header.active.store(active, Ordering::Release);
        self.header.peer_alive.store(true, Ordering::Release);
        self.header.write_pos.store(0, Ordering::Release);
        self.header.read_pos.store(0, Ordering::Release);
        self.header.xrun_count.store(0, Ordering::Release);
    }

    /// Returns a borrowed [`SharedRing`] view over this owned storage.
    #[must_use]
    pub fn as_view(&self) -> SharedRing<'_> {
        SharedRing {
            header: &self.header,
            samples: &self.samples,
            capacity_frames: self.capacity_frames,
        }
    }
}

fn validate_buffer(buf: &[u8], capacity_frames: usize) -> Result<(), AudioBackendError> {
    if capacity_frames == 0 {
        return Err(AudioBackendError::IpcError(
            "ring capacity must be greater than zero".to_string(),
        ));
    }
    let required = SharedRing::required_bytes(capacity_frames);
    if buf.len() < required {
        return Err(AudioBackendError::IpcError(format!(
            "buffer too small: got {} bytes, need {required}",
            buf.len()
        )));
    }
    if !(buf.as_ptr() as usize).is_multiple_of(align_of::<SharedRingHeader>()) {
        return Err(AudioBackendError::IpcError(
            "buffer is not aligned for SharedRingHeader".to_string(),
        ));
    }
    Ok(())
}
