//! Lock-free SPSC capture bridge between OS audio callbacks and `AudioEngineRuntime` (ADR 0013).
//!
//! Producers (CoreAudio IOProc / PipeWire `process` callbacks) write into preallocated
//! [`OwnedSharedRing`] slots, resampling on the producer side when the source sample rate
//! differs from 48,000 Hz. The audio thread consumes frames non-blockingly with zero heap
//! allocations and zero locks.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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

/// Default short crossfade and underrun fade duration in milliseconds (3.0 ms, ADR 0183).
pub const RING_CROSSFADE_MS: f32 = 3.0;

/// Soft-reset attenuation factor applied to ASRC PI state when `xrun_count` changes (ADR 0183).
pub const ASRC_XRUN_SOFT_RESET_FACTOR: f64 = 0.5;

/// Maximum allowed absolute change in `rate_adjust` per `update_rate_adjust` call (±20 ppm, ADR 0183).
pub const ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE: f64 = 2.0e-5;

/// Computes the ring boundary crossfade and fade-out/in length in frames for `sample_rate_hz`.
#[must_use]
pub fn ring_crossfade_samples_for_rate(sample_rate_hz: u32) -> usize {
    ((sample_rate_hz as f32) * RING_CROSSFADE_MS / 1000.0)
        .round()
        .max(1.0) as usize
}

#[cfg(test)]
thread_local! {
    static UPDATE_RATE_ADJUST_CALLS: Cell<usize> = const { Cell::new(0) };
}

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
        Self::for_io_block_frames_inner(
            input_block_frames,
            output_block_frames,
            ring_capacity_frames,
            Some(DEFAULT_MAX_TARGET_FILL_FRAMES),
        )
    }

    /// Builds an ASRC configuration when capture block size matches output block size
    /// without capping `target_fill_frames` at `DEFAULT_MAX_TARGET_FILL_FRAMES` (ADR 0188).
    #[must_use]
    pub fn for_matched_io_block_frames(
        input_block_frames: usize,
        output_block_frames: usize,
        ring_capacity_frames: usize,
    ) -> Self {
        Self::for_io_block_frames_inner(
            input_block_frames,
            output_block_frames,
            ring_capacity_frames,
            None,
        )
    }

    fn for_io_block_frames_inner(
        input_block_frames: usize,
        output_block_frames: usize,
        ring_capacity_frames: usize,
        target_fill_cap: Option<usize>,
    ) -> Self {
        let in_block = input_block_frames.max(1);
        let out_block = output_block_frames.max(in_block);
        let cap = ring_capacity_frames.max(2);
        let max_target = (cap / 2).max(1);
        let raw_target = match target_fill_cap {
            Some(limit) => in_block.min(limit),
            None => in_block,
        };
        let target_fill_frames = raw_target.clamp(1, max_target);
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
    full_output_prime: bool,
    pub uses_capture_ring: bool,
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
            full_output_prime: false,
            uses_capture_ring: true,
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
            full_output_prime: false,
            uses_capture_ring: true,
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

    #[cfg(target_os = "macos")]
    pub(crate) fn set_output_request_priming(&mut self, capacity: usize, asrc: AsrcConfig) {
        self.ring_capacity_frames = capacity;
        self.asrc = asrc;
        self.full_output_prime = true;
    }

    /// Sets whether this input slot is fed through the capture SPSC ring (ADR 0203).
    #[must_use]
    pub const fn with_uses_capture_ring(mut self, uses_capture_ring: bool) -> Self {
        self.uses_capture_ring = uses_capture_ring;
        self
    }
}

/// Producer handle used by OS capture callbacks (single-producer thread).
#[derive(Clone)]
pub struct CaptureProducer {
    ring: Arc<OwnedSharedRing>,
    consumer_ready: Arc<AtomicBool>,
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
        #[cfg(test)]
        UPDATE_RATE_ADJUST_CALLS.with(|c| c.set(c.get().saturating_add(1)));

