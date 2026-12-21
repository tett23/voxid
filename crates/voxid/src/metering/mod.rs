//! Level and loudness metering DSP for 48 kHz stereo audio
//! (docs/adr/0006-level-and-loudness-metering.md).
//!
//! All state inside [`LevelMeter`] is fixed-size, so [`LevelMeter::process_frames`]
//! and [`LevelMeter::process_interleaved`] perform zero heap allocations and zero locks.

use crate::mixer::StereoFrame;
use crate::telemetry::{ChannelId, WaveformBucket};

/// Only sampling rate accepted by [`LevelMeter`].
pub const METER_SAMPLE_RATE_HZ: u32 = 48_000;
/// Number of frames per 10 ms metering bucket at 48 kHz.
pub const BUCKET_FRAMES: usize = 480;
/// Number of frames per 2 ms high-resolution waveform sub-bucket at 48 kHz (ADR 0165).
pub const SUB_BUCKET_FRAMES: usize = 96;
/// Number of 10 ms buckets in the Momentary loudness window (400 ms).
pub const MOMENTARY_BUCKETS: usize = 40;
/// Number of 10 ms buckets in the Short-term loudness window (3 s).
pub const SHORT_TERM_BUCKETS: usize = 300;
/// Lower floor for dBFS, dBTP, and LUFS conversions.
pub const METER_FLOOR_DB: f32 = -120.0;
/// Sample magnitude at or above which clipping is reported (-0.1 dBFS).
pub const CLIP_THRESHOLD_LINEAR: f32 = 0.988_553_1;
/// 4x oversampled True Peak magnitude at or above which clipping is reported (0.0 dBTP).
pub const TRUE_PEAK_CLIP_THRESHOLD_LINEAR: f32 = 1.0;
/// Loudness offset constant from ITU-R BS.1770-4 Eq. (2).
pub const LOUDNESS_OFFSET_DB: f64 = -0.691;
/// Input sample magnitude at or below which a block is eligible for the silence fast-path.
const SILENCE_INPUT_THRESHOLD: f32 = 1e-7;
/// Block peak magnitude below which the 4x12 True Peak FIR oversampling is skipped (-12 dBFS).
pub const TRUE_PEAK_GATE_LINEAR: f32 = 0.25;
/// Filter/FIR state magnitude at or below which internal history is considered settled.
const STATE_SETTLED_THRESHOLD: f64 = 1e-12;

/// Second-order IIR biquad filter coefficients normalized with `a0 = 1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoefficients {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

/// ITU-R BS.1770-4 Table 1 (K-weighting stage 1 shelving filter at 48 kHz).
pub const K_WEIGHTING_STAGE1_48K: BiquadCoefficients = BiquadCoefficients {
    b0: 1.53512485958697,
    b1: -2.69169618940638,
    b2: 1.19839281085285,
    a1: -1.69065929318241,
    a2: 0.73248077421585,
};

/// ITU-R BS.1770-4 Table 2 (K-weighting stage 2 RLB high-pass filter at 48 kHz).
pub const K_WEIGHTING_STAGE2_48K: BiquadCoefficients = BiquadCoefficients {
    b0: 1.0,
    b1: -2.0,
    b2: 1.0,
    a1: -1.99004745483398,
    a2: 0.99007225036621,
};

