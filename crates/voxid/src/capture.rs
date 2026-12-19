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
use crate::engine::smoothing::{
    SmoothedParam, smoothing_samples_for_rate, startup_fade_samples_for_rate,
};
use crate::mixer::StereoFrame;

/// Maximum number of input slots supported without dynamic slice-table allocation.
const MAX_CAPTURE_SLOTS: usize = 32;

/// Maximum number of frames handled per OS audio callback without heap allocation.
pub const MAX_CAPTURE_FRAMES: usize = 4096;

/// Default upper cap for `AsrcConfig::for_block_frames` target fill (5.33 ms at 48 kHz).
pub const DEFAULT_MAX_TARGET_FILL_FRAMES: usize = 256;

/// Maximum expected CoreAudio capture burst size in frames (ADR 0134).
pub const DEFAULT_MAX_CAPTURE_BURST: usize = 512;

/// Maximum frames to wait for initial capture ring priming before timing out (100 ms at 48 kHz).
const MAX_PRIME_WAIT_FRAMES: usize = 4800;

/// Adaptive sample rate conversion (ASRC) control parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AsrcConfig {
    /// Whether ASRC is enabled (default: `true`).
    pub enabled: bool,
    /// Target ring fill level in frames (default: `2 * block_frames`).
    pub target_fill_frames: usize,
    /// High-watermark threshold that triggers excess frame discard (default: `target_fill_frames + 2 * block_frames`).
    pub high_watermark_frames: usize,
    /// Sawtooth midpoint offset added to `target_fill_frames` in PI fill-error calculation
    /// when `output_block_frames > input_block_frames` (ADR 0123).
    pub sawtooth_offset_frames: usize,
    /// EMA smoothing factor for fill-level error (default: `0.05`).
    pub ema_alpha: f64,
    /// Proportional gain for PI controller (default: `1.0e-6`).
    pub kp: f64,
    /// Integral gain for PI controller (default: `2.0e-8`).
    pub ki: f64,
    /// Maximum absolute integral accumulator for anti-windup (default: `25_000.0`).
    pub max_integral: f64,
    /// Maximum absolute rate adjustment (default: `0.0005` = ±0.05%).
    pub max_rate_adjust: f64,
}

impl AsrcConfig {
    /// Builds a safe default ASRC configuration from `block_frames` and `ring_capacity_frames`.
    #[must_use]
    pub fn for_block_frames(block_frames: usize, ring_capacity_frames: usize) -> Self {
        Self::for_io_block_frames(block_frames, block_frames, ring_capacity_frames)
    }

    /// Builds an ASRC configuration with decoupled input/output block sizes (ADR 0123).
    #[must_use]
    pub fn for_io_block_frames(
        input_block_frames: usize,
        output_block_frames: usize,
        ring_capacity_frames: usize,
    ) -> Self {
        let in_block = input_block_frames.max(1);
        let out_block = output_block_frames.max(in_block);
        let cap = ring_capacity_frames.max(2);
        let max_target = (cap / 2).max(1);
        let target_fill_frames = in_block
            .min(DEFAULT_MAX_TARGET_FILL_FRAMES)
            .clamp(1, max_target);
        let burst_margin = DEFAULT_MAX_CAPTURE_BURST
            .saturating_mul(2)
            .saturating_add(1);
        let min_high_watermark = target_fill_frames
            .saturating_add(out_block)
            .saturating_add(in_block.saturating_mul(2))
            .max(target_fill_frames.saturating_add(burst_margin));
        let high_watermark_frames = min_high_watermark.clamp(target_fill_frames, cap);
        let sawtooth_offset_frames = out_block.saturating_sub(in_block) / 2;
        Self {
            enabled: true,
            target_fill_frames,
            high_watermark_frames,
            sawtooth_offset_frames,
            ..Self::for_block_frames_with_multiplier(in_block, cap, 1)
        }
    }

    /// Builds an ASRC configuration with an explicit target-fill multiplier (ADR 0108).
    #[must_use]
    pub fn for_block_frames_with_multiplier(
        block_frames: usize,
        ring_capacity_frames: usize,
        target_fill_multiplier: usize,
    ) -> Self {
        let block = block_frames.max(1);
        let cap = ring_capacity_frames.max(2);
        let mult = target_fill_multiplier.max(1);
        let max_target = cap / 2;
        let min_target = block.min(max_target);
        let target_fill_frames = block.saturating_mul(mult).clamp(min_target, max_target);
        let high_watermark_frames = target_fill_frames
            .saturating_add(block)
            .clamp(target_fill_frames, cap);
        Self {
            enabled: true,
            target_fill_frames,
            high_watermark_frames,
            sawtooth_offset_frames: 0,
            ema_alpha: 0.05,
            kp: 1.0e-6,
            ki: 2.0e-8,
            max_integral: 25_000.0,
            max_rate_adjust: 0.0005,
        }
    }