        let current_xrun = view.header().xrun_count.load(Ordering::Relaxed);
        if current_xrun != self.last_xrun_count.get() {
            self.last_xrun_count.set(current_xrun);
            self.smoothed_error
                .set(self.smoothed_error.get() * ASRC_XRUN_SOFT_RESET_FACTOR);
            self.integral
                .set(self.integral.get() * ASRC_XRUN_SOFT_RESET_FACTOR);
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
        let target_adjust = raw_adjust.clamp(-max_adj, max_adj);
        let prev_adjust = self.rate_adjust.get();
        let delta = (target_adjust - prev_adjust).clamp(
            -ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE,
            ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE,
        );
        let rate_adjust = (prev_adjust + delta).clamp(-max_adj, max_adj);
        self.rate_adjust.set(rate_adjust);
        rate_adjust
    }

    fn compute_step(&self, view: &crate::backend::ring::SharedRing<'_>) -> Option<f64> {
        if self.asrc.enabled {
            let nominal_step = f64::from(self.source_sample_rate_hz) / f64::from(SAMPLE_RATE_HZ);
            let rate_adjust = self.update_rate_adjust(view);
            Some(nominal_step * (1.0 + rate_adjust))
        } else {
            None
        }
    }

    /// Pushes interleaved stereo frames into the SPSC ring buffer.
    ///
    /// When ASRC is enabled or `source_sample_rate_hz != 48_000`, performs linear resampling
    /// with adaptive step control into a stack-allocated buffer before writing to the ring.
    pub fn push_stereo_frames(&self, frames: &[StereoFrame]) -> usize {
        if frames.is_empty() || !self.consumer_ready.load(Ordering::Acquire) {
            return 0;
        }
        let view = self.ring.as_view();
        if !view.header().peer_alive.load(Ordering::Acquire) {
            return 0;
        }
        view.header().active.store(true, Ordering::Release);
        let step = self.compute_step(&view);
        self.push_stereo_frames_with_step(frames, step)
    }

    fn push_stereo_frames_with_step(&self, frames: &[StereoFrame], step: Option<f64>) -> usize {
        if frames.is_empty() {
            return 0;
        }
        let view = self.ring.as_view();
        let mut fade = self.startup_fade.get();
        let step = match step {
            Some(s) => s,
            None if self.source_sample_rate_hz == SAMPLE_RATE_HZ => {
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
            None => f64::from(self.source_sample_rate_hz) / f64::from(SAMPLE_RATE_HZ),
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
        if ch == 0 || samples.len() < ch || !self.consumer_ready.load(Ordering::Acquire) {
            return 0;
        }
        let view = self.ring.as_view();
        if !view.header().peer_alive.load(Ordering::Acquire) {
            return 0;
        }
        view.header().active.store(true, Ordering::Release);
        let step = self.compute_step(&view);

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
            written += self.push_stereo_frames_with_step(&stereo_buf[..chunk], step);
            offset += chunk;
        }
        written
    }

    /// Resets ASRC phase, PI integrator, xrun baseline, `peer_alive`, and startup fade before stream reconnect.
    pub fn reset_for_reconnect(&self, startup_fade: bool) {
        let view = self.ring.as_view();
        self.phase.set(0.0);
        self.prev_frame.set([0.0, 0.0]);
        self.has_prev.set(false);
        self.smoothed_error.set(0.0);
        self.integral.set(0.0);
        self.rate_adjust.set(0.0);
        self.last_xrun_count
            .set(view.header().xrun_count.load(Ordering::Relaxed));
        view.header().peer_alive.store(true, Ordering::Release);
        let fade = if startup_fade {
            let mut param = SmoothedParam::new(0.0);
            param.set_target(1.0, startup_fade_samples_for_rate(SAMPLE_RATE_HZ));
            param
        } else {
            SmoothedParam::new(1.0)
        };
        self.startup_fade.set(fade);
    }

    /// Marks the capture source as disconnected or terminated (`DeviceLifecycleState::Faulted`).
    pub fn mark_faulted(&self) {
        let view = self.ring.as_view();
        view.header().peer_alive.store(false, Ordering::Release);
        view.header().active.store(false, Ordering::Release);
    }
}

pub(crate) struct CaptureSlot {
    _id: String,
    source_sample_rate_hz: u32,
    asrc: AsrcConfig,
    enabled: bool,
    enabled_flag: Arc<AtomicBool>,
    uses_capture_ring: bool,
    has_streamed: bool,
    startup_fade: bool,
    prime_wait: bool,
    full_output_prime: bool,
    ring: Arc<OwnedSharedRing>,
    read_scratch: Vec<f32>,
    stereo_scratch: Vec<StereoFrame>,
    state: DeviceLifecycleState,
    initialized: bool,
    primed_frames_waited: usize,
    prime_fade: SmoothedParam,
    crossfade_frames: usize,
    discard_tail_interleaved: Vec<f32>,
    discard_xfade_len: usize,
    discard_xfade_pos: usize,
    last_output_frame: StereoFrame,
    in_underrun: bool,
    underrun_fade_out_pos: usize,
    underrun_anchor: StereoFrame,
    in_recovery: bool,
    recovery_fade_in_pos: usize,
    recovery_anchor: StereoFrame,
    reset_generation: Arc<AtomicU64>,
    observed_generation: u64,
}

/// Preallocated pool of SPSC capture bridges consumed on the audio thread.
pub struct CaptureBridgePool {
    slots: Vec<CaptureSlot>,
    max_block_frames: usize,
    output_request: Option<(usize, bool)>,
    counters: Arc<crate::diagnostics::CaptureDiagnosticCounters>,
    consumer_ready: Arc<AtomicBool>,
    /// Xruns of the slots that are gone, so that the total never goes down (root ADR 0279).
    retired_xruns: u64,
}

impl CaptureBridgePool {
    /// Allocates all SPSC ring buffers and scratch buffers up front.
    #[must_use]
    pub fn new(configs: &[CaptureSlotConfig], max_block_frames: usize) -> Self {
        Self::new_with_counters(
            configs,
            max_block_frames,
            Arc::new(crate::diagnostics::CaptureDiagnosticCounters::default()),
        )
    }