/// ITU-R BS.1770-4 Annex 2 4-phase, 12-tap-per-phase interpolating FIR coefficients.
pub const TRUE_PEAK_FIR_48K: [[f32; 12]; 4] = [
    [
        0.001_708_984_4,
        0.010_986_328,
        -0.019_653_32,
        0.033_203_125,
        -0.059_448_242,
        0.137_329_1,
        0.972_167_97,
        -0.102_294_92,
        0.047_607_422,
        -0.026_611_328,
        0.014_892_578,
        -0.008_300_781,
    ],
    [
        -0.029_174_805,
        0.029_296_875,
        -0.051_757_813,
        0.089_111_33,
        -0.166_503_9,
        0.465_087_9,
        0.779_785_16,
        -0.200_317_38,
        0.101_562_5,
        -0.058_227_54,
        0.033_081_055,
        -0.018_920_898,
    ],
    [
        -0.018_920_898,
        0.033_081_055,
        -0.058_227_54,
        0.101_562_5,
        -0.200_317_38,
        0.779_785_16,
        0.465_087_9,
        -0.166_503_9,
        0.089_111_33,
        -0.051_757_813,
        0.029_296_875,
        -0.029_174_805,
    ],
    [
        -0.008_300_781,
        0.014_892_578,
        -0.026_611_328,
        0.047_607_422,
        -0.102_294_92,
        0.972_167_97,
        0.137_329_1,
        -0.059_448_242,
        0.033_203_125,
        -0.019_653_32,
        0.010_986_328,
        0.001_708_984_4,
    ],
];

/// Transposed Direct Form II biquad filter.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    coefficients: BiquadCoefficients,
    s1: f64,
    s2: f64,
}

impl Biquad {
    const fn new(coefficients: BiquadCoefficients) -> Self {
        Self {
            coefficients,
            s1: 0.0,
            s2: 0.0,
        }
    }

    fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }

    #[inline]
    fn is_settled(&self, threshold: f64) -> bool {
        self.s1.abs() <= threshold && self.s2.abs() <= threshold
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let c = &self.coefficients;
        let y = c.b0 * x + self.s1;
        self.s1 = c.b1 * x - c.a1 * y + self.s2;
        self.s2 = c.b2 * x - c.a2 * y;
        y
    }
}

/// Per-channel True Peak estimator using 4x oversampling FIR interpolation.
#[derive(Debug, Clone, Copy)]
struct TruePeakDetector {
    /// Doubled 12-tap ring buffer so FIR windows are contiguous without `% 12`.
    history: [f32; 24],
    position: usize,
    bucket_max: f32,
}

impl TruePeakDetector {
    const fn new() -> Self {
        Self {
            history: [0.0; 24],
            position: 0,
            bucket_max: 0.0,
        }
    }

    fn reset(&mut self) {
        self.history = [0.0; 24];
        self.position = 0;
        self.bucket_max = 0.0;
    }

    /// Updates the 12-tap FIR delay line without running the 4x oversampling convolution.
    #[inline]
    fn push_history_only(&mut self, sample: f32) {
        let pos = self.position;
        self.history[pos] = sample;
        self.history[pos + 12] = sample;
        self.position = if pos == 11 { 0 } else { pos + 1 };
    }

    #[inline]
    fn is_settled(&self, threshold: f32) -> bool {
        self.history[..12].iter().all(|&s| s.abs() <= threshold)
    }

    #[inline]
    fn process_sample(&mut self, sample: f32) {
        let pos = self.position;
        self.history[pos] = sample;
        self.history[pos + 12] = sample;
        let win = &self.history[pos + 1..pos + 13];
        for coeffs in &TRUE_PEAK_FIR_48K {
            let acc = coeffs[0] * win[11]
                + coeffs[1] * win[10]
                + coeffs[2] * win[9]
                + coeffs[3] * win[8]
                + coeffs[4] * win[7]
                + coeffs[5] * win[6]
                + coeffs[6] * win[5]
                + coeffs[7] * win[4]
                + coeffs[8] * win[3]
                + coeffs[9] * win[2]
                + coeffs[10] * win[1]
                + coeffs[11] * win[0];
            self.bucket_max = self.bucket_max.max(acc.abs());
        }
        self.position = if pos == 11 { 0 } else { pos + 1 };
    }

    #[inline]
    fn take_bucket_max(&mut self) -> f32 {
        let max = self.bucket_max;
        self.bucket_max = 0.0;
        max
    }
}