    /// Overrides `target_fill_frames` and adjusts `high_watermark_frames` safely within `ring_capacity_frames`.
    #[must_use]
    pub fn with_target_fill_frames(
        mut self,
        target_fill_frames: usize,
        block_frames: usize,
        ring_capacity_frames: usize,
    ) -> Self {
        let block = block_frames.max(1);
        let cap = ring_capacity_frames.max(2);
        let max_target = cap / 2;
        self.target_fill_frames = target_fill_frames.clamp(1, max_target.max(1));
        self.high_watermark_frames = self
            .target_fill_frames
            .saturating_add(block)
            .clamp(self.target_fill_frames, cap);
        self
    }
}

impl Default for AsrcConfig {
    fn default() -> Self {
        Self::for_block_frames(128, 2048)
    }
}

/// Configuration for a single preallocated capture slot.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureSlotConfig {
    pub id: String,
    pub source_sample_rate_hz: u32,
    pub ring_capacity_frames: usize,
    pub asrc: AsrcConfig,
    pub enabled: bool,
    pub startup_fade: bool,
    pub prime_wait: bool,
}

impl CaptureSlotConfig {
    /// Creates a new capture slot configuration with default ASRC settings.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        source_sample_rate_hz: u32,
        ring_capacity_frames: usize,
    ) -> Self {
        let cap = ring_capacity_frames.max(64);
        Self {
            id: id.into(),
            source_sample_rate_hz: source_sample_rate_hz.max(1),
            ring_capacity_frames: cap,
            asrc: AsrcConfig::for_block_frames(128, cap),
            enabled: true,
            startup_fade: false,
            prime_wait: false,
        }
    }

    /// Creates a new capture slot configuration with explicit ASRC settings.
    #[must_use]
    pub fn with_asrc(
        id: impl Into<String>,
        source_sample_rate_hz: u32,
        ring_capacity_frames: usize,
        asrc: AsrcConfig,
    ) -> Self {
        Self {
            id: id.into(),
            source_sample_rate_hz: source_sample_rate_hz.max(1),
            ring_capacity_frames: ring_capacity_frames.max(64),
            asrc,
            enabled: true,
            startup_fade: false,
            prime_wait: false,
        }
    }

    /// Sets whether the input slot is enabled (ADR 0140).
    #[must_use]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Sets whether the capture producer applies a startup fade-in (ADR 0134, ADR 0140).
    #[must_use]
    pub const fn with_startup_fade(mut self, startup_fade: bool) -> Self {
        self.startup_fade = startup_fade;
        self
    }

    /// Sets whether the capture pool waits for ring priming and fades in (ADR 0134, ADR 0140).
    #[must_use]
    pub const fn with_prime_wait(mut self, prime_wait: bool) -> Self {
        self.prime_wait = prime_wait;
        self
    }
}

/// Producer handle used by OS capture callbacks (single-producer thread).
#[derive(Clone)]
pub struct CaptureProducer {
    ring: Arc<OwnedSharedRing>,
    source_sample_rate_hz: u32,
    asrc: AsrcConfig,
    phase: Cell<f64>,
    prev_frame: Cell<StereoFrame>,
    has_prev: Cell<bool>,
    smoothed_error: Cell<f64>,
    integral: Cell<f64>,
    rate_adjust: Cell<f64>,
    last_xrun_count: Cell<u64>,
    startup_fade: Cell<SmoothedParam>,
}

impl CaptureProducer {
    /// Updates the expected source sample rate before the OS callback starts.
    pub fn set_source_sample_rate_hz(&mut self, rate_hz: u32) {
        self.source_sample_rate_hz = rate_hz.max(1);
    }

    /// Returns the current ASRC fractional rate adjustment (`[-max_rate_adjust, +max_rate_adjust]`).
    #[must_use]
    pub fn current_rate_adjust(&self) -> f64 {
        self.rate_adjust.get()
    }

    fn update_rate_adjust(&self, view: &crate::backend::ring::SharedRing<'_>) -> f64 {
        let current_xrun = view.header().xrun_count.load(Ordering::Relaxed);
        if current_xrun != self.last_xrun_count.get() {
            self.last_xrun_count.set(current_xrun);
            self.smoothed_error.set(0.0);
            self.integral.set(0.0);
        }

        let fill_frames = view.available_frames();
        let pi_target_frames = self
            .asrc
            .target_fill_frames
            .saturating_add(self.asrc.sawtooth_offset_frames);
        let error = (fill_frames as f64) - (pi_target_frames as f64);
        let alpha = self.asrc.ema_alpha.clamp(0.0, 1.0);
        let smoothed = alpha * error + (1.0 - alpha) * self.smoothed_error.get();
        self.smoothed_error.set(smoothed);

        let max_int = self.asrc.max_integral.abs();
        let integral = (self.integral.get() + smoothed).clamp(-max_int, max_int);
        self.integral.set(integral);

        let raw_adjust = self.asrc.kp * smoothed + self.asrc.ki * integral;
        let max_adj = self.asrc.max_rate_adjust.abs();
        let rate_adjust = raw_adjust.clamp(-max_adj, max_adj);
        self.rate_adjust.set(rate_adjust);
        rate_adjust
    }

