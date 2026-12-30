//! Writes one stream ahead of the daemon, and lets operations take effect in what is already
//! written (root ADRs 0262, 0266, 0267).

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use super::sound::{Sound, SoundOp, SoundStatus};
use crate::mixer::StereoFrame;
use crate::stream_shm::protocol::{ProtocolError, PublishOutcome, decode_switch};
use crate::stream_shm::{FACE_FRAMES, Stream};

/// Distance between two kept states of the sound.
const CHECKPOINT_FRAMES: usize = 240;
/// Length written to the other face before the switch to it is published.
const HEAD_FRAMES: usize = 4_800;
/// Length added in one step, so that an operation on any stream waits only for little work.
const FILL_FRAMES: usize = 4_800;
/// Attempts to publish before the other streams get their turn.
const SWITCH_ATTEMPTS: usize = 4;

/// Distance from the position that is read to the one where an operation takes effect.
#[must_use]
pub const fn switch_margin(block_frames: u32) -> u64 {
    let blocks = 2 * block_frames as u64;
    if blocks > 480 { blocks } else { 480 }
}

/// The writing side of one stream.
pub struct StreamWriter {
    /// State at the end of what is written, or of a stream that is idle.
    sound: Sound,
    /// States on the way there, oldest first.
    checkpoints: VecDeque<(u64, Sound)>,
    pending: Vec<SoundOp>,
    is_idle: bool,
    /// Where the sound has ended, if it has.
    silent_from: Option<u64>,
}

impl StreamWriter {
    /// Takes a stream over. Whatever another player left in it plays to its end or up to the first
    /// operation. `sound` must be silent.
    #[must_use]
    pub fn new(sound: Sound, stream: &Stream<'_>) -> Self {
        stream.silence_unread();
        let is_idle = stream.header.idle.load(Ordering::Acquire);
        Self {
            sound,
            checkpoints: VecDeque::new(),
            pending: Vec::new(),
            is_idle,
            silent_from: (!is_idle).then(|| written_end(stream)),
        }
    }

    /// Adds an operation for the next step. Operations take effect together and in order.
    pub fn push(&mut self, op: SoundOp) {
        self.pending.push(op);
    }

    /// State of what the daemon reads now, or of what it reads soon after an operation.
    #[must_use]
    pub fn status(&self) -> SoundStatus {
        let current = self.checkpoints.front().map(|(_, sound)| sound);
        current.unwrap_or(&self.sound).status()
    }

