//! Puts silence in place of old sound in the rings of virtual devices, without moving a position
//! of the other side (docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md).
//!
//! Nothing here allocates or locks, so that audio threads can use it.

use core::ops::Range;
use core::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::backend::{SAMPLE_RATE_HZ, SharedRingHeader};

const CHANNELS: usize = crate::backend::CHANNELS as usize;

/// A reader that has been away this long left what is in the ring.
const AWAY: Duration = Duration::from_millis(200);
const AWAY_FRAMES: usize = SAMPLE_RATE_HZ as usize / 1_000 * AWAY.as_millis() as usize;

/// For the reader of a ring: what was written before this position is read as silence.
#[derive(Debug)]
pub struct VirtualInputStale {
    mute_before: u64,
}

impl VirtualInputStale {
    /// Everything that is in the ring now is old.
    #[must_use]
    pub fn new(header: &SharedRingHeader) -> Self {
        Self {
            mute_before: header.write_pos.load(Ordering::Acquire),
        }
    }

    /// Silences the old part of `samples`, which was read from `read_pos` on.
    pub fn mute(&self, read_pos: u64, samples: &mut [f32]) {
        let old = usize::try_from(self.mute_before.saturating_sub(read_pos)).unwrap_or(usize::MAX);
        let old = old.saturating_mul(CHANNELS).min(samples.len());
        samples[..old].fill(0.0);
    }
}

/// For a reader that is called only while somebody listens, such as a `PipeWire` stream.
#[derive(Debug)]
pub struct VirtualOutputReader {
    stale: VirtualInputStale,
    last_call: Instant,
}

impl VirtualOutputReader {
    #[must_use]
    pub fn new(header: &SharedRingHeader, now: Instant) -> Self {
        Self {
            stale: VirtualInputStale::new(header),
            last_call: now,
        }
    }

    /// Call it for each buffer that the stream wants filled, before the first read, also when the
    /// buffer then gets silence because the device is OFF. A call of the stream that has no buffer
    /// does not count.
    pub fn called(&mut self, header: &SharedRingHeader, now: Instant) {
        if now.saturating_duration_since(self.last_call) >= AWAY {
            self.stale = VirtualInputStale::new(header);
        }
        self.last_call = now;
    }

    /// See [`VirtualInputStale::mute`].
    pub fn mute(&self, read_pos: u64, samples: &mut [f32]) {
        self.stale.mute(read_pos, samples);
    }
}

/// For the writer of a ring: overwrites what a reader that went away left there. Only the audio
/// thread has it.
#[derive(Debug)]
pub(super) struct VirtualOutputIdle {
    last_read_pos: u64,
    /// How long `read_pos` has not moved.
    unread_frames: usize,
    /// Where the overwriting goes on, and where it ends. Both are the same when it is done.
    silence: Option<(u64, u64)>,
}

impl VirtualOutputIdle {
    pub(super) fn new(header: &SharedRingHeader) -> Self {
        Self {
            last_read_pos: header.read_pos.load(Ordering::Acquire),
            unread_frames: 0,
            silence: None,
        }
    }

    /// Call it once per audio callback of `frames`, after the new sound is written.
    pub(super) fn after_write(
        &mut self,
        header: &SharedRingHeader,
        samples: &[AtomicU32],
        frames: usize,
    ) {
        self.observe(header, samples.len() / CHANNELS, frames);
        let Some(span) = self.next_span(header, frames) else {
            return;
        };
        for position in span {
            clear_frame(samples, position);
        }
        publish(header);
    }

    fn observe(&mut self, header: &SharedRingHeader, capacity: usize, frames: usize) {
        let read_pos = header.read_pos.load(Ordering::Acquire);
        if read_pos != self.last_read_pos {
            self.last_read_pos = read_pos;
            self.unread_frames = 0;
            return;
        }
        self.unread_frames = self.unread_frames.saturating_add(frames);
        let write_pos = header.write_pos.load(Ordering::Relaxed);
        let is_full = write_pos.saturating_sub(read_pos) >= capacity as u64;
        // A ring that is silent up to its end has nothing old.
        let can_start = self
            .silence
            .is_none_or(|(next, end)| next == end && end != write_pos);
        if self.unread_frames >= AWAY_FRAMES && is_full && can_start {
            self.silence = Some((read_pos, write_pos));
        }
    }

    /// The frames to clear now, at most `frames`. The place of a frame that has been read may hold
    /// new sound, so this looks at `read_pos` each time.
    fn next_span(&mut self, header: &SharedRingHeader, frames: usize) -> Option<Range<u64>> {
        let (next, end) = self.silence.filter(|(next, end)| next < end)?;
        let start = next.max(header.read_pos.load(Ordering::Acquire)).min(end);
        let stop = start.saturating_add(frames as u64).min(end);
        self.silence = Some((stop, end));
        Some(start..stop)
    }
}

fn clear_frame(samples: &[AtomicU32], position: u64) {
    let capacity = samples.len() / CHANNELS;
    let base = (position as usize % capacity) * CHANNELS;
    for sample in &samples[base..base + CHANNELS] {
        sample.store(0.0_f32.to_bits(), Ordering::Relaxed);
    }
}

/// Makes the cleared frames visible to a reader that acquires `write_pos`.
fn publish(header: &SharedRingHeader) {
    let write_pos = header.write_pos.load(Ordering::Relaxed);
    header.write_pos.store(write_pos, Ordering::Release);
}

#[cfg(test)]
mod tests;
