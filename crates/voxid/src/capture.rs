//! Lock-free SPSC capture bridge between OS audio callbacks and `AudioEngineRuntime` (ADR 0013).
//!
//! Producers (CoreAudio IOProc / PipeWire `process` callbacks) write into preallocated
//! [`OwnedSharedRing`] slots, resampling on the producer side when the source sample rate
//! differs from 48,000 Hz. The audio thread consumes frames non-blockingly with zero heap
//! allocations and zero locks.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::backend::ring::OwnedSharedRing;
use crate::backend::{DeviceLifecycleState, SAMPLE_RATE_HZ};
use crate::engine::AudioEngineRuntime;
use crate::mixer::StereoFrame;

/// Maximum number of input slots supported without dynamic slice-table allocation.
const MAX_CAPTURE_SLOTS: usize = 32;

/// Maximum number of frames handled per OS audio callback without heap allocation.
pub const MAX_CAPTURE_FRAMES: usize = 4096;

/// Configuration for a single preallocated capture slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureSlotConfig {
    pub id: String,
    pub source_sample_rate_hz: u32,
    pub ring_capacity_frames: usize,
}

impl CaptureSlotConfig {
    /// Creates a new capture slot configuration.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        source_sample_rate_hz: u32,
        ring_capacity_frames: usize,
    ) -> Self {
        Self {
            id: id.into(),
            source_sample_rate_hz: source_sample_rate_hz.max(1),
            ring_capacity_frames: ring_capacity_frames.max(64),
        }
    }
}

/// Producer handle used by OS capture callbacks (single-producer thread).
pub struct CaptureProducer {
    ring: Arc<OwnedSharedRing>,
    source_sample_rate_hz: u32,
    phase: Cell<f64>,
    prev_frame: Cell<StereoFrame>,
}

impl CaptureProducer {
    /// Updates the expected source sample rate before the OS callback starts.
    pub fn set_source_sample_rate_hz(&mut self, rate_hz: u32) {
        self.source_sample_rate_hz = rate_hz.max(1);
    }

    /// Pushes interleaved stereo frames into the SPSC ring buffer.
    ///
    /// When `source_sample_rate_hz != 48_000`, performs linear resampling into a
    /// stack-allocated buffer before writing to the ring.
    pub fn push_stereo_frames(&self, frames: &[StereoFrame]) -> usize {
        if frames.is_empty() {
            return 0;
        }
        let view = self.ring.as_view();
        if !view.header().peer_alive.load(Ordering::Acquire) {
            return 0;
        }
        view.header().active.store(true, Ordering::Release);

        if self.source_sample_rate_hz == SAMPLE_RATE_HZ {
            let mut total = 0;
            let mut chunk_buf = [0.0_f32; 512];
            for chunk in frames.chunks(256) {
                for (i, &[l, r]) in chunk.iter().enumerate() {
                    chunk_buf[i * 2] = if l.is_finite() { l } else { 0.0 };
                    chunk_buf[i * 2 + 1] = if r.is_finite() { r } else { 0.0 };
                }
                total += view.write_frames(&chunk_buf[..chunk.len() * 2]);
            }
            return total;
        }

        // Resample on the producer side into 48 kHz using stack storage.
        let step = f64::from(self.source_sample_rate_hz) / f64::from(SAMPLE_RATE_HZ);
        let mut phase = self.phase.get();
        let mut prev = self.prev_frame.get();
        let mut out_buf = [0.0_f32; 512];
        let mut out_frames = 0usize;
        let mut total_written = 0usize;

        while (phase as usize) < frames.len() {
            let idx = phase as usize;
            let frac = (phase - (idx as f64)) as f32;
            let a = if idx == 0 { prev } else { frames[idx - 1] };
            let b = frames[idx];
            let l = a[0] + (b[0] - a[0]) * frac;
            let r = a[1] + (b[1] - a[1]) * frac;
            out_buf[out_frames * 2] = if l.is_finite() { l } else { 0.0 };
            out_buf[out_frames * 2 + 1] = if r.is_finite() { r } else { 0.0 };
            out_frames += 1;

            if out_frames == 256 {
                total_written += view.write_frames(&out_buf);
                out_frames = 0;
            }
            phase += step;
        }

        if out_frames > 0 {
            total_written += view.write_frames(&out_buf[..out_frames * 2]);
        }

        if let Some(&last) = frames.last() {
            prev = last;
        }
        self.phase.set(phase - (frames.len() as f64));
        self.prev_frame.set(prev);
        total_written
    }