    /// Whether every operation has been written.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.pending.is_empty()
    }

    /// Whether nothing plays.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        self.is_idle
    }

    /// Does a limited amount of work. Returns whether there is more to do now.
    pub fn step(&mut self, stream: &Stream<'_>, block_frames: u32) -> Result<bool, ProtocolError> {
        self.forget_read_checkpoints(stream);
        if !self.pending.is_empty() {
            self.apply_pending(stream, block_frames)?;
        }
        if self.is_idle {
            return Ok(false);
        }
        let read_pos = stream.header.read_pos.load(Ordering::Acquire);
        if self.silent_from.is_some_and(|from| read_pos >= from) && self.pending.is_empty() {
            stream.mark_idle();
            self.is_idle = true;
            self.checkpoints.clear();
            return Ok(false);
        }
        self.fill(stream)
    }

    fn forget_read_checkpoints(&mut self, stream: &Stream<'_>) {
        let read_pos = stream.header.read_pos.load(Ordering::Acquire);
        while self
            .checkpoints
            .get(1)
            .is_some_and(|(position, _)| *position <= read_pos)
        {
            self.checkpoints.pop_front();
        }
    }

    /// State of the sound at `position`, which is not before what the daemon reads.
    fn sound_at(&self, position: u64) -> Sound {
        let Some((start, sound)) = self
            .checkpoints
            .iter()
            .rev()
            .find(|(start, _)| *start <= position)
        else {
            // Idle, or nothing of this player was written there: a silent state stays as it is.
            return self.sound.clone();
        };
        let mut sound = sound.clone();
        let mut skipped = [[0.0; 2]; CHECKPOINT_FRAMES];
        let mut left = (position - start) as usize;
        while left > 0 {
            let count = left.min(CHECKPOINT_FRAMES);
            sound.render(&mut skipped[..count]);
            left -= count;
        }
        sound
    }

    fn apply_pending(
        &mut self,
        stream: &Stream<'_>,
        block_frames: u32,
    ) -> Result<(), ProtocolError> {
        let is_heard = if self.checkpoints.is_empty() {
            let mut sound = self.sound.clone();
            self.pending.iter().for_each(|op| sound.apply(op));
            sound.is_active()
        } else {
            let states = self.checkpoints.iter().map(|(_, sound)| sound);
            let mut states = states.chain([&self.sound]);
            states.any(|sound| self.pending.iter().any(|op| sound.is_changed_by(op)))
        };
        if !is_heard {
            let states = self.checkpoints.iter_mut().map(|(_, sound)| sound);
            for sound in states.chain([&mut self.sound]) {
                self.pending.iter().for_each(|op| sound.apply(op));
            }
            self.pending.clear();
            return Ok(());
        }
        for _ in 0..SWITCH_ATTEMPTS {
            let margin = switch_margin(block_frames);
            let Some(plan) = stream.begin_switch(margin, HEAD_FRAMES)? else {
                // The daemon still reads the face that would be written.
                return Ok(());
            };
            let mut sound = self.sound_at(plan.position());
            self.pending.iter().for_each(|op| sound.apply(op));
            let mut head = vec![[0.0; 2]; HEAD_FRAMES];
            let mut checkpoints = VecDeque::new();
            let silent_from = render(&mut sound, plan.position(), &mut head, &mut checkpoints);
            stream.write_switch_head(&plan, &head)?;
            if stream.publish_switch(&plan, block_frames as usize)? == PublishOutcome::Published {
                self.sound = sound;
                self.checkpoints = checkpoints;
                self.silent_from = silent_from;
                self.is_idle = false;
                self.pending.clear();
                return Ok(());
            }
        }
        Ok(())
    }

    fn fill(&mut self, stream: &Stream<'_>) -> Result<bool, ProtocolError> {
        if self.silent_from.is_some() && self.checkpoints.is_empty() {
            // What another player left. This one has nothing to add to it.
            return Ok(false);
        }
        let read_pos = stream.header.read_pos.load(Ordering::Acquire);
        let end = written_end(stream);
        let free = (read_pos + FACE_FRAMES as u64).saturating_sub(end) as usize;
        // Whole checkpoints only, so that a daemon with short blocks does not cause many of them.
        let count = free.min(FILL_FRAMES) / CHECKPOINT_FRAMES * CHECKPOINT_FRAMES;
        if count == 0 {
            return Ok(false);
        }
        let mut frames = vec![[0.0; 2]; count];
        let ended = render(&mut self.sound, end, &mut frames, &mut self.checkpoints);
        self.silent_from = self.silent_from.or(ended);
        let written = stream.write_current(&frames)?;
        debug_assert_eq!(written, count);
        Ok(free - count >= CHECKPOINT_FRAMES)
    }
}

/// Renders `frames` at `start`, keeping states on the way. Returns where the sound ends, if it does.
fn render(
    sound: &mut Sound,
    start: u64,
    frames: &mut [StereoFrame],
    checkpoints: &mut VecDeque<(u64, Sound)>,
) -> Option<u64> {
    let mut position = start;
    let mut silent_from = (!sound.is_active()).then_some(start);
    for chunk in frames.chunks_mut(CHECKPOINT_FRAMES) {
        checkpoints.push_back((position, sound.clone()));
        sound.render(chunk);
        position += chunk.len() as u64;
        if silent_from.is_none() && !sound.is_active() {
            silent_from = Some(position);
        }
    }
    silent_from
}

fn written_end(stream: &Stream<'_>) -> u64 {
    let (face, _) = decode_switch(stream.header.switch.load(Ordering::Acquire));
    stream.header.write_pos[face].load(Ordering::Acquire)
}

#[cfg(test)]
mod tests;