/// Per-channel metering state.
#[derive(Debug, Clone, Copy)]
struct ChannelMeterState {
    k_stage1: Biquad,
    k_stage2: Biquad,
    true_peak: TruePeakDetector,
    bucket_peak: f32,
    bucket_sum_squares: f64,
    bucket_k_energy: f64,
    sub_peak: f32,
    sub_sum_squares: f64,
}

impl ChannelMeterState {
    const fn new() -> Self {
        Self {
            k_stage1: Biquad::new(K_WEIGHTING_STAGE1_48K),
            k_stage2: Biquad::new(K_WEIGHTING_STAGE2_48K),
            true_peak: TruePeakDetector::new(),
            bucket_peak: 0.0,
            bucket_sum_squares: 0.0,
            bucket_k_energy: 0.0,
            sub_peak: 0.0,
            sub_sum_squares: 0.0,
        }
    }

    fn reset(&mut self) {
        self.k_stage1.reset();
        self.k_stage2.reset();
        self.true_peak.reset();
        self.bucket_peak = 0.0;
        self.bucket_sum_squares = 0.0;
        self.bucket_k_energy = 0.0;
        self.sub_peak = 0.0;
        self.sub_sum_squares = 0.0;
    }

    #[inline]
    fn is_settled(&self) -> bool {
        self.k_stage1.is_settled(STATE_SETTLED_THRESHOLD)
            && self.k_stage2.is_settled(STATE_SETTLED_THRESHOLD)
            && self.true_peak.is_settled(STATE_SETTLED_THRESHOLD as f32)
    }

    #[inline]
    fn process_sample<const RUN_TRUE_PEAK: bool, const TRACK_SUB_BUCKETS: bool>(
        &mut self,
        sample: f32,
    ) {
        let abs = sample.abs();
        self.bucket_peak = self.bucket_peak.max(abs);

        let x = f64::from(sample);
        let sq = x * x;
        self.bucket_sum_squares += sq;

        if TRACK_SUB_BUCKETS {
            self.sub_peak = self.sub_peak.max(abs);
            self.sub_sum_squares += sq;
        }

        let k1 = self.k_stage1.process(x);
        let k2 = self.k_stage2.process(k1);
        self.bucket_k_energy += k2 * k2;

        if RUN_TRUE_PEAK {
            self.true_peak.process_sample(sample);
        }
    }

    fn finish_sub_bucket(&mut self) -> (f32, f32) {
        let peak = self.sub_peak;
        let rms = (self.sub_sum_squares / SUB_BUCKET_FRAMES as f64).sqrt() as f32;
        self.sub_peak = 0.0;
        self.sub_sum_squares = 0.0;
        (peak, rms)
    }

    fn finish_bucket(&mut self) -> (f32, f32, f32, f64) {
        let peak = self.bucket_peak;
        let rms = (self.bucket_sum_squares / BUCKET_FRAMES as f64).sqrt() as f32;
        let true_peak = self.true_peak.take_bucket_max().max(peak);
        let k_energy = self.bucket_k_energy;

        self.bucket_peak = 0.0;
        self.bucket_sum_squares = 0.0;
        self.bucket_k_energy = 0.0;

        (peak, rms, true_peak, k_energy)
    }
}

/// Stereo level and loudness meter with fixed-size state and zero allocations.
pub struct LevelMeter {
    channels: [ChannelMeterState; 2],
    frames_in_bucket: usize,
    frames_in_sub_bucket: usize,
    momentary_energies: [f64; MOMENTARY_BUCKETS],
    short_term_energies: [f64; SHORT_TERM_BUCKETS],
    buckets_written: u64,
    next_seq: u64,
    next_sub_seq: u64,
    clip_in_bucket: bool,
    clip_in_sub_bucket: bool,
    clip_latched: bool,
}

