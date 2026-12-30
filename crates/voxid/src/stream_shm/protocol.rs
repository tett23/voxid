//! Block reading and single-producer publication for the two stream faces.

use super::{Stream, StreamHeader};
use std::sync::atomic::Ordering;

pub const FADE_FRAMES: usize = 240;
const FACE_BIT: u64 = 1 << 63;
const POSITION_MASK: u64 = FACE_BIT - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidFace,
    PositionOverflow,
    Idle,
    StalePosition,
    StaleSwitch,
    WrongStream,
    WrongHeadLength,
    HeadOutsideCapacity,
    HeadNotPublished,
}

/// A switch is one atomic word: the high bit is the face, the other bits are
/// its absolute frame position. The caller must create a new region before
/// exhausting the position field or reusing a switch word in one epoch.
pub fn encode_switch(face: usize, position: u64) -> Result<u64, ProtocolError> {
    if face > 1 {
        return Err(ProtocolError::InvalidFace);
    }
    if position > POSITION_MASK {
        return Err(ProtocolError::PositionOverflow);
    }
    Ok(position | if face == 1 { FACE_BIT } else { 0 })
}

pub fn decode_switch(word: u64) -> (usize, u64) {
    ((word >> 63) as usize, word & POSITION_MASK)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadResult {
    pub frames_read: usize,
    pub frames_missing: usize,
    pub idle: bool,
}

#[derive(Debug, Clone, Copy)]
enum FadePhase {
    Silent,
    Steady,
    Out { anchor: [f32; 2], step: usize },
    In { anchor: [f32; 2], step: usize },
}

/// Kept by the daemon for one stream and reset when its mapping changes.
#[derive(Debug, Clone, Copy)]
pub struct ReadState {
    phase: FadePhase,
    last_output: [f32; 2],
    last_switch: u64,
}

impl Default for ReadState {
    fn default() -> Self {
        Self {
            phase: FadePhase::Silent,
            last_output: [0.0; 2],
            last_switch: 0,
        }
    }
}

impl ReadState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn present_frame(&mut self, frame: [f32; 2]) -> [f32; 2] {
        let output = match self.phase {
            FadePhase::Steady => frame,
            FadePhase::Silent | FadePhase::Out { .. } => {
                self.phase = FadePhase::In {
                    anchor: self.last_output,
                    step: 0,
                };
                self.present_frame(frame)
            }
            FadePhase::In { anchor, step } => {
                let gain = (step + 1) as f32 / FADE_FRAMES as f32;
                let value = [
                    anchor[0] * (1.0 - gain) + frame[0] * gain,
                    anchor[1] * (1.0 - gain) + frame[1] * gain,
                ];
                self.phase = if step + 1 == FADE_FRAMES {
                    FadePhase::Steady
                } else {
                    FadePhase::In {
                        anchor,
                        step: step + 1,
                    }
                };
                value
            }
        };
        self.last_output = output;
        output
    }

    fn missing_frame(&mut self) -> [f32; 2] {
        let output = match self.phase {
            FadePhase::Silent => [0.0; 2],
            FadePhase::Steady | FadePhase::In { .. } => {
                self.phase = FadePhase::Out {
                    anchor: self.last_output,
                    step: 0,
                };
                self.missing_frame()
            }
            FadePhase::Out { anchor, step } => {
                let gain = (FADE_FRAMES - step - 1) as f32 / FADE_FRAMES as f32;
                let value = [anchor[0] * gain, anchor[1] * gain];
                self.phase = if step + 1 == FADE_FRAMES {
                    FadePhase::Silent
                } else {
                    FadePhase::Out {
                        anchor,
                        step: step + 1,
                    }
                };
                value
            }
        };
        self.last_output = output;
        output
    }
}

#[derive(Clone, Copy)]
pub struct SwitchPlan<'a> {
    owner: &'a StreamHeader,
    previous: u64,
    next: u64,
    face: usize,
    position: u64,
    head_end: u64,
}

impl std::fmt::Debug for SwitchPlan<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwitchPlan")
            .field("previous", &self.previous)
            .field("next", &self.next)
            .field("face", &self.face)
            .field("position", &self.position)
            .field("head_end", &self.head_end)
            .finish()
    }
}