    /// Allocates all SPSC ring buffers and scratch buffers up front, sharing `counters`
    /// with the non-RT diagnostic reader without locks or allocations in audio callbacks.
    #[must_use]
    pub fn new_with_counters(
        configs: &[CaptureSlotConfig],
        max_block_frames: usize,
        counters: Arc<crate::diagnostics::CaptureDiagnosticCounters>,
    ) -> Self {
        let cap_frames = max_block_frames.max(1);
        let crossfade_frames = ring_crossfade_samples_for_rate(SAMPLE_RATE_HZ);
        let slots = configs
            .iter()
            .take(MAX_CAPTURE_SLOTS)
            .map(|cfg| {
                let ring = Arc::new(OwnedSharedRing::new(cfg.ring_capacity_frames));
                ring.reset(false);
                CaptureSlot {
                    _id: cfg.id.clone(),
                    source_sample_rate_hz: cfg.source_sample_rate_hz,
                    asrc: cfg.asrc,
                    enabled: cfg.enabled,
                    enabled_flag: Arc::new(AtomicBool::new(cfg.enabled)),
                    uses_capture_ring: cfg.uses_capture_ring,
                    has_streamed: false,
                    startup_fade: cfg.startup_fade,
                    prime_wait: cfg.prime_wait,
                    full_output_prime: cfg.full_output_prime,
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
                    crossfade_frames,
                    discard_tail_interleaved: vec![0.0_f32; crossfade_frames * 2],
                    discard_xfade_len: 0,
                    discard_xfade_pos: 0,
                    last_output_frame: [0.0, 0.0],
                    in_underrun: false,
                    underrun_fade_out_pos: 0,
                    underrun_anchor: [0.0, 0.0],
                    in_recovery: false,
                    recovery_fade_in_pos: 0,
                    recovery_anchor: [0.0, 0.0],
                    reset_generation: Arc::new(AtomicU64::new(0)),
                    observed_generation: 0,
                }
            })
            .collect();

        Self {
            slots,
            max_block_frames: cap_frames,
            output_request: None,
            counters,
            consumer_ready: Arc::new(AtomicBool::new(true)),
            retired_xruns: 0,
        }
    }

    /// Capacity of the ring, and how the slot follows it.
    #[cfg(test)]
    pub(crate) fn slot_shape(&self, index: usize) -> (usize, AsrcConfig) {
        let slot = &self.slots[index];
        (slot.ring.as_view().capacity_frames(), slot.asrc)
    }

    /// The slots alone, with their memory written, to be swapped into a running pool.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn into_slots(mut self) -> Vec<CaptureSlot> {
        use crate::engine::touch;

        for slot in &mut self.slots {
            touch(&mut slot.read_scratch);
            touch(&mut slot.stereo_scratch);
            touch(&mut slot.discard_tail_interleaved);
        }
        self.slots
    }