/// High-resolution 2 ms (96-frame) waveform sub-bucket emitted at 48 kHz (ADR 0165).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformSubBucket {
    /// Monotonically increasing sequence number per meter; preserved across `reset`.
    pub seq: u64,
    /// L and R sample peaks within the 2 ms sub-bucket (linear, >= 0.0).
    pub peak_linear: [f32; 2],
    /// L and R unweighted RMS within the 2 ms sub-bucket (linear, >= 0.0).
    pub rms_linear: [f32; 2],
    /// Whether sample clipping or non-finite input occurred in this sub-bucket.
    pub clipped: bool,
}

/// Measurement result for a single 10 ms (480-frame) bucket.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelFrame {
    /// Monotonically increasing sequence number per meter; preserved across `reset`.
    pub seq: u64,
    /// L and R sample peaks (linear, >= 0.0).
    pub peak_linear: [f32; 2],
    /// L and R unweighted RMS (linear, >= 0.0).
    pub rms_linear: [f32; 2],
    /// Maximum of L and R True Peak (dBTP, >= `METER_FLOOR_DB`).
    pub true_peak_dbtp: f32,
    /// Momentary loudness over 400 ms (LUFS, >= `METER_FLOOR_DB`).
    pub lufs_momentary: f32,
    /// Short-term loudness over 3 s (LUFS, >= `METER_FLOOR_DB`).
    pub lufs_short_term: f32,
    /// Whether clipping occurred in this bucket (not latched).
    pub clipped: bool,
}

impl LevelFrame {
    /// Converts this frame into a [`WaveformBucket`] for the given channel without allocating.
    #[must_use]
    pub fn to_waveform_bucket(&self, channel_id: ChannelId) -> WaveformBucket {
        WaveformBucket::from_level_frame(channel_id, self)
    }
}

impl WaveformBucket {
    /// Builds a [`WaveformBucket`] from a [`LevelFrame`] without allocating.
    #[must_use]
    pub fn from_level_frame(channel_id: ChannelId, frame: &LevelFrame) -> Self {
        Self {
            channel_id,
            seq: frame.seq,
            peak_l_linear: frame.peak_linear[0],
            peak_r_linear: frame.peak_linear[1],
            rms_l_linear: frame.rms_linear[0],
            rms_r_linear: frame.rms_linear[1],
            true_peak_dbtp: frame.true_peak_dbtp,
            lufs_momentary: frame.lufs_momentary,
            clipped: frame.clipped,
        }
    }
}

/// Errors returned by [`LevelMeter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterError {
    /// Sampling rate other than 48,000 Hz was requested.
    UnsupportedSampleRate(u32),
    /// Interleaved sample slice length was not a multiple of 2.
    OddInterleavedLength(usize),
}

impl LevelMeter {
    /// Creates a new stereo meter. Returns `MeterError::UnsupportedSampleRate` unless `sample_rate_hz == 48_000`.
    pub fn new(sample_rate_hz: u32) -> Result<Self, MeterError> {
        if sample_rate_hz != METER_SAMPLE_RATE_HZ {
            return Err(MeterError::UnsupportedSampleRate(sample_rate_hz));
        }
        Ok(Self {
            channels: [ChannelMeterState::new(); 2],
            frames_in_bucket: 0,
            frames_in_sub_bucket: 0,
            momentary_energies: [0.0; MOMENTARY_BUCKETS],
            short_term_energies: [0.0; SHORT_TERM_BUCKETS],
            buckets_written: 0,
            next_seq: 0,
            next_sub_seq: 0,
            clip_in_bucket: false,
            clip_in_sub_bucket: false,
            clip_latched: false,
        })
    }