    /// Pushes interleaved stereo frames into the SPSC ring buffer.
    ///
    /// When ASRC is enabled or `source_sample_rate_hz != 48_000`, performs linear resampling
    /// with adaptive step control into a stack-allocated buffer before writing to the ring.
    pub fn push_stereo_frames(&self, frames: &[StereoFrame]) -> usize {
        if frames.is_empty() {
            return 0;
        }
        let view = self.ring.as_view();
        if !view.header().peer_alive.load(Ordering::Acquire) {
            return 0;
        }
        view.header().active.store(true, Ordering::Release);

        let nominal_step = f64::from(self.source_sample_rate_hz) / f64::from(SAMPLE_RATE_HZ);
        let mut fade = self.startup_fade.get();
        let step = if self.asrc.enabled {
            let rate_adjust = self.update_rate_adjust(&view);
            nominal_step * (1.0 + rate_adjust)
        } else {
            if self.source_sample_rate_hz == SAMPLE_RATE_HZ {
                let mut total = 0;
                let mut chunk_buf = [0.0_f32; 512];
                for chunk in frames.chunks(256) {
                    for (i, &[l, r]) in chunk.iter().enumerate() {
                        let gain = if fade.is_settled() {
                            1.0
                        } else {
                            let g = fade.current;
                            let _ = fade.next_sample();
                            g
                        };
                        chunk_buf[i * 2] = if l.is_finite() { l * gain } else { 0.0 };
                        chunk_buf[i * 2 + 1] = if r.is_finite() { r * gain } else { 0.0 };
                    }
                    total += view.write_frames(&chunk_buf[..chunk.len() * 2]);
                }
                self.startup_fade.set(fade);
                return total;
            }
            nominal_step
        };

        // Resample on the producer side into 48 kHz using stack storage.
        let mut phase = self.phase.get();
        let mut prev = if self.has_prev.get() {
            self.prev_frame.get()
        } else {
            self.has_prev.set(true);
            frames[0]
        };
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
            let gain = if fade.is_settled() {
                1.0
            } else {
                let g = fade.current;
                let _ = fade.next_sample();
                g
            };
            out_buf[out_frames * 2] = if l.is_finite() { l * gain } else { 0.0 };
            out_buf[out_frames * 2 + 1] = if r.is_finite() { r * gain } else { 0.0 };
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
        self.startup_fade.set(fade);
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
    asrc: AsrcConfig,
    enabled: bool,
    startup_fade: bool,
    prime_wait: bool,
    ring: Arc<OwnedSharedRing>,
    read_scratch: Vec<f32>,
    stereo_scratch: Vec<StereoFrame>,
    state: DeviceLifecycleState,
    initialized: bool,
    primed_frames_waited: usize,
    prime_fade: SmoothedParam,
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
                    asrc: cfg.asrc,
                    enabled: cfg.enabled,
                    startup_fade: cfg.startup_fade,
                    prime_wait: cfg.prime_wait,
                    ring,
                    read_scratch: vec![0.0_f32; cap_frames * 2],
                    stereo_scratch: vec![[0.0, 0.0]; cap_frames],
                    state: DeviceLifecycleState::Enabled,
                    initialized: false,
                    primed_frames_waited: 0,
                    prime_fade: SmoothedParam::new(if cfg.asrc.enabled && cfg.prime_wait {
                        0.0
                    } else {
                        1.0
                    }),
                }
            })
            .collect();

        Self {
            slots,
            max_block_frames: cap_frames,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_max_block_frames_for_test(&mut self, max_block_frames: usize) {
        self.max_block_frames = max_block_frames;
    }

    /// Returns a producer handle for slot `index`.
    #[must_use]
    pub fn producer(&self, index: usize) -> Option<CaptureProducer> {
        self.slots.get(index).map(|slot| {
            let startup_fade = if slot.startup_fade {
                let mut fade = SmoothedParam::new(0.0);
                fade.set_target(1.0, startup_fade_samples_for_rate(SAMPLE_RATE_HZ));
                fade
            } else {
                SmoothedParam::new(1.0)
            };
            CaptureProducer {
                ring: Arc::clone(&slot.ring),
                source_sample_rate_hz: slot.source_sample_rate_hz,
                asrc: slot.asrc,
                phase: Cell::new(0.0),
                prev_frame: Cell::new([0.0, 0.0]),
                has_prev: Cell::new(false),
                smoothed_error: Cell::new(0.0),
                integral: Cell::new(0.0),
                rate_adjust: Cell::new(0.0),
                last_xrun_count: Cell::new(0),
                startup_fade: Cell::new(startup_fade),
            }
        })
    }

    /// Returns the lifecycle state observed for slot `index`.
    #[must_use]
    pub fn slot_state(&self, index: usize) -> Option<DeviceLifecycleState> {
        self.slots.get(index).map(|s| s.state)
    }

    /// Returns the maximum target ASRC fill frames across active non-direct slots (ADR 0108, ADR 0140).
    #[must_use]
    pub fn asrc_buffer_frames(&self, direct_slots: &[bool]) -> u32 {
        let frames = self
            .slots
            .iter()
            .enumerate()
            .filter(|(idx, slot)| {
                slot.enabled
                    && slot.asrc.enabled
                    && !direct_slots.get(*idx).copied().unwrap_or(false)
            })
            .map(|(_, slot)| slot.asrc.target_fill_frames)
            .max()
            .unwrap_or(0);
        u32::try_from(frames).unwrap_or(u32::MAX)
    }

    /// Returns the number of readable frames currently buffered in slot `index`.
    #[must_use]
    pub fn slot_available_frames(&self, index: usize) -> Option<usize> {
        self.slots
            .get(index)
            .map(|s| s.ring.as_view().available_frames())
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

    fn consume_slots(&mut self, n: usize, direct_slots: &[bool], has_direct: bool) {
        let sample_len = n * 2;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if has_direct && direct_slots.get(i).copied().unwrap_or(false) {
                slot.state = DeviceLifecycleState::Enabled;
                continue;
            }
            let view = slot.ring.as_view();
            if !view.header().peer_alive.load(Ordering::Acquire) {
                slot.state = DeviceLifecycleState::Faulted;
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                continue;
            }
            if !slot.initialized {
                if slot.asrc.enabled {
                    let target_before_read = slot.asrc.target_fill_frames.saturating_add(n);
                    let avail = view.available_frames();
                    if slot.prime_wait
                        && avail < target_before_read
                        && slot.primed_frames_waited < MAX_PRIME_WAIT_FRAMES
                    {
                        slot.primed_frames_waited = slot.primed_frames_waited.saturating_add(n);
                        slot.stereo_scratch[..n].fill([0.0, 0.0]);
                        slot.state = DeviceLifecycleState::Enabled;
                        continue;
                    }
                    if avail > slot.asrc.high_watermark_frames && avail > target_before_read {
                        view.discard_frames(avail - target_before_read);
                    }
                    slot.initialized = true;
                    if slot.prime_wait {
                        slot.prime_fade = SmoothedParam::new(0.0);
                        slot.prime_fade
                            .set_target(1.0, smoothing_samples_for_rate(SAMPLE_RATE_HZ));
                    } else {
                        slot.prime_fade = SmoothedParam::new(1.0);
                    }
                } else {
                    slot.initialized = true;
                    slot.prime_fade = SmoothedParam::new(1.0);
                }
            } else if slot.asrc.enabled {
                let avail = view.available_frames();
                let target_before_read = slot.asrc.target_fill_frames.saturating_add(n);
                if avail > slot.asrc.high_watermark_frames && avail > target_before_read {
                    view.discard_frames(avail - target_before_read);
                }
            }
            let _read = view.read_frames(&mut slot.read_scratch[..sample_len]);
            for f in 0..n {
                let gain = if slot.prime_fade.is_settled() {
                    1.0
                } else {
                    let g = slot.prime_fade.current;
                    let _ = slot.prime_fade.next_sample();
                    g
                };
                slot.stereo_scratch[f] = [
                    slot.read_scratch[f * 2] * gain,
                    slot.read_scratch[f * 2 + 1] * gain,
                ];
            }
            slot.state = DeviceLifecycleState::Enabled;
        }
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
        let n = frames
            .min(self.max_block_frames)
            .min(monitor.len())
            .min(graph.max_block_frames());
        self.consume_slots(n, direct_slots, direct_input.is_some());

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
    /// then runs `runtime.process_block`.
    pub fn process_runtime_block(
        &mut self,
        runtime: &mut AudioEngineRuntime,
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        let n = frames.min(self.max_block_frames).min(monitor.len());
        self.consume_slots(n, &[], false);

        let mut slice_refs: [&[StereoFrame]; MAX_CAPTURE_SLOTS] = [&[]; MAX_CAPTURE_SLOTS];
        let count = self.slots.len().min(MAX_CAPTURE_SLOTS);
        for (i, slot) in self.slots.iter().take(count).enumerate() {
            slice_refs[i] = &slot.stereo_scratch[..n];
        }

        runtime.process_block(&slice_refs[..count], outputs, monitor, n)
    }
}