    /// Pushes interleaved PCM frames of `channels` (1 = mono duplicated to stereo,
    /// 2 = stereo, 3+ = first 2 channels) into the SPSC ring buffer without allocating.
    pub fn push_interleaved_frames(&self, samples: &[f32], channels: u16) -> usize {
        let ch = usize::from(channels);
        if ch == 0 || samples.len() < ch {
            return 0;
        }
        let total_frames = samples.len() / ch;
        let mut stereo_buf: [StereoFrame; 256] = [[0.0, 0.0]; 256];
        let mut written = 0usize;
        let mut offset = 0usize;

        while offset < total_frames {
            let chunk = (total_frames - offset).min(256);
            for (i, dst) in stereo_buf[..chunk].iter_mut().enumerate() {
                let base = (offset + i) * ch;
                let l = samples[base];
                let r = if ch == 1 { l } else { samples[base + 1] };
                *dst = [
                    if l.is_finite() { l } else { 0.0 },
                    if r.is_finite() { r } else { 0.0 },
                ];
            }
            written += self.push_stereo_frames(&stereo_buf[..chunk]);
            offset += chunk;
        }
        written
    }

    /// Marks the capture source as disconnected or terminated (`DeviceLifecycleState::Faulted`).
    pub fn mark_faulted(&self) {
        let view = self.ring.as_view();
        view.header().peer_alive.store(false, Ordering::Release);
        view.header().active.store(false, Ordering::Release);
    }
}

struct CaptureSlot {
    _id: String,
    source_sample_rate_hz: u32,
    ring: Arc<OwnedSharedRing>,
    read_scratch: Vec<f32>,
    stereo_scratch: Vec<StereoFrame>,
    state: DeviceLifecycleState,
}

/// Preallocated pool of SPSC capture bridges consumed on the audio thread.
pub struct CaptureBridgePool {
    slots: Vec<CaptureSlot>,
    max_block_frames: usize,
}

impl CaptureBridgePool {
    /// Allocates all SPSC ring buffers and scratch buffers up front.
    #[must_use]
    pub fn new(configs: &[CaptureSlotConfig], max_block_frames: usize) -> Self {
        let cap_frames = max_block_frames.max(1);
        let slots = configs
            .iter()
            .take(MAX_CAPTURE_SLOTS)
            .map(|cfg| {
                let ring = Arc::new(OwnedSharedRing::new(cfg.ring_capacity_frames));
                ring.reset(true);
                CaptureSlot {
                    _id: cfg.id.clone(),
                    source_sample_rate_hz: cfg.source_sample_rate_hz,
                    ring,
                    read_scratch: vec![0.0_f32; cap_frames * 2],
                    stereo_scratch: vec![[0.0, 0.0]; cap_frames],
                    state: DeviceLifecycleState::Enabled,
                }
            })
            .collect();

        Self {
            slots,
            max_block_frames: cap_frames,
        }
    }

    /// Returns a producer handle for slot `index`.
    #[must_use]
    pub fn producer(&self, index: usize) -> Option<CaptureProducer> {
        self.slots.get(index).map(|slot| CaptureProducer {
            ring: Arc::clone(&slot.ring),
            source_sample_rate_hz: slot.source_sample_rate_hz,
            phase: Cell::new(0.0),
            prev_frame: Cell::new([0.0, 0.0]),
        })
    }

    /// Returns the lifecycle state observed for slot `index`.
    #[must_use]
    pub fn slot_state(&self, index: usize) -> Option<DeviceLifecycleState> {
        self.slots.get(index).map(|s| s.state)
    }