    /// Processes stereo frames, invoking `emit_sub` every 96 frames (2 ms)
    /// and `emit_loudness` every 480 frames (10 ms) with zero heap allocations (ADR 0165).
    pub fn process_frames_with_sub_buckets<FS, FL>(
        &mut self,
        frames: &[StereoFrame],
        mut emit_sub: FS,
        mut emit_loudness: FL,
    ) where
        FS: FnMut(WaveformSubBucket),
        FL: FnMut(&LevelFrame),
    {
        if frames.is_empty() {
            return;
        }
        if self.channels[0].is_settled()
            && self.channels[1].is_settled()
            && Self::is_frames_silent(frames)
        {
            self.skip_silent_frames_with_sub(frames.len(), &mut emit_sub, &mut emit_loudness);
            return;
        }
        if Self::block_max_abs(frames) < TRUE_PEAK_GATE_LINEAR {
            for &frame in frames {
                self.push_frame_with_sub::<_, _, false>(frame, &mut emit_sub, &mut emit_loudness);
            }
            let tail_start = frames.len().saturating_sub(12);
            for &[l, r] in &frames[tail_start..] {
                self.channels[0]
                    .true_peak
                    .push_history_only(if l.is_finite() { l } else { 0.0 });
                self.channels[1]
                    .true_peak
                    .push_history_only(if r.is_finite() { r } else { 0.0 });
            }
        } else {
            for &frame in frames {
                self.push_frame_with_sub::<_, _, true>(frame, &mut emit_sub, &mut emit_loudness);
            }
        }
    }

    /// Processes stereo frames and invokes `emit` whenever a 480-frame bucket completes.
    pub fn process_frames<F: FnMut(&LevelFrame)>(&mut self, frames: &[StereoFrame], mut emit: F) {
        if frames.is_empty() {
            return;
        }
        if self.channels[0].is_settled()
            && self.channels[1].is_settled()
            && Self::is_frames_silent(frames)
        {
            self.skip_silent_frames(frames.len(), &mut emit);
            return;
        }
        if Self::block_max_abs(frames) < TRUE_PEAK_GATE_LINEAR {
            for &frame in frames {
                self.push_frame::<_, false>(frame, &mut emit);
            }
            let tail_start = frames.len().saturating_sub(12);
            for &[l, r] in &frames[tail_start..] {
                self.channels[0]
                    .true_peak
                    .push_history_only(if l.is_finite() { l } else { 0.0 });
                self.channels[1]
                    .true_peak
                    .push_history_only(if r.is_finite() { r } else { 0.0 });
            }
        } else {
            for &frame in frames {
                self.push_frame::<_, true>(frame, &mut emit);
            }
        }
    }

    /// Processes interleaved L/R samples and invokes `emit` whenever a 480-frame bucket completes.
    ///
    /// Returns `MeterError::OddInterleavedLength` without mutating state if `samples.len()` is odd.
    pub fn process_interleaved<F: FnMut(&LevelFrame)>(
        &mut self,
        samples: &[f32],
        emit: F,
    ) -> Result<(), MeterError> {
        if !samples.len().is_multiple_of(2) {
            return Err(MeterError::OddInterleavedLength(samples.len()));
        }
        let (pairs, _) = samples.as_chunks::<2>();
        self.process_frames(pairs, emit);
        Ok(())
    }

    #[inline]
    fn block_max_abs(frames: &[StereoFrame]) -> f32 {
        let mut max_abs = 0.0_f32;
        for &[l, r] in frames {
            if l.is_finite() {
                max_abs = max_abs.max(l.abs());
            }
            if r.is_finite() {
                max_abs = max_abs.max(r.abs());
            }
        }
        max_abs
    }

    #[inline]
    fn is_frames_silent(frames: &[StereoFrame]) -> bool {
        frames.iter().all(|&[l, r]| {
            l.is_finite()
                && r.is_finite()
                && l.abs() <= SILENCE_INPUT_THRESHOLD
                && r.abs() <= SILENCE_INPUT_THRESHOLD
        })
    }