impl SwitchPlan<'_> {
    #[must_use]
    pub const fn face(&self) -> usize {
        self.face
    }

    #[must_use]
    pub const fn position(&self) -> u64 {
        self.position
    }

    #[must_use]
    pub const fn head_end(&self) -> u64 {
        self.head_end
    }

    #[must_use]
    pub const fn switch_word(&self) -> u64 {
        self.next
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishOutcome {
    Published,
    Retry,
}

impl<'a> Stream<'a> {
    /// Read one daemon block into caller-owned storage. No allocation, lock,
    /// wait, or system call occurs here. The daemon is the sole reader and
    /// counter writer; the player is the sole sample and switch writer. The
    /// binding must have passed the region magic, version, size, and epoch
    /// checks before it reaches the audio thread.
    /// `idle` and all published bounds are snapshots for the whole block.
    pub fn read_block(&self, output: &mut [[f32; 2]], state: &mut ReadState) -> ReadResult {
        let idle = self.header.idle.load(Ordering::Acquire);
        let switch = self.header.switch.load(Ordering::Acquire);
        let (new_face, switch_pos) = decode_switch(switch);
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        let written = [
            self.header.write_pos[0].load(Ordering::Acquire),
            self.header.write_pos[1].load(Ordering::Acquire),
        ];
        if !idle && switch != state.last_switch {
            if switch_pos < read_pos && written[new_face] > switch_pos {
                self.header.clipped_starts.fetch_add(1, Ordering::Relaxed);
            }
            state.last_switch = switch;
        }
        if idle {
            output.fill([0.0; 2]);
            state.phase = FadePhase::Silent;
            state.last_output = [0.0; 2];
            self.header.read_pos.store(read_pos, Ordering::Release);
            self.header.ack_switch.store(switch, Ordering::Release);
            return ReadResult {
                frames_read: 0,
                frames_missing: 0,
                idle: true,
            };
        }

        let mut read = 0;
        for frame in output.iter_mut() {
            let Some(position) = read_pos.checked_add(read as u64) else {
                break;
            };
            if position >= POSITION_MASK {
                break;
            }
            let face = if position < switch_pos {
                1 - new_face
            } else {
                new_face
            };
            if position >= written[face] {
                break;
            }
            *frame = state.present_frame(self.load_frame(face, position));
            read += 1;
        }
        for frame in &mut output[read..] {
            *frame = state.missing_frame();
        }
        let missing = output.len() - read;
        let next_pos = read_pos + read as u64;
        self.header.read_pos.store(next_pos, Ordering::Release);
        self.header.ack_switch.store(switch, Ordering::Release);
        if missing > 0 {
            self.header
                .underruns
                .fetch_add(missing as u64, Ordering::Relaxed);
        }
        ReadResult {
            frames_read: read,
            frames_missing: missing,
            idle: false,
        }
    }

    /// Append frames that were generated for the current `write_pos`. The
    /// caller must serialize this with switch publication and prioritize a
    /// pending switch over filling whenever `begin_switch` becomes ready.
    /// The input frames must begin at the observed `write_pos`. On
    /// `StalePosition`, this method advances that bound to `read_pos`; the
    /// caller regenerates frames from that position before retrying.
    pub fn write_current(&self, frames: &[[f32; 2]]) -> Result<usize, ProtocolError> {
        if self.header.idle.load(Ordering::Acquire) {
            return Err(ProtocolError::Idle);
        }
        let (face, _) = decode_switch(self.header.switch.load(Ordering::Acquire));
        let mut position = self.header.write_pos[face].load(Ordering::Acquire);
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        if position < read_pos {
            self.header.write_pos[face].store(read_pos, Ordering::Release);
            return Err(ProtocolError::StalePosition);
        }
        let cap_end = read_pos
            .checked_add(self.capacity() as u64)
            .filter(|end| *end <= POSITION_MASK)
            .ok_or(ProtocolError::PositionOverflow)?;
        let count = frames.len().min(cap_end.saturating_sub(position) as usize);
        for frame in &frames[..count] {
            self.store_frame(face, position, *frame);
            position += 1;
        }
        if count > 0 {
            self.header.write_pos[face].store(position, Ordering::Release);
        }
        Ok(count)
    }

    /// Plan one pending operation. `None` means the previous switch has not
    /// been acknowledged or its position cannot advance yet.
    pub fn begin_switch(
        &self,
        margin: u64,
        head_len: usize,
    ) -> Result<Option<SwitchPlan<'a>>, ProtocolError> {
        if head_len > self.capacity() {
            return Err(ProtocolError::HeadOutsideCapacity);
        }
        let previous = self.header.switch.load(Ordering::Acquire);
        let (old_face, old_pos) = decode_switch(previous);
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        let ack = self.header.ack_switch.load(Ordering::Acquire);
        if ack != previous || read_pos < old_pos {
            return Ok(None);
        }
        let old_end = self.header.write_pos[old_face].load(Ordering::Acquire);
        if old_end < read_pos {
            return Ok(None);
        }
        let want = read_pos
            .checked_add(margin)
            .ok_or(ProtocolError::PositionOverflow)?;
        let position = want.min(old_end);
        if previous != 0 && position <= old_pos {
            return Ok(None);
        }
        let head_end = position
            .checked_add(head_len as u64)
            .filter(|end| *end <= POSITION_MASK)
            .ok_or(ProtocolError::PositionOverflow)?;
        let cap_end = read_pos
            .checked_add(self.capacity() as u64)
            .filter(|end| *end <= POSITION_MASK)
            .ok_or(ProtocolError::PositionOverflow)?;
        if head_end > cap_end {
            return Err(ProtocolError::HeadOutsideCapacity);
        }
        let face = 1 - old_face;
        Ok(Some(SwitchPlan {
            owner: self.header,
            previous,
            next: encode_switch(face, position)?,
            face,
            position,
            head_end,
        }))
    }

    /// Fill the unused face only after `begin_switch` observed both the full
    /// acknowledgement and `read_pos >= switch_pos`. Samples precede the
    /// Release publication of that face's `write_pos`.
    pub fn write_switch_head(
        &self,
        plan: &SwitchPlan<'_>,
        frames: &[[f32; 2]],
    ) -> Result<(), ProtocolError> {
        if !std::ptr::eq(plan.owner, self.header) {
            return Err(ProtocolError::WrongStream);
        }
        if self.header.switch.load(Ordering::Acquire) != plan.previous {
            return Err(ProtocolError::StaleSwitch);
        }
        if plan.head_end.checked_sub(plan.position) != Some(frames.len() as u64) {
            return Err(ProtocolError::WrongHeadLength);
        }
        for (index, frame) in frames.iter().enumerate() {
            self.store_frame(plan.face, plan.position + index as u64, *frame);
        }
        self.header.write_pos[plan.face].store(plan.head_end, Ordering::Release);
        Ok(())
    }

    /// Recheck the daemon after writing the head. If it has approached within
    /// one block and the old face still has frames, the caller regenerates a
    /// new plan. At the old face's end, publish rather than wait forever.
    pub fn publish_switch(
        &self,
        plan: &SwitchPlan<'_>,
        block_frames: usize,
    ) -> Result<PublishOutcome, ProtocolError> {
        if !std::ptr::eq(plan.owner, self.header) {
            return Err(ProtocolError::WrongStream);
        }
        if self.header.switch.load(Ordering::Acquire) != plan.previous {
            return Err(ProtocolError::StaleSwitch);
        }
        if self.header.write_pos[plan.face].load(Ordering::Acquire) < plan.head_end {
            return Err(ProtocolError::HeadNotPublished);
        }
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        let (old_face, _) = decode_switch(plan.previous);
        let old_end = self.header.write_pos[old_face].load(Ordering::Acquire);
        let near = read_pos
            .checked_add(block_frames as u64)
            .ok_or(ProtocolError::PositionOverflow)?
            >= plan.position;
        if near && plan.position < old_end {
            self.header.late_switches.fetch_add(1, Ordering::Relaxed);
            return Ok(PublishOutcome::Retry);
        }
        self.header.switch.store(plan.next, Ordering::Release);
        self.header.idle.store(false, Ordering::Release);
        Ok(PublishOutcome::Published)
    }

    /// Lets the daemon pass, as silence, what it has not read of a stream that was given up while
    /// it played. The switch that waits there would keep every later one from being published
    /// (root ADR 0266). Does nothing when the stream plays or everything has been read.
    pub fn silence_unread(&self) {
        if !self.header.idle.load(Ordering::Acquire) {
            return;
        }
        let (face, switch_pos) = decode_switch(self.header.switch.load(Ordering::Acquire));
        let read_pos = self.header.read_pos.load(Ordering::Acquire);
        let end = self.header.write_pos[face].load(Ordering::Acquire);
        if read_pos >= end {
            return;
        }
        for position in read_pos..end {
            let side = if position < switch_pos {
                1 - face
            } else {
                face
            };
            self.store_frame(side, position, [0.0; 2]);
        }
        self.header.idle.store(false, Ordering::Release);
    }

    /// Mark a stopped stream idle. A later operation must build and publish a
    /// new head before setting it active again.
    pub fn mark_idle(&self) {
        self.header.idle.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_shm::StreamRegion;
    use std::sync::atomic::Ordering;

    #[test]
    fn adr0262_idle_block_is_silent_without_underrun() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        let mut state = ReadState::default();
        let mut out = [[7.0, 7.0]; 16];
        let result = stream.read_block(&mut out, &mut state);
        assert_eq!(
            result,
            ReadResult {
                frames_read: 0,
                frames_missing: 0,
                idle: true
            }
        );
        assert!(out.iter().all(|frame| *frame == [0.0, 0.0]));
        assert_eq!(stream.header.read_pos.load(Ordering::Acquire), 0);
        assert_eq!(stream.header.underruns.load(Ordering::Acquire), 0);
    }

    #[test]
    fn adr0262_i5_block_takes_each_side_of_switch_from_one_face() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        for pos in 0..2 {
            stream.store_frame(0, pos, [1.0, 1.0]);
        }
        for pos in 2..4 {
            stream.store_frame(1, pos, [2.0, 2.0]);
        }
        stream.header.write_pos[0].store(2, Ordering::Release);
        stream.header.write_pos[1].store(4, Ordering::Release);
        let word = encode_switch(1, 2).unwrap();
        stream.header.switch.store(word, Ordering::Release);
        stream.header.idle.store(false, Ordering::Release);
        let mut state = ReadState {
            phase: FadePhase::Steady,
            ..ReadState::default()
        };
        let mut out = [[0.0; 2]; 4];
        let result = stream.read_block(&mut out, &mut state);
        assert_eq!(result.frames_read, 4);
        assert_eq!(out[0], out[1]);
        assert_eq!(out[2], out[3]);
        assert!(out[0][0] < out[2][0]);
        assert_eq!(stream.header.read_pos.load(Ordering::Acquire), 4);
        assert_eq!(stream.header.ack_switch.load(Ordering::Acquire), word);
    }

    #[test]
    fn adr0267_i2_active_face_stops_at_capacity() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        stream.header.idle.store(false, Ordering::Release);
        stream.header.write_pos[0].store(stream.capacity() as u64 - 1, Ordering::Release);
        let frames = [[1.0, 2.0]; 2];
        assert_eq!(stream.write_current(&frames).unwrap(), 1);
        assert_eq!(stream.write_current(&frames).unwrap(), 0);
        assert_eq!(
            stream.header.write_pos[0].load(Ordering::Acquire),
            stream.capacity() as u64
        );
    }

    #[test]
    fn adr0266_i1_reader_acknowledges_finished_block() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        let plan = stream.begin_switch(480, 2).unwrap().unwrap();
        stream.write_switch_head(&plan, &[[1.0, 1.0]; 2]).unwrap();
        assert_eq!(
            stream.publish_switch(&plan, 128).unwrap(),
            PublishOutcome::Published
        );
        assert!(stream.begin_switch(480, 2).unwrap().is_none());
        let mut state = ReadState::default();
        let mut out = [[0.0; 2]; 2];
        stream.read_block(&mut out, &mut state);
        assert!(stream.begin_switch(480, 2).unwrap().is_some());
    }

    #[test]
    fn adr0262_underrun_fades_out_and_recovers_in_240_frames() {
        let mut state = ReadState {
            phase: FadePhase::Steady,
            last_output: [1.0, 1.0],
            ..ReadState::default()
        };
        let first_missing = state.missing_frame();
        assert!(first_missing[0] < 1.0 && first_missing[0] > 0.0);
        for _ in 1..FADE_FRAMES {
            state.missing_frame();
        }
        assert_eq!(state.last_output, [0.0, 0.0]);
        let first_present = state.present_frame([1.0, 1.0]);
        assert_eq!(first_present, [1.0 / FADE_FRAMES as f32; 2]);
        for _ in 1..FADE_FRAMES {
            state.present_frame([1.0, 1.0]);
        }
        assert_eq!(state.last_output, [1.0, 1.0]);
    }

    #[test]
    fn adr0266_i2_switch_uses_written_frames_only() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        stream.header.idle.store(false, Ordering::Release);
        for position in 0..3 {
            stream.store_frame(0, position, [1.0; 2]);
        }
        stream.header.write_pos[0].store(3, Ordering::Release);
        let plan = stream.begin_switch(100, 1).unwrap().unwrap();
        assert_eq!(plan.position, 3);
        stream.write_switch_head(&plan, &[[2.0; 2]]).unwrap();
        assert_eq!(
            stream.publish_switch(&plan, 128).unwrap(),
            PublishOutcome::Published
        );
        let mut state = ReadState {
            phase: FadePhase::Steady,
            ..ReadState::default()
        };
        let mut out = [[0.0; 2]; 4];
        assert_eq!(stream.read_block(&mut out, &mut state).frames_read, 4);
        assert_eq!(out, [[1.0; 2], [1.0; 2], [1.0; 2], [2.0; 2]]);
    }

    #[test]
    fn adr0267_i1_old_face_waits_for_exact_ack() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        let first = stream.begin_switch(0, 1).unwrap().unwrap();
        stream.write_switch_head(&first, &[[1.0; 2]]).unwrap();
        assert_eq!(
            stream.publish_switch(&first, 1).unwrap(),
            PublishOutcome::Published
        );
        assert!(stream.begin_switch(1, 1).unwrap().is_none());
        stream.header.read_pos.store(1, Ordering::Release);
        assert!(stream.begin_switch(1, 1).unwrap().is_none());
        stream
            .header
            .ack_switch
            .store(first.next, Ordering::Release);
        assert!(stream.begin_switch(1, 1).unwrap().is_some());
    }

    #[test]
    fn late_switch_counts_clipped_start_only_once() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        stream.header.read_pos.store(3, Ordering::Release);
        stream.store_frame(1, 3, [1.0; 2]);
        stream.header.write_pos[1].store(4, Ordering::Release);
        stream
            .header
            .switch
            .store(encode_switch(1, 2).unwrap(), Ordering::Release);
        stream.header.idle.store(false, Ordering::Release);
        let mut state = ReadState::default();
        stream.read_block(&mut [[0.0; 2]; 1], &mut state);
        stream.read_block(&mut [[0.0; 2]; 1], &mut state);
        assert_eq!(stream.header.clipped_starts.load(Ordering::Acquire), 1);
    }

    #[test]
    fn missing_frames_do_not_advance_read_position() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        stream.header.idle.store(false, Ordering::Release);
        stream.store_frame(0, 0, [1.0; 2]);
        stream.header.write_pos[0].store(1, Ordering::Release);
        let mut state = ReadState::default();
        let result = stream.read_block(&mut [[0.0; 2]; 3], &mut state);
        assert_eq!(
            result,
            ReadResult {
                frames_read: 1,
                frames_missing: 2,
                idle: false
            }
        );
        assert_eq!(stream.header.read_pos.load(Ordering::Acquire), 1);
        assert_eq!(stream.header.underruns.load(Ordering::Acquire), 2);
    }

    #[test]
    fn late_head_retries_at_one_block_boundary() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        stream.header.write_pos[0].store(4, Ordering::Release);
        let plan = stream.begin_switch(2, 1).unwrap().unwrap();
        assert_eq!(plan.position, 2);
        stream.write_switch_head(&plan, &[[1.0; 2]]).unwrap();
        stream.header.read_pos.store(1, Ordering::Release);
        assert_eq!(
            stream.publish_switch(&plan, 1).unwrap(),
            PublishOutcome::Retry
        );
        assert_eq!(stream.header.switch.load(Ordering::Acquire), 0);
        assert_eq!(stream.header.late_switches.load(Ordering::Acquire), 1);
    }

    #[test]
    fn stale_current_position_requires_regeneration() {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        stream.header.idle.store(false, Ordering::Release);
        stream.header.read_pos.store(3, Ordering::Release);
        stream.header.write_pos[0].store(1, Ordering::Release);
        assert_eq!(
            stream.write_current(&[[1.0; 2]]),
            Err(ProtocolError::StalePosition)
        );
        assert_eq!(stream.header.write_pos[0].load(Ordering::Acquire), 3);
    }

    #[test]
    fn switch_plan_cannot_write_another_stream() {
        let region = StreamRegion::create().unwrap();
        let first = region.stream(0).unwrap();
        let second = region.stream(1).unwrap();
        let plan = first.begin_switch(0, 1).unwrap().unwrap();
        assert_eq!(
            second.write_switch_head(&plan, &[[1.0; 2]]),
            Err(ProtocolError::WrongStream)
        );
        assert_eq!(
            second.publish_switch(&plan, 1),
            Err(ProtocolError::WrongStream)
        );
    }
}