    /// Exchanges the slots for `next`. The slot with the number in `from` goes on in the new place,
    /// with its ring, so its producer notices nothing. Neither allocates nor frees: the old slots stay
    /// in `next` (root ADR 0279).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn swap_slots(&mut self, next: &mut Vec<CaptureSlot>, from: &[Option<usize>]) {
        let before = self.xrun_count();
        for (slot, old) in next.iter_mut().zip(from) {
            if let Some(kept) = old.and_then(|old| self.slots.get_mut(old)) {
                std::mem::swap(slot, kept);
            }
        }
        std::mem::swap(&mut self.slots, next);
        self.retired_xruns += before.saturating_sub(self.xrun_count());
    }

    /// Enables the startup priming gate so producers drop writes until the first
    /// `consume_slots` call arrives (ADR 0203 `I4`).
    pub fn enable_startup_gate(&self) {
        self.consumer_ready.store(false, Ordering::Release);
    }

    /// Returns whether the output consumer has started accepting capture frames (ADR 0203 `I4`).
    #[must_use]
    pub fn is_consumer_ready(&self) -> bool {
        self.consumer_ready.load(Ordering::Acquire)
    }

    /// Returns the shared lock-free capture diagnostic counters (ADR 0182).
    #[must_use]
    pub const fn diagnostic_counters(&self) -> &Arc<crate::diagnostics::CaptureDiagnosticCounters> {
        &self.counters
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
                consumer_ready: Arc::clone(&self.consumer_ready),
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

    /// Returns the lock-free dynamic enable handle for capture slot `index` (ADR 0203).
    #[must_use]
    pub fn slot_enabled_handle(&self, index: usize) -> Option<Arc<AtomicBool>> {
        self.slots.get(index).map(|s| Arc::clone(&s.enabled_flag))
    }

    /// Updates the lock-free dynamic enable flag for capture slot `index` without cloning `Arc`.
    #[inline]
    pub fn set_slot_enabled(&self, index: usize, enabled: bool) {
        if let Some(slot) = self.slots.get(index) {
            slot.enabled_flag.store(enabled, Ordering::Release);
        }
    }

    /// Returns the process-local reset epoch handle for capture slot `index`.
    #[must_use]
    pub fn slot_reset_handle(&self, index: usize) -> Option<Arc<AtomicU64>> {
        self.slots
            .get(index)
            .map(|s| Arc::clone(&s.reset_generation))
    }

    /// Applies pending reconnect resets on the consumer RT thread before reading from rings.
    pub fn sync_reset_generations(&mut self) {
        for slot in &mut self.slots {
            let generation = slot.reset_generation.load(Ordering::Acquire);
            if generation != slot.observed_generation {
                slot.observed_generation = generation;
                let view = slot.ring.as_view();
                let avail = view.available_frames();
                if avail > 0 {
                    view.discard_frames(avail);
                }
                view.header().active.store(false, Ordering::Release);
                slot.has_streamed = false;
                slot.initialized = false;
                slot.primed_frames_waited = 0;
                slot.state = DeviceLifecycleState::Enabled;
                slot.prime_fade = SmoothedParam::new(1.0);
                slot.discard_xfade_len = 0;
                slot.discard_xfade_pos = 0;
                slot.last_output_frame = [0.0, 0.0];
                slot.in_underrun = false;
                slot.underrun_fade_out_pos = 0;
                slot.underrun_anchor = [0.0, 0.0];
                slot.in_recovery = false;
                slot.recovery_fade_in_pos = 0;
                slot.recovery_anchor = [0.0, 0.0];
            }
        }
    }

    /// Returns the lifecycle state observed for slot `index`.
    #[must_use]
    pub fn slot_state(&self, index: usize) -> Option<DeviceLifecycleState> {
        self.slots.get(index).map(|s| s.state)
    }

    /// Returns the maximum target ASRC fill frames across active non-direct slots (ADR 0108, ADR 0140, ADR 0203).
    #[must_use]
    pub fn asrc_buffer_frames(&self, direct_slots: &[bool]) -> u32 {
        let frames = self
            .slots
            .iter()
            .enumerate()
            .filter(|(idx, slot)| {
                slot.uses_capture_ring
                    && slot.enabled_flag.load(Ordering::Acquire)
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
        let slots = self.slots.iter();
        self.retired_xruns
            + slots
                .map(|s| s.ring.as_view().header().xrun_count.load(Ordering::Relaxed))
                .sum::<u64>()
    }

    /// Returns the number of configured capture slots.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn set_output_request(&mut self, request: Option<(usize, bool)>) {
        self.output_request = request;
    }

    fn consume_slots(&mut self, n: usize, direct_slots: &[bool], has_direct: bool) {
        self.consumer_ready.store(true, Ordering::Release);
        self.sync_reset_generations();
        let sample_len = n * 2;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if has_direct && direct_slots.get(i).copied().unwrap_or(false) {
                slot.state = DeviceLifecycleState::Enabled;
                continue;
            }
            if !slot.uses_capture_ring {
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                slot.state = DeviceLifecycleState::Enabled;
                continue;
            }
            let prev_enabled = slot.enabled;
            let now_enabled = slot.enabled_flag.load(Ordering::Acquire);
            slot.enabled = now_enabled;
            if !now_enabled {
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                slot.has_streamed = false;
                slot.initialized = false;
                slot.primed_frames_waited = 0;
                slot.discard_xfade_len = 0;
                slot.discard_xfade_pos = 0;
                slot.last_output_frame = [0.0, 0.0];
                slot.in_underrun = false;
                slot.underrun_fade_out_pos = 0;
                slot.underrun_anchor = [0.0, 0.0];
                slot.in_recovery = false;
                slot.recovery_fade_in_pos = 0;
                slot.recovery_anchor = [0.0, 0.0];
                slot.state = DeviceLifecycleState::Enabled;
                continue;
            }
            let view = slot.ring.as_view();
            if !prev_enabled {
                let stale = view.available_frames();
                if stale > 0 {
                    view.discard_frames(stale);
                }
                view.header().active.store(false, Ordering::Release);
                slot.has_streamed = false;
                slot.initialized = false;
                slot.primed_frames_waited = 0;
                slot.discard_xfade_len = 0;
                slot.discard_xfade_pos = 0;
                slot.last_output_frame = [0.0, 0.0];
                slot.in_underrun = false;
                slot.underrun_fade_out_pos = 0;
                slot.underrun_anchor = [0.0, 0.0];
                slot.in_recovery = false;
                slot.recovery_fade_in_pos = 0;
                slot.recovery_anchor = [0.0, 0.0];
            }
            if !view.header().peer_alive.load(Ordering::Acquire) {
                slot.state = DeviceLifecycleState::Faulted;
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                continue;
            }
            let avail = view.available_frames();
            let active = view.header().active.load(Ordering::Acquire);
            if !slot.has_streamed && !active && avail == 0 {
                slot.stereo_scratch[..n].fill([0.0, 0.0]);
                slot.last_output_frame = [0.0, 0.0];
                slot.state = DeviceLifecycleState::Enabled;
                self.counters.record_inactive_skip();
                continue;
            }
            slot.has_streamed = true;
            let was_initialized = slot.initialized;
            if !slot.initialized {
                if slot.asrc.enabled {
                    let (request, first_chunk) = if slot.full_output_prime {
                        self.output_request.unwrap_or((n, true))
                    } else {
                        (n, true)
                    };
                    let target_before_read = slot.asrc.target_fill_frames.saturating_add(request);
                    let waiting = if slot.full_output_prime {
                        !first_chunk || avail < target_before_read
                    } else {
                        avail < target_before_read
                            && slot.primed_frames_waited < MAX_PRIME_WAIT_FRAMES
                    };
                    if slot.prime_wait && waiting {
                        slot.primed_frames_waited = slot.primed_frames_waited.saturating_add(n);
                        slot.stereo_scratch[..n].fill([0.0, 0.0]);
                        slot.last_output_frame = [0.0, 0.0];
                        slot.state = DeviceLifecycleState::Enabled;
                        continue;
                    }
                    if avail > slot.asrc.high_watermark_frames && avail > target_before_read {
                        let discarded = view.discard_frames(avail - target_before_read);
                        self.counters.record_startup_discard(discarded);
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
                let target_before_read = slot.asrc.target_fill_frames.saturating_add(n);
                if avail > slot.asrc.high_watermark_frames && avail > target_before_read {
                    let excess = avail - target_before_read;
                    if slot.discard_xfade_pos >= slot.discard_xfade_len {
                        let xfade_frames = slot.crossfade_frames.min(excess).min(avail);
                        let old_read = view
                            .read_frames(&mut slot.discard_tail_interleaved[..xfade_frames * 2]);
                        let skip = excess.saturating_sub(old_read);
                        let discarded = if skip > 0 {
                            view.discard_frames(skip)
                        } else {
                            0
                        };
                        self.counters
                            .record_steady_discard(old_read.saturating_add(discarded));
                        if old_read > 0 {
                            slot.discard_xfade_len = old_read;
                            slot.discard_xfade_pos = 0;
                        }
                    } else {
                        slot.discard_xfade_len = 0;
                        slot.discard_xfade_pos = 0;
                        let discarded = view.discard_frames(excess);
                        self.counters.record_steady_discard(discarded);
                        slot.recovery_anchor = slot.last_output_frame;
                        slot.in_recovery = true;
                        slot.recovery_fade_in_pos = 0;
                    }
                }
            }
            let read = view.read_frames(&mut slot.read_scratch[..sample_len]);
            let apply_ring_fades = was_initialized && slot.asrc.enabled;
            if apply_ring_fades {
                if read > 0 && slot.in_underrun {
                    slot.in_underrun = false;
                    slot.underrun_fade_out_pos = 0;
                    slot.in_recovery = true;
                    slot.recovery_fade_in_pos = 0;
                    slot.recovery_anchor = slot.last_output_frame;
                }
                for f in 0..read {
                    let mut frame = [slot.read_scratch[f * 2], slot.read_scratch[f * 2 + 1]];
                    if slot.discard_xfade_pos < slot.discard_xfade_len {
                        let pos = slot.discard_xfade_pos;
                        let len = slot.discard_xfade_len;
                        let t = (pos as f32) / (len as f32);
                        let w_new = 0.5 * (1.0 - (std::f32::consts::PI * t).cos());
                        let w_old = 1.0 - w_new;
                        let old_l = slot.discard_tail_interleaved[pos * 2];
                        let old_r = slot.discard_tail_interleaved[pos * 2 + 1];
                        frame = [
                            old_l * w_old + frame[0] * w_new,
                            old_r * w_old + frame[1] * w_new,
                        ];
                        let next_pos = pos + 1;
                        if next_pos >= len {
                            slot.discard_xfade_len = 0;
                            slot.discard_xfade_pos = 0;
                        } else {
                            slot.discard_xfade_pos = next_pos;
                        }
                    }
                    let gain = if slot.prime_fade.is_settled() {
                        1.0
                    } else {
                        let g = slot.prime_fade.current;
                        let _ = slot.prime_fade.next_sample();
                        g
                    };
                    frame = [frame[0] * gain, frame[1] * gain];
                    if slot.in_recovery {
                        let pos = slot.recovery_fade_in_pos;
                        let fade_len = slot.crossfade_frames;
                        let t_in = (pos as f32) / (fade_len as f32);
                        let w_in = 0.5 * (1.0 - (std::f32::consts::PI * t_in).cos());
                        let w_anchor = 1.0 - w_in;
                        frame = [
                            slot.recovery_anchor[0] * w_anchor + frame[0] * w_in,
                            slot.recovery_anchor[1] * w_anchor + frame[1] * w_in,
                        ];
                        let next_pos = pos + 1;
                        if next_pos >= fade_len {
                            slot.in_recovery = false;
                            slot.recovery_fade_in_pos = 0;
                        } else {
                            slot.recovery_fade_in_pos = next_pos;
                        }
                    }
                    slot.stereo_scratch[f] = frame;
                    slot.last_output_frame = frame;
                }
                if read < n {
                    slot.discard_xfade_len = 0;
                    slot.discard_xfade_pos = 0;
                    slot.in_recovery = false;
                    slot.recovery_fade_in_pos = 0;
                    if !slot.in_underrun {
                        slot.in_underrun = true;
                        slot.underrun_fade_out_pos = 0;
                        slot.underrun_anchor = slot.last_output_frame;
                    }
                    let fade_len = slot.crossfade_frames;
                    for f in read..n {
                        let out_frame = if slot.underrun_fade_out_pos < fade_len {
                            let pos = slot.underrun_fade_out_pos;
                            slot.underrun_fade_out_pos = pos + 1;
                            if slot.underrun_fade_out_pos >= fade_len {
                                [0.0, 0.0]
                            } else {
                                let env = 0.5
                                    * (1.0
                                        + (std::f32::consts::PI * ((pos + 1) as f32)
                                            / (fade_len as f32))
                                            .cos());
                                [slot.underrun_anchor[0] * env, slot.underrun_anchor[1] * env]
                            }
                        } else {
                            [0.0, 0.0]
                        };
                        slot.stereo_scratch[f] = out_frame;
                        slot.last_output_frame = out_frame;
                    }
                }
            } else {
                for f in 0..n {
                    let gain = if slot.prime_fade.is_settled() {
                        1.0
                    } else {
                        let g = slot.prime_fade.current;
                        let _ = slot.prime_fade.next_sample();
                        g
                    };
                    let out_frame = [
                        slot.read_scratch[f * 2] * gain,
                        slot.read_scratch[f * 2 + 1] * gain,
                    ];
                    slot.stereo_scratch[f] = out_frame;
                    if slot.asrc.enabled {
                        slot.last_output_frame = out_frame;
                    }
                }
            }
            slot.state = DeviceLifecycleState::Enabled;
        }
        let total_xruns = self.xrun_count();
        self.counters.store_xruns(total_xruns);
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
        #[cfg(not(target_arch = "wasm32"))]
        graph.begin_block(|io| io.swap_slots_of(self));
        #[cfg(target_arch = "wasm32")]
        graph.begin_block();
        self.process_begun_graph_block(graph, direct_slots, direct_input, outputs, monitor, frames)
    }

    /// Like [`Self::process_graph_block_with_direct`], after the caller has run the queued commands
    /// of `graph`.
    pub(crate) fn process_begun_graph_block(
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

        graph.process_begun_block(&slice_refs[..count], outputs, monitor, n)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn reset_update_calls() {
        UPDATE_RATE_ADJUST_CALLS.with(|c| c.set(0));
    }

    fn update_calls() -> usize {
        UPDATE_RATE_ADJUST_CALLS.with(Cell::get)
    }

    #[test]
    fn adr0183_i4_a3_push_interleaved_updates_asrc_once_per_burst() {
        let asrc = AsrcConfig::for_block_frames(128, 4096);
        let slot_cfg = CaptureSlotConfig::with_asrc("mic", SAMPLE_RATE_HZ, 4096, asrc);
        let pool = CaptureBridgePool::new(&[slot_cfg], 128);
        let producer = pool.producer(0).expect("producer");

        // Empty input -> 0 updates.
        reset_update_calls();
        assert_eq!(producer.push_interleaved_frames(&[], 2), 0);
        assert_eq!(update_calls(), 0);
        assert_eq!(producer.push_interleaved_frames(&[0.5], 2), 0);
        assert_eq!(update_calls(), 0);

        // 512-frame burst (2 chunks of 256) -> exactly 1 update.
        let burst_512 = vec![0.25_f32; 512 * 2];
        reset_update_calls();
        let written_512 = producer.push_interleaved_frames(&burst_512, 2);
        assert!(written_512 > 0);
        assert_eq!(update_calls(), 1);

        // 1024-frame burst (4 chunks of 256) -> exactly 1 update.
        let burst_1024 = vec![0.25_f32; 1024 * 2];
        reset_update_calls();
        let written_1024 = producer.push_interleaved_frames(&burst_1024, 2);
        assert!(written_1024 > 0);
        assert_eq!(update_calls(), 1);

        // peer_alive == false -> 0 updates.
        producer.mark_faulted();
        reset_update_calls();
        assert_eq!(producer.push_interleaved_frames(&burst_512, 2), 0);
        assert_eq!(update_calls(), 0);
    }

    #[test]
    fn adr0183_i5_a3_xrun_soft_reset_and_slew_limit() {
        let mut asrc = AsrcConfig::for_block_frames(128, 4096);
        asrc.target_fill_frames = 128;
        asrc.sawtooth_offset_frames = 0;
        let slot_cfg = CaptureSlotConfig::with_asrc("mic", SAMPLE_RATE_HZ, 4096, asrc);
        let pool = CaptureBridgePool::new(&[slot_cfg], 128);
        let producer = pool.producer(0).expect("producer");
        let view = producer.ring.as_view();

        // Pre-seed steady-state PI state (~+100 ppm drift equivalent).
        let init_smoothed = 100.0_f64;
        let init_integral = 5_000.0_f64;
        producer.smoothed_error.set(init_smoothed);
        producer.integral.set(init_integral);
        producer.rate_adjust.set(0.0);

        // Non-xrun update must respect slew limit even when raw_adjust jumps sharply.
        let prev = producer.rate_adjust.get();
        let next = producer.update_rate_adjust(&view);
        assert!(
            (next - prev).abs() <= ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE + 1e-12,
            "non-xrun slew exceeded: prev={prev}, next={next}"
        );
        assert!(next >= -asrc.max_rate_adjust && next <= asrc.max_rate_adjust);

        // Re-seed high positive state and trigger an xrun_count increment.
        producer.smoothed_error.set(init_smoothed);
        producer.integral.set(init_integral);
        producer.rate_adjust.set(1.0e-4);
        // Set ring fill to exact target so error == 0 and soft-reset math is exact.
        let target = asrc.target_fill_frames;
        let fill_buf = vec![0.0_f32; target * 2];
        assert_eq!(view.write_frames(&fill_buf), target);
        view.header().xrun_count.fetch_add(1, Ordering::Relaxed);

        let expected_smoothed =
            init_smoothed * ASRC_XRUN_SOFT_RESET_FACTOR * (1.0 - asrc.ema_alpha);
        let expected_integral = init_integral * ASRC_XRUN_SOFT_RESET_FACTOR + expected_smoothed;

        let prev_xrun = producer.rate_adjust.get();
        let next_xrun = producer.update_rate_adjust(&view);
        assert!(
            (producer.smoothed_error.get() - expected_smoothed).abs() < 1e-12,
            "expected smoothed_error {expected_smoothed}, got {}",
            producer.smoothed_error.get()
        );
        assert!(
            (producer.integral.get() - expected_integral).abs() < 1e-12,
            "expected integral {expected_integral}, got {}",
            producer.integral.get()
        );
        assert!(
            (next_xrun - prev_xrun).abs() <= ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE + 1e-12,
            "xrun slew exceeded: prev={prev_xrun}, next={next_xrun}"
        );
        assert!(next_xrun >= -asrc.max_rate_adjust && next_xrun <= asrc.max_rate_adjust);

        // Verify upper/lower clamp when slew drives against max_rate_adjust.
        producer.smoothed_error.set(1_000_000.0);
        producer.integral.set(asrc.max_integral);
        producer.rate_adjust.set(asrc.max_rate_adjust - 5.0e-6);
        let clamped_hi = producer.update_rate_adjust(&view);
        assert!((clamped_hi - asrc.max_rate_adjust).abs() < 1e-15);

        producer.smoothed_error.set(-1_000_000.0);
        producer.integral.set(-asrc.max_integral);
        producer.rate_adjust.set(-asrc.max_rate_adjust + 5.0e-6);
        let clamped_lo = producer.update_rate_adjust(&view);
        assert!((clamped_lo + asrc.max_rate_adjust).abs() < 1e-15);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod validated_output_priming_tests {
    use super::*;

    #[test]
    fn validated_prime_waits_for_entire_hardware_request_at_its_first_chunk() {
        for requested in [557, 558] {
            for (extra, first_chunk, should_prime) in [
                (-1, true, false),
                (0, false, false),
                (0, true, true),
                (1, true, true),
            ] {
                let asrc = AsrcConfig {
                    target_fill_frames: 64,
                    high_watermark_frames: 2048,
                    sawtooth_offset_frames: 263,
                    ..AsrcConfig::default()
                };
                let mut slot =
                    CaptureSlotConfig::new("tap", SAMPLE_RATE_HZ, 8192).with_prime_wait(true);
                slot.set_output_request_priming(8192, asrc);
                let mut pool = CaptureBridgePool::new(&[slot], 512);
                let frames = ((requested + 64) as isize + extra) as usize;
                let ring = Arc::clone(&pool.slots[0].ring);
                let view = ring.as_view();
                view.header().peer_alive.store(true, Ordering::Release);
                view.header().active.store(true, Ordering::Release);
                assert_eq!(view.write_frames(&vec![0.25; frames * 2]), frames);
                pool.set_output_request(Some((requested, first_chunk)));
                pool.consume_slots(512, &[], false);
                assert_eq!(pool.slots[0].initialized, should_prime);
                assert_eq!(
                    pool.slot_available_frames(0),
                    Some(frames - if should_prime { 512 } else { 0 })
                );
            }
        }
    }
}