    /// Returns the most recently consumed stereo slice for slot `index`.
    #[must_use]
    pub fn last_read_slice(&self, index: usize) -> &[StereoFrame] {
        self.slots
            .get(index)
            .map_or(&[], |s| s.stereo_scratch.as_slice())
    }

    /// Returns total xruns observed across all capture slots.
    #[must_use]
    pub fn xrun_count(&self) -> u64 {
        self.slots
            .iter()
            .map(|s| s.ring.as_view().header().xrun_count.load(Ordering::Relaxed))
            .sum()
    }

    /// Returns the number of configured capture slots.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Consumes `frames` from non-direct capture slots, supplies `direct_input` to any
    /// slot marked `true` in `direct_slots`, and runs `graph.process_block` without
    /// allocating or locking.
    pub fn process_graph_block_with_direct(
        &mut self,
        graph: &mut crate::engine::AudioGraph,
        direct_slots: &[bool],
        direct_input: Option<&[StereoFrame]>,
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        let n = frames.min(self.max_block_frames).min(monitor.len());
        let sample_len = n * 2;

        for (i, slot) in self.slots.iter_mut().enumerate() {
            if direct_slots.get(i).copied().unwrap_or(false) && direct_input.is_some() {
                slot.state = DeviceLifecycleState::Enabled;
                continue;
            }
            let view = slot.ring.as_view();
            if !view.header().peer_alive.load(Ordering::Acquire) {
                slot.state = DeviceLifecycleState::Faulted;
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                continue;
            }
            let _read = view.read_frames(&mut slot.read_scratch[..sample_len]);
            for f in 0..n {
                slot.stereo_scratch[f] = [slot.read_scratch[f * 2], slot.read_scratch[f * 2 + 1]];
            }
            slot.state = DeviceLifecycleState::Enabled;
        }

        let mut slice_refs: [&[StereoFrame]; MAX_CAPTURE_SLOTS] = [&[]; MAX_CAPTURE_SLOTS];
        let count = self.slots.len().min(MAX_CAPTURE_SLOTS);
        for (i, slot) in self.slots.iter().take(count).enumerate() {
            if direct_slots.get(i).copied().unwrap_or(false)
                && let Some(direct) = direct_input
                && direct.len() >= n
            {
                slice_refs[i] = &direct[..n];
            } else {
                slice_refs[i] = &slot.stereo_scratch[..n];
            }
        }

        graph.process_block(&slice_refs[..count], outputs, monitor, n)
    }

    /// Consumes `frames` from all capture slots without allocating or locking,
    /// then runs `graph.process_block`.
    pub fn process_graph_block(
        &mut self,
        graph: &mut crate::engine::AudioGraph,
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        self.process_graph_block_with_direct(graph, &[], None, outputs, monitor, frames)
    }

    /// Consumes `frames` from all capture slots without allocating or locking,
    /// then runs `runtime.process_block`.
    pub fn process_runtime_block(
        &mut self,
        runtime: &mut AudioEngineRuntime,
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        let n = frames.min(self.max_block_frames).min(monitor.len());
        let sample_len = n * 2;

        for slot in &mut self.slots {
            let view = slot.ring.as_view();
            if !view.header().peer_alive.load(Ordering::Acquire) {
                slot.state = DeviceLifecycleState::Faulted;
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                continue;
            }
            let _read = view.read_frames(&mut slot.read_scratch[..sample_len]);
            for f in 0..n {
                slot.stereo_scratch[f] = [slot.read_scratch[f * 2], slot.read_scratch[f * 2 + 1]];
            }
            slot.state = DeviceLifecycleState::Enabled;
        }

        let mut slice_refs: [&[StereoFrame]; MAX_CAPTURE_SLOTS] = [&[]; MAX_CAPTURE_SLOTS];
        let count = self.slots.len().min(MAX_CAPTURE_SLOTS);
        for (i, slot) in self.slots.iter().take(count).enumerate() {
            slice_refs[i] = &slot.stereo_scratch[..n];
        }

        runtime.process_block(&slice_refs[..count], outputs, monitor, n)
    }
}