    fn skip_silent_frames_with_sub<FS, FL>(
        &mut self,
        mut remaining: usize,
        emit_sub: &mut FS,
        emit_loudness: &mut FL,
    ) where
        FS: FnMut(WaveformSubBucket),
        FL: FnMut(&LevelFrame),
    {
        while remaining > 0 {
            let needed_sub = SUB_BUCKET_FRAMES - self.frames_in_sub_bucket;
            let needed_bucket = BUCKET_FRAMES - self.frames_in_bucket;
            let step = remaining.min(needed_sub).min(needed_bucket);
            self.frames_in_sub_bucket += step;
            self.frames_in_bucket += step;
            remaining -= step;
            if self.frames_in_bucket == BUCKET_FRAMES {
                let level_frame = self.finish_bucket();
                emit_loudness(&level_frame);
            }
            if self.frames_in_sub_bucket == SUB_BUCKET_FRAMES {
                let sub = self.finish_sub_bucket();
                emit_sub(sub);
            }
        }
    }

    fn skip_silent_frames<F: FnMut(&LevelFrame)>(&mut self, mut remaining: usize, emit: &mut F) {
        let mut needed = BUCKET_FRAMES - self.frames_in_bucket;
        while remaining >= needed {
            self.frames_in_bucket = BUCKET_FRAMES;
            let level_frame = self.finish_bucket();
            emit(&level_frame);
            remaining -= needed;
            needed = BUCKET_FRAMES;
        }
        self.frames_in_bucket += remaining;
    }

    /// Returns whether clipping has occurred since the last `reset_clip` or `reset`.
    #[must_use]
    pub fn clip_latched(&self) -> bool {
        self.clip_latched
    }

    /// Clears only the clip latch.
    pub fn reset_clip(&mut self) {
        self.clip_latched = false;
    }

    /// Resets all metering state (filters, delay lines, loudness windows, partial bucket, clip latch)
    /// while preserving `seq`.
    pub fn reset(&mut self) {
        self.channels[0].reset();
        self.channels[1].reset();
        self.frames_in_bucket = 0;
        self.frames_in_sub_bucket = 0;
        self.momentary_energies = [0.0; MOMENTARY_BUCKETS];
        self.short_term_energies = [0.0; SHORT_TERM_BUCKETS];
        self.buckets_written = 0;
        self.clip_in_bucket = false;
        self.clip_in_sub_bucket = false;
        self.clip_latched = false;
    }

    #[inline]
    fn push_frame_with_sub<FS, FL, const RUN_TRUE_PEAK: bool>(
        &mut self,
        frame: StereoFrame,
        emit_sub: &mut FS,
        emit_loudness: &mut FL,
    ) where
        FS: FnMut(WaveformSubBucket),
        FL: FnMut(&LevelFrame),
    {
        let mut clean = [0.0_f32; 2];
        for (c, &sample) in frame.iter().enumerate() {
            if !sample.is_finite() || sample.abs() >= CLIP_THRESHOLD_LINEAR {
                self.clip_in_bucket = true;
                self.clip_in_sub_bucket = true;
                self.clip_latched = true;
            }
            clean[c] = if sample.is_finite() { sample } else { 0.0 };
        }

        self.channels[0].process_sample::<RUN_TRUE_PEAK, true>(clean[0]);
        self.channels[1].process_sample::<RUN_TRUE_PEAK, true>(clean[1]);
        self.frames_in_bucket += 1;
        self.frames_in_sub_bucket += 1;

        if self.frames_in_bucket == BUCKET_FRAMES {
            let level_frame = self.finish_bucket();
            emit_loudness(&level_frame);
        }
        if self.frames_in_sub_bucket == SUB_BUCKET_FRAMES {
            let sub = self.finish_sub_bucket();
            emit_sub(sub);
        }
    }

    fn finish_sub_bucket(&mut self) -> WaveformSubBucket {
        let (peak_l, rms_l) = self.channels[0].finish_sub_bucket();
        let (peak_r, rms_r) = self.channels[1].finish_sub_bucket();
        let seq = self.next_sub_seq;
        self.next_sub_seq += 1;
        self.frames_in_sub_bucket = 0;
        let clipped = self.clip_in_sub_bucket;
        self.clip_in_sub_bucket = false;

        WaveformSubBucket {
            seq,
            peak_linear: [peak_l, peak_r],
            rms_linear: [rms_l, rms_r],
            clipped,
        }
    }

    #[inline]
    fn push_frame<F: FnMut(&LevelFrame), const RUN_TRUE_PEAK: bool>(
        &mut self,
        frame: StereoFrame,
        emit: &mut F,
    ) {
        let mut clean = [0.0_f32; 2];
        for (c, &sample) in frame.iter().enumerate() {
            if !sample.is_finite() || sample.abs() >= CLIP_THRESHOLD_LINEAR {
                self.clip_in_bucket = true;
                self.clip_latched = true;
            }
            clean[c] = if sample.is_finite() { sample } else { 0.0 };
        }

        self.channels[0].process_sample::<RUN_TRUE_PEAK, false>(clean[0]);
        self.channels[1].process_sample::<RUN_TRUE_PEAK, false>(clean[1]);
        self.frames_in_bucket += 1;

        if self.frames_in_bucket == BUCKET_FRAMES {
            let level_frame = self.finish_bucket();
            emit(&level_frame);
        }
    }

    fn finish_bucket(&mut self) -> LevelFrame {
        let (peak_l, rms_l, tp_l, k_l) = self.channels[0].finish_bucket();
        let (peak_r, rms_r, tp_r, k_r) = self.channels[1].finish_bucket();

        let bucket_energy = k_l + k_r;
        let m_idx = (self.buckets_written as usize) % MOMENTARY_BUCKETS;
        let s_idx = (self.buckets_written as usize) % SHORT_TERM_BUCKETS;
        self.momentary_energies[m_idx] = bucket_energy;
        self.short_term_energies[s_idx] = bucket_energy;
        self.buckets_written += 1;

        // Re-sum the full ring rather than maintaining a running delta to avoid drift.
        let m_sum: f64 = self.momentary_energies.iter().sum();
        let s_sum: f64 = self.short_term_energies.iter().sum();
        let m_mean = m_sum / (MOMENTARY_BUCKETS * BUCKET_FRAMES) as f64;
        let s_mean = s_sum / (SHORT_TERM_BUCKETS * BUCKET_FRAMES) as f64;

        let seq = self.next_seq;
        self.next_seq += 1;
        self.frames_in_bucket = 0;

        let tp_clipped =
            tp_l >= TRUE_PEAK_CLIP_THRESHOLD_LINEAR || tp_r >= TRUE_PEAK_CLIP_THRESHOLD_LINEAR;
        if tp_clipped {
            self.clip_latched = true;
        }
        let clipped = self.clip_in_bucket || tp_clipped;
        self.clip_in_bucket = false;

        LevelFrame {
            seq,
            peak_linear: [peak_l, peak_r],
            rms_linear: [rms_l, rms_r],
            true_peak_dbtp: linear_to_dbfs(tp_l.max(tp_r)),
            lufs_momentary: energy_to_lufs(m_mean),
            lufs_short_term: energy_to_lufs(s_mean),
            clipped,
        }
    }
}

/// Converts a linear amplitude to dBFS, clamped at [`METER_FLOOR_DB`].
#[must_use]
pub fn linear_to_dbfs(linear: f32) -> f32 {
    if !linear.is_finite() || linear <= 0.0 {
        return METER_FLOOR_DB;
    }
    let db = (20.0 * f64::from(linear).log10()) as f32;
    if db.is_finite() {
        db.max(METER_FLOOR_DB)
    } else {
        METER_FLOOR_DB
    }
}

#[inline]
fn energy_to_lufs(mean_square: f64) -> f32 {
    if !mean_square.is_finite() || mean_square <= 0.0 {
        return METER_FLOOR_DB;
    }
    let lufs = (LOUDNESS_OFFSET_DB + 10.0 * mean_square.log10()) as f32;
    if lufs.is_finite() {
        lufs.max(METER_FLOOR_DB)
    } else {
        METER_FLOOR_DB
    }
}
