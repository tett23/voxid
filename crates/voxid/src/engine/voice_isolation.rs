//! Integrated neural noise suppression (`nnnoiseless`) and pure-Rust PB-FDAF
//! acoustic echo cancellation processor (`VoiceIsolation`, root ADR 0193).

use std::collections::BTreeMap;
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

use crate::config::{MAX_BUFFER_FRAMES, VoiceIsolationPreset};
use crate::mixer::StereoFrame;

use super::compiled_graph::{BiquadKind, BiquadState, GraphNodeParamKey, sanitize_sample};
use super::smoothing::{SmoothedParam, crossfade_wet_dry, smoothing_samples_for_rate};

/// Fixed internal RNNoise/AEC processing frame length in samples at 48 kHz (10.0 ms).
pub const VOICE_ISOLATION_FRAME_SAMPLES: usize = 480;

/// Maximum manual reference delay offset supported by the AEC ring buffer (ms).
pub const VOICE_ISOLATION_MAX_DELAY_MS: f32 = 200.0;

const INTERNAL_SAMPLE_RATE_HZ: u32 = 48_000;
const FIFO_CAPACITY: usize = VOICE_ISOLATION_FRAME_SAMPLES + MAX_BUFFER_FRAMES as usize;
const SUBBLOCK_LEN: usize = 240;
const FILTER_LEN: usize = 240;
const FFT_SIZE: usize = 512;
const FFT_BINS: usize = FFT_SIZE / 2 + 1;
const OVERLAP_LEN: usize = FFT_SIZE - SUBBLOCK_LEN; // 272
const NUM_PARTITIONS: usize = 16; // 16 * 240 = 3840 samples (80 ms reverb tail @ 48 kHz)
const REF_RING_LEN: usize = 13_440; // 280 ms @ 48 kHz
const MAX_MANUAL_DELAY_SAMPLES: usize = 9_600; // 200 ms @ 48 kHz
const DECIM_FACTOR: usize = 4; // 48 kHz -> 12 kHz
const DELAY_EST_REF_LEN: usize = 4_096; // ~341 ms @ 12 kHz
const DELAY_EST_MIC_LEN: usize = 1_024; // ~85 ms @ 12 kHz
const DELAY_EST_MAX_LAG_12K: usize = MAX_MANUAL_DELAY_SAMPLES / DECIM_FACTOR; // 2400
const DELAY_EST_INTERVAL_FRAMES: usize = 8; // run every 80 ms when auto-estimating
const DELAY_GUARD_MARGIN_SAMPLES: usize = 60; // keep small negative jitter strictly causal
const HPF_CUTOFF_HZ: f32 = 80.0;
const NNNOISELESS_SCALE: f32 = 32_768.0;
const NNNOISELESS_INV_SCALE: f32 = 1.0 / 32_768.0;
const MONO_DIFF_EPS: f32 = 1e-7;

const MIN_STRENGTH: f32 = 0.0;
const MAX_STRENGTH: f32 = 1.0;
const MIN_DELAY_MS: f32 = 0.0;
const MIN_GATE_THRESHOLD_DB: f32 = -90.0;
const MAX_GATE_THRESHOLD_DB: f32 = -20.0;
const GATE_ATTACK_MS: f32 = 3.0;
const GATE_RELEASE_MS: f32 = 60.0;

#[inline]
fn clamp_finite(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

fn param_as_f32(val: &toml::Value) -> Option<f32> {
    match val {
        toml::Value::Float(v) if v.is_finite() => Some(*v as f32),
        toml::Value::Integer(v) => Some(*v as f32),
        _ => None,
    }
}

fn param_as_bool(val: &toml::Value) -> Option<bool> {
    match val {
        toml::Value::Boolean(b) => Some(*b),
        toml::Value::Integer(0) => Some(false),
        toml::Value::Integer(1) => Some(true),
        _ => None,
    }
}

fn param_as_preset(val: &toml::Value) -> Option<VoiceIsolationPreset> {
    match val {
        toml::Value::String(s) => VoiceIsolationPreset::parse(s),
        toml::Value::Integer(v @ 0..=3) => Some(VoiceIsolationPreset::from_param_f32(*v as f32)),
        _ => None,
    }
}

#[inline]
fn db_to_lin_floor(db: f32) -> f32 {
    10.0_f32.powf(db * 0.05)
}

#[inline]
fn sanitize_frame(frame: StereoFrame) -> StereoFrame {
    [sanitize_sample(frame[0]), sanitize_sample(frame[1])]
}

/// Fixed-capacity ring FIFO for stereo frames with O(1) push/pop and zero allocation.
#[derive(Debug, Clone, PartialEq)]
struct StereoFifo {
    buf: Box<[StereoFrame]>,
    head: usize,
    len: usize,
}

impl StereoFifo {
    fn new(capacity: usize) -> Self {
        Self {
            buf: vec![[0.0, 0.0]; capacity].into_boxed_slice(),
            head: 0,
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.buf.fill([0.0, 0.0]);
        self.head = 0;
        self.len = 0;
    }

    fn prefill_silence(&mut self, count: usize) {
        self.clear();
        self.len = count.min(self.buf.len());
    }

    #[inline]
    fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn push(&mut self, frame: StereoFrame) {
        let cap = self.buf.len();
        if self.len >= cap {
            return;
        }
        let mut idx = self.head + self.len;
        if idx >= cap {
            idx -= cap;
        }
        self.buf[idx] = frame;
        self.len += 1;
    }

    #[inline]
    fn pop(&mut self) -> StereoFrame {
        if self.len == 0 {
            return [0.0, 0.0];
        }
        let frame = self.buf[self.head];
        self.head += 1;
        if self.head == self.buf.len() {
            self.head = 0;
        }
        self.len -= 1;
        frame
    }

    fn pop_into(&mut self, dst: &mut [StereoFrame]) {
        for slot in dst {
            *slot = self.pop();
        }
    }

    fn push_slice(&mut self, src: &[StereoFrame]) {
        for &frame in src {
            self.push(frame);
        }
    }
}

/// Precomputed radix-2 Cooley-Tukey 512-point complex FFT tables (zero-alloc, zero TLS).
#[derive(Debug, Clone, PartialEq)]
struct Fft512 {
    bit_rev: [usize; FFT_SIZE],
    twiddle_cos: [f32; FFT_SIZE / 2],
    twiddle_sin: [f32; FFT_SIZE / 2],
}

impl Fft512 {
    fn new() -> Box<Self> {
        let bits = FFT_SIZE.trailing_zeros();
        let mut bit_rev = [0usize; FFT_SIZE];
        for (i, slot) in bit_rev.iter_mut().enumerate() {
            *slot = i.reverse_bits() >> (usize::BITS - bits);
        }
        let mut twiddle_cos = [0.0f32; FFT_SIZE / 2];
        let mut twiddle_sin = [0.0f32; FFT_SIZE / 2];
        for k in 0..(FFT_SIZE / 2) {
            let angle = -TAU * (k as f32) / (FFT_SIZE as f32);
            twiddle_cos[k] = angle.cos();
            twiddle_sin[k] = angle.sin();
        }
        Box::new(Self {
            bit_rev,
            twiddle_cos,
            twiddle_sin,
        })
    }

    #[inline]
    fn fft_in_place(&self, re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
        for (i, &j) in self.bit_rev.iter().enumerate() {
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= FFT_SIZE {
            let half = size / 2;
            let step = FFT_SIZE / size;
            let mut start = 0;
            while start < FFT_SIZE {
                for k in 0..half {
                    let tw = k * step;
                    let wr = self.twiddle_cos[tw];
                    let wi = self.twiddle_sin[tw];
                    let i0 = start + k;
                    let i1 = i0 + half;
                    let tr = wr * re[i1] - wi * im[i1];
                    let ti = wr * im[i1] + wi * re[i1];
                    re[i1] = re[i0] - tr;
                    im[i1] = im[i0] - ti;
                    re[i0] += tr;
                    im[i0] += ti;
                }
                start += size;
            }
            size <<= 1;
        }
    }

    #[inline]
    fn ifft_in_place(&self, re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
        for v in im.iter_mut() {
            *v = -*v;
        }
        self.fft_in_place(re, im);
        let inv_n = 1.0 / (FFT_SIZE as f32);
        for i in 0..FFT_SIZE {
            re[i] *= inv_n;
            im[i] = -im[i] * inv_n;
        }
    }
}

/// 12 kHz decimated normalized cross-correlation delay estimator.
#[derive(Debug, Clone, PartialEq)]
struct DelayEstimator {
    ref_12k: Box<[f32]>,
    mic_12k: Box<[f32]>,
    ref_pos: usize,
    mic_pos: usize,
    ref_acc: f32,
    mic_acc: f32,
    decim_count: usize,
    samples_collected: usize,
    frame_countdown: usize,
    estimated_delay_samples: usize,
    best_corr: f32,
}

impl DelayEstimator {
    fn new() -> Self {
        Self {
            ref_12k: vec![0.0; DELAY_EST_REF_LEN].into_boxed_slice(),
            mic_12k: vec![0.0; DELAY_EST_MIC_LEN].into_boxed_slice(),
            ref_pos: 0,
            mic_pos: 0,
            ref_acc: 0.0,
            mic_acc: 0.0,
            decim_count: 0,
            samples_collected: 0,
            frame_countdown: 2,
            estimated_delay_samples: 0,
            best_corr: 0.0,
        }
    }

    fn reset(&mut self) {
        self.ref_12k.fill(0.0);
        self.mic_12k.fill(0.0);
        self.ref_pos = 0;
        self.mic_pos = 0;
        self.ref_acc = 0.0;
        self.mic_acc = 0.0;
        self.decim_count = 0;
        self.samples_collected = 0;
        self.frame_countdown = 2;
        self.estimated_delay_samples = 0;
        self.best_corr = 0.0;
    }

    fn push_samples(&mut self, ref_sample: f32, mic_sample: f32) {
        self.ref_acc += sanitize_sample(ref_sample);
        self.mic_acc += sanitize_sample(mic_sample);
        self.decim_count += 1;
        if self.decim_count == DECIM_FACTOR {
            self.ref_12k[self.ref_pos] = self.ref_acc * 0.25;
            self.mic_12k[self.mic_pos] = self.mic_acc * 0.25;
            self.ref_pos = (self.ref_pos + 1) % DELAY_EST_REF_LEN;
            self.mic_pos = (self.mic_pos + 1) % DELAY_EST_MIC_LEN;
            self.ref_acc = 0.0;
            self.mic_acc = 0.0;
            self.decim_count = 0;
            if self.samples_collected < DELAY_EST_REF_LEN {
                self.samples_collected += 1;
            }
        }
    }

    fn maybe_update(&mut self, ref_energy: f32, mic_energy: f32) -> Option<usize> {
        if self.frame_countdown > 0 {
            self.frame_countdown -= 1;
            return None;
        }
        self.frame_countdown = DELAY_EST_INTERVAL_FRAMES;

        if self.samples_collected < 512 || ref_energy < 1e-6 || mic_energy < 1e-6 {
            return None;
        }

        // Coarse search at 12 kHz with stride 4 on lags and stride 2 on window samples.
        const WIN_LEN: usize = 384; // 32 ms @ 12 kHz
        const COARSE_WIN_STEP: usize = 2;
        const COARSE_LAG_STEP: usize = 4;

        let max_lag = DELAY_EST_MAX_LAG_12K.min(self.samples_collected.saturating_sub(WIN_LEN));
        if max_lag < 8 {
            return None;
        }

        let mut mic_e = 0.0f32;
        for m in (0..WIN_LEN).step_by(COARSE_WIN_STEP) {
            let idx = (self.mic_pos + DELAY_EST_MIC_LEN - 1 - m) % DELAY_EST_MIC_LEN;
            let v = self.mic_12k[idx];
            mic_e += v * v;
        }
        if mic_e < 1e-6 {
            return None;
        }

        let mut best_lag = self.estimated_delay_samples / DECIM_FACTOR;
        let mut best_score = 0.0f32;

        let mut lag = 0usize;
        while lag <= max_lag {
            let mut dot = 0.0f32;
            let mut ref_e = 0.0f32;
            let mut m = 0usize;
            while m < WIN_LEN {
                let mic_idx = (self.mic_pos + DELAY_EST_MIC_LEN - 1 - m) % DELAY_EST_MIC_LEN;
                let ref_idx = (self.ref_pos + DELAY_EST_REF_LEN - 1 - m - lag) % DELAY_EST_REF_LEN;
                let mv = self.mic_12k[mic_idx];
                let rv = self.ref_12k[ref_idx];
                dot += mv * rv;
                ref_e += rv * rv;
                m += COARSE_WIN_STEP;
            }
            let denom = (mic_e * ref_e).sqrt() + 1e-9;
            let score = dot.abs() / denom;
            if score > best_score {
                best_score = score;
                best_lag = lag;
            }
            lag += COARSE_LAG_STEP;
        }

        // Fine search around coarse peak at stride 1.
        let fine_start = best_lag.saturating_sub(COARSE_LAG_STEP * 2);
        let fine_end = (best_lag + COARSE_LAG_STEP * 2).min(max_lag);
        for fl in fine_start..=fine_end {
            let mut dot = 0.0f32;
            let mut ref_e = 0.0f32;
            let mut m = 0usize;
            while m < WIN_LEN {
                let mic_idx = (self.mic_pos + DELAY_EST_MIC_LEN - 1 - m) % DELAY_EST_MIC_LEN;
                let ref_idx = (self.ref_pos + DELAY_EST_REF_LEN - 1 - m - fl) % DELAY_EST_REF_LEN;
                let mv = self.mic_12k[mic_idx];
                let rv = self.ref_12k[ref_idx];
                dot += mv * rv;
                ref_e += rv * rv;
                m += COARSE_WIN_STEP;
            }
            let denom = (mic_e * ref_e).sqrt() + 1e-9;
            let score = dot.abs() / denom;
            if score > best_score {
                best_score = score;
                best_lag = fl;
            }
        }

        // Apply hysteresis so noisy/double-talk frames do not jitter delay alignment.
        if best_score > 0.35 && best_score >= self.best_corr * 0.85 {
            let raw_samples = best_lag * DECIM_FACTOR;
            let aligned = raw_samples.saturating_sub(DELAY_GUARD_MARGIN_SAMPLES);
            // Only signal a jump when delay changes by more than half a subblock (120 samples).
            let changed = aligned.abs_diff(self.estimated_delay_samples) > SUBBLOCK_LEN / 2;
            self.best_corr = best_score.max(self.best_corr * 0.92);
            if changed {
                self.estimated_delay_samples = aligned.min(MAX_MANUAL_DELAY_SAMPLES);
                return Some(self.estimated_delay_samples);
            }
        } else {
            self.best_corr *= 0.95;
        }
        None
    }
}

/// Partitioned Block Frequency-Domain Adaptive Filter (PB-FDAF) AEC + DTD + RES.
///
/// Dimensions (root ADR 0193):
/// - Subblock length `B = 240` (5 ms @ 48 kHz)
/// - Partition filter length `L_h = 240`
/// - FFT length `N = 512` (`B + L_h - 1 = 479 <= 512`)
/// - Partitions `P = 16` (`3840` samples = 80 ms reverb tail)
#[derive(Debug, Clone, PartialEq)]
struct PbFdafAec {
    fft: Box<Fft512>,
    ref_ring: Box<[f32]>,
    ref_write_pos: usize,
    active_delay_samples: usize,
    delay_estimator: DelayEstimator,

    x_time: Box<[f32; FFT_SIZE]>,
    x_freq_re: Box<[[f32; FFT_BINS]; NUM_PARTITIONS]>,
    x_freq_im: Box<[[f32; FFT_BINS]; NUM_PARTITIONS]>,
    w_re: Box<[[f32; FFT_BINS]; NUM_PARTITIONS]>,
    w_im: Box<[[f32; FFT_BINS]; NUM_PARTITIONS]>,
    part_head: usize,

    mic_overlap: Box<[f32; OVERLAP_LEN]>,
    err_overlap: Box<[f32; OVERLAP_LEN]>,

    s_xx: Box<[f32; FFT_BINS]>,
    s_yy: Box<[f32; FFT_BINS]>,
    s_dd: Box<[f32; FFT_BINS]>,
    s_yd_re: Box<[f32; FFT_BINS]>,
    s_yd_im: Box<[f32; FFT_BINS]>,
    s_ee: Box<[f32; FFT_BINS]>,
    s_ye_re: Box<[f32; FFT_BINS]>,
    s_ye_im: Box<[f32; FFT_BINS]>,
    res_gain: Box<[f32; FFT_BINS]>,

    ref_pow_ema: f32,
    mic_pow_ema: f32,
    echo_pow_ema: f32,
    err_pow_ema: f32,
    ref_peak_pow: f32,
    subblocks_active: u32,
    erle_ema_db: f32,

    // Preallocated FFT scratch buffers.
    fft_re: Box<[f32; FFT_SIZE]>,
    fft_im: Box<[f32; FFT_SIZE]>,
    y_hat_re: Box<[f32; FFT_BINS]>,
    y_hat_im: Box<[f32; FFT_BINS]>,
    d_re: Box<[f32; FFT_BINS]>,
    d_im: Box<[f32; FFT_BINS]>,
    e_re: Box<[f32; FFT_BINS]>,
    e_im: Box<[f32; FFT_BINS]>,
    grad_re: Box<[f32; FFT_SIZE]>,
    grad_im: Box<[f32; FFT_SIZE]>,
    sub_ref: [f32; SUBBLOCK_LEN],
    sub_mic_mono: [f32; SUBBLOCK_LEN],
    sub_y_hat: [f32; SUBBLOCK_LEN],
}

impl PbFdafAec {
    fn new() -> Self {
        Self {
            fft: Fft512::new(),
            ref_ring: vec![0.0; REF_RING_LEN].into_boxed_slice(),
            ref_write_pos: 0,
            active_delay_samples: 0,
            delay_estimator: DelayEstimator::new(),

            x_time: Box::new([0.0; FFT_SIZE]),
            x_freq_re: vec![[0.0; FFT_BINS]; NUM_PARTITIONS]
                .into_boxed_slice()
                .try_into()
                .expect("fixed partition array"),
            x_freq_im: vec![[0.0; FFT_BINS]; NUM_PARTITIONS]
                .into_boxed_slice()
                .try_into()
                .expect("fixed partition array"),
            w_re: vec![[0.0; FFT_BINS]; NUM_PARTITIONS]
                .into_boxed_slice()
                .try_into()
                .expect("fixed partition array"),
            w_im: vec![[0.0; FFT_BINS]; NUM_PARTITIONS]
                .into_boxed_slice()
                .try_into()
                .expect("fixed partition array"),
            part_head: 0,

            mic_overlap: Box::new([0.0; OVERLAP_LEN]),
            err_overlap: Box::new([0.0; OVERLAP_LEN]),

            s_xx: Box::new([0.0; FFT_BINS]),
            s_yy: Box::new([0.0; FFT_BINS]),
            s_dd: Box::new([0.0; FFT_BINS]),
            s_yd_re: Box::new([0.0; FFT_BINS]),
            s_yd_im: Box::new([0.0; FFT_BINS]),
            s_ee: Box::new([0.0; FFT_BINS]),
            s_ye_re: Box::new([0.0; FFT_BINS]),
            s_ye_im: Box::new([0.0; FFT_BINS]),
            res_gain: Box::new([1.0; FFT_BINS]),

            ref_pow_ema: 0.0,
            mic_pow_ema: 0.0,
            echo_pow_ema: 0.0,
            err_pow_ema: 0.0,
            ref_peak_pow: 0.0,
            subblocks_active: 0,
            erle_ema_db: 0.0,

            fft_re: Box::new([0.0; FFT_SIZE]),
            fft_im: Box::new([0.0; FFT_SIZE]),
            y_hat_re: Box::new([0.0; FFT_BINS]),
            y_hat_im: Box::new([0.0; FFT_BINS]),
            d_re: Box::new([0.0; FFT_BINS]),
            d_im: Box::new([0.0; FFT_BINS]),
            e_re: Box::new([0.0; FFT_BINS]),
            e_im: Box::new([0.0; FFT_BINS]),
            grad_re: Box::new([0.0; FFT_SIZE]),
            grad_im: Box::new([0.0; FFT_SIZE]),
            sub_ref: [0.0; SUBBLOCK_LEN],
            sub_mic_mono: [0.0; SUBBLOCK_LEN],
            sub_y_hat: [0.0; SUBBLOCK_LEN],
        }
    }

    fn reset_weights(&mut self) {
        for p in 0..NUM_PARTITIONS {
            self.w_re[p].fill(0.0);
            self.w_im[p].fill(0.0);
        }
        self.s_yy.fill(0.0);
        self.s_yd_re.fill(0.0);
        self.s_yd_im.fill(0.0);
        self.s_ee.fill(0.0);
        self.s_ye_re.fill(0.0);
        self.s_ye_im.fill(0.0);
        self.res_gain.fill(1.0);
        self.echo_pow_ema = 0.0;
        self.err_pow_ema = 0.0;
        self.subblocks_active = 0;
        self.erle_ema_db = 0.0;
    }

    fn reset(&mut self) {
        self.ref_ring.fill(0.0);
        self.ref_write_pos = 0;
        self.active_delay_samples = 0;
        self.delay_estimator.reset();
        self.x_time.fill(0.0);
        for p in 0..NUM_PARTITIONS {
            self.x_freq_re[p].fill(0.0);
            self.x_freq_im[p].fill(0.0);
            self.w_re[p].fill(0.0);
            self.w_im[p].fill(0.0);
        }
        self.part_head = 0;
        self.mic_overlap.fill(0.0);
        self.err_overlap.fill(0.0);
        self.s_xx.fill(0.0);
        self.s_yy.fill(0.0);
        self.s_dd.fill(0.0);
        self.s_yd_re.fill(0.0);
        self.s_yd_im.fill(0.0);
        self.s_ee.fill(0.0);
        self.s_ye_re.fill(0.0);
        self.s_ye_im.fill(0.0);
        self.res_gain.fill(1.0);
        self.ref_pow_ema = 0.0;
        self.mic_pow_ema = 0.0;
        self.echo_pow_ema = 0.0;
        self.err_pow_ema = 0.0;
        self.ref_peak_pow = 0.0;
        self.subblocks_active = 0;
        self.erle_ema_db = 0.0;
        self.fft_re.fill(0.0);
        self.fft_im.fill(0.0);
        self.y_hat_re.fill(0.0);
        self.y_hat_im.fill(0.0);
        self.d_re.fill(0.0);
        self.d_im.fill(0.0);
        self.e_re.fill(0.0);
        self.e_im.fill(0.0);
        self.grad_re.fill(0.0);
        self.grad_im.fill(0.0);
        self.sub_ref.fill(0.0);
        self.sub_mic_mono.fill(0.0);
        self.sub_y_hat.fill(0.0);
    }

    fn process_frame(
        &mut self,
        mic: &mut [StereoFrame; VOICE_ISOLATION_FRAME_SAMPLES],
        ref_mono: &[f32; VOICE_ISOLATION_FRAME_SAMPLES],
        aec_strength: f32,
        manual_delay_ms: f32,
        res_strength: f32,
    ) {
        let mut ref_energy = 0.0f32;
        let mut mic_energy = 0.0f32;
        for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
            let r = sanitize_sample(ref_mono[i]);
            let m = 0.5 * (sanitize_sample(mic[i][0]) + sanitize_sample(mic[i][1]));
            self.delay_estimator.push_samples(r, m);
            ref_energy += r * r;
            mic_energy += m * m;
        }
        ref_energy /= VOICE_ISOLATION_FRAME_SAMPLES as f32;
        mic_energy /= VOICE_ISOLATION_FRAME_SAMPLES as f32;

        if manual_delay_ms > 0.0 {
            let target_delay = ((manual_delay_ms * 48.0).round() as usize)
                .min(MAX_MANUAL_DELAY_SAMPLES)
                .saturating_sub(DELAY_GUARD_MARGIN_SAMPLES);
            if target_delay != self.active_delay_samples {
                self.active_delay_samples = target_delay;
                self.reset_weights();
            }
        } else if let Some(est_delay) = self.delay_estimator.maybe_update(ref_energy, mic_energy) {
            self.active_delay_samples = est_delay;
            self.reset_weights();
        }

        // Process the 480-sample frame as two 240-sample subblocks.
        for sb in 0..2 {
            let start = sb * SUBBLOCK_LEN;
            self.process_subblock(
                &mut mic[start..start + SUBBLOCK_LEN],
                &ref_mono[start..start + SUBBLOCK_LEN],
                aec_strength,
                res_strength,
            );
        }
    }

    fn process_subblock(
        &mut self,
        mic: &mut [StereoFrame],
        ref_in: &[f32],
        aec_strength: f32,
        res_strength: f32,
    ) {
        // 1. Push reference subblock into ring and read delayed reference window.
        let delay = self.active_delay_samples.min(MAX_MANUAL_DELAY_SAMPLES);
        for (i, &r_raw) in ref_in.iter().enumerate() {
            let r = sanitize_sample(r_raw);
            self.ref_ring[self.ref_write_pos] = r;
            let read_idx = (self.ref_write_pos + REF_RING_LEN - delay) % REF_RING_LEN;
            self.sub_ref[i] = self.ref_ring[read_idx];
            self.ref_write_pos += 1;
            if self.ref_write_pos == REF_RING_LEN {
                self.ref_write_pos = 0;
            }
        }

        // 2. Shift overlap-save reference buffer and compute FFT of latest partition.
        self.x_time.copy_within(SUBBLOCK_LEN..FFT_SIZE, 0);
        self.x_time[OVERLAP_LEN..FFT_SIZE].copy_from_slice(&self.sub_ref);
        self.fft_re.copy_from_slice(&*self.x_time);
        self.fft_im.fill(0.0);
        self.fft.fft_in_place(&mut self.fft_re, &mut self.fft_im);

        self.x_freq_re[self.part_head].copy_from_slice(&self.fft_re[..FFT_BINS]);
        self.x_freq_im[self.part_head].copy_from_slice(&self.fft_im[..FFT_BINS]);

        // 3. Linear echo prediction Y_hat(k) = sum_p W_p(k) * X_p(k).
        self.y_hat_re.fill(0.0);
        self.y_hat_im.fill(0.0);
        for p in 0..NUM_PARTITIONS {
            let h_idx = (self.part_head + NUM_PARTITIONS - p) % NUM_PARTITIONS;
            let xr = &self.x_freq_re[h_idx];
            let xi = &self.x_freq_im[h_idx];
            let wr = &self.w_re[p];
            let wi = &self.w_im[p];
            for k in 0..FFT_BINS {
                self.y_hat_re[k] += wr[k] * xr[k] - wi[k] * xi[k];
                self.y_hat_im[k] += wr[k] * xi[k] + wi[k] * xr[k];
            }
        }

        // Inverse FFT of Y_hat to obtain valid time-domain samples [OVERLAP_LEN..FFT_SIZE].
        self.fft_re[..FFT_BINS].copy_from_slice(&*self.y_hat_re);
        self.fft_im[..FFT_BINS].copy_from_slice(&*self.y_hat_im);
        self.fft_im[0] = 0.0;
        self.fft_im[FFT_BINS - 1] = 0.0;
        for k in 1..(FFT_BINS - 1) {
            self.fft_re[FFT_SIZE - k] = self.fft_re[k];
            self.fft_im[FFT_SIZE - k] = -self.fft_im[k];
        }
        self.fft.ifft_in_place(&mut self.fft_re, &mut self.fft_im);
        self.sub_y_hat
            .copy_from_slice(&self.fft_re[OVERLAP_LEN..FFT_SIZE]);

        // 4. Subtract echo prediction from mic signal (mono path drives adaptation).
        let mut ref_pow = 0.0f32;
        let mut mic_pow = 0.0f32;
        let mut echo_pow = 0.0f32;
        let mut err_pow = 0.0f32;
        let mut max_ref_abs = 0.0f32;
        let mut max_mic_abs = 0.0f32;

        for i in 0..SUBBLOCK_LEN {
            let ml = sanitize_sample(mic[i][0]);
            let mr = sanitize_sample(mic[i][1]);
            let m_mono = 0.5 * (ml + mr);
            let r = self.sub_ref[i];
            let yh = sanitize_sample(self.sub_y_hat[i]);
            let err = sanitize_sample(m_mono - yh);

            self.sub_mic_mono[i] = m_mono;
            ref_pow += r * r;
            mic_pow += m_mono * m_mono;
            echo_pow += yh * yh;
            err_pow += err * err;
            max_ref_abs = max_ref_abs.max(r.abs());
            max_mic_abs = max_mic_abs.max(m_mono.abs());
        }
        let inv_b = 1.0 / (SUBBLOCK_LEN as f32);
        ref_pow *= inv_b;
        mic_pow *= inv_b;
        echo_pow *= inv_b;
        err_pow *= inv_b;

        self.ref_pow_ema = 0.90 * self.ref_pow_ema + 0.10 * ref_pow;
        self.mic_pow_ema = 0.90 * self.mic_pow_ema + 0.10 * mic_pow;
        self.echo_pow_ema = 0.90 * self.echo_pow_ema + 0.10 * echo_pow;
        self.err_pow_ema = 0.90 * self.err_pow_ema + 0.10 * err_pow;
        self.ref_peak_pow = ref_pow.max(self.ref_peak_pow * 0.96);

        // Safety divergence guard (I6): if output power > 1.5 * input power, reset weights and pass dry.
        if self.subblocks_active > 8 && mic_pow > 1e-5 && err_pow > 1.5 * mic_pow {
            self.reset_weights();
            self.advance_partition();
            return;
        }

        // Update total reference power spectrum across partitions.
        let alpha_xx = 0.80f32;
        for k in 0..FFT_BINS {
            let mut sum_x2 = 0.0f32;
            for p in 0..NUM_PARTITIONS {
                let h_idx = (self.part_head + NUM_PARTITIONS - p) % NUM_PARTITIONS;
                let xr = self.x_freq_re[h_idx][k];
                let xi = self.x_freq_im[h_idx][k];
                sum_x2 += xr * xr + xi * xi;
            }
            self.s_xx[k] = alpha_xx * self.s_xx[k] + (1.0 - alpha_xx) * sum_x2;
        }

        // Compute mic FFT and error FFT (zero-padded overlap-save error) for DTD & adaptation.
        self.fft_re[..OVERLAP_LEN].copy_from_slice(&*self.mic_overlap);
        self.fft_re[OVERLAP_LEN..FFT_SIZE].copy_from_slice(&self.sub_mic_mono);
        self.fft_im.fill(0.0);
        self.fft.fft_in_place(&mut self.fft_re, &mut self.fft_im);
        self.d_re.copy_from_slice(&self.fft_re[..FFT_BINS]);
        self.d_im.copy_from_slice(&self.fft_im[..FFT_BINS]);

        // Shift mic overlap buffer.
        self.mic_overlap.copy_within(SUBBLOCK_LEN..OVERLAP_LEN, 0);
        self.mic_overlap[OVERLAP_LEN - SUBBLOCK_LEN..OVERLAP_LEN]
            .copy_from_slice(&self.sub_mic_mono);

        // Build overlap-save error time block (first OVERLAP_LEN = 0, tail = m_mono - y_hat).
        self.fft_re[..OVERLAP_LEN].fill(0.0);
        for i in 0..SUBBLOCK_LEN {
            self.fft_re[OVERLAP_LEN + i] =
                sanitize_sample(self.sub_mic_mono[i] - self.sub_y_hat[i]);
        }
        self.fft_im.fill(0.0);
        self.fft.fft_in_place(&mut self.fft_re, &mut self.fft_im);
        self.e_re.copy_from_slice(&self.fft_re[..FFT_BINS]);
        self.e_im.copy_from_slice(&self.fft_im[..FFT_BINS]);

        // 5. Double-Talk Detection (Geigel ratio + frequency-domain coherence).
        let alpha_coh = 0.85f32;
        let mut sum_yd_sq = 0.0f32;
        let mut sum_yy_dd = 0.0f32;
        let mut sum_ye_sq = 0.0f32;
        let mut sum_yy_ee = 0.0f32;
        for k in 1..(FFT_BINS - 1) {
            let yr = self.y_hat_re[k];
            let yi = self.y_hat_im[k];
            let dr = self.d_re[k];
            let di = self.d_im[k];
            let er = self.e_re[k];
            let ei = self.e_im[k];

            let yy = yr * yr + yi * yi;
            let dd = dr * dr + di * di;
            let ee = er * er + ei * ei;

            self.s_yy[k] = alpha_coh * self.s_yy[k] + (1.0 - alpha_coh) * yy;
            self.s_dd[k] = alpha_coh * self.s_dd[k] + (1.0 - alpha_coh) * dd;
            self.s_ee[k] = alpha_coh * self.s_ee[k] + (1.0 - alpha_coh) * ee;

            let ydr = yr * dr + yi * di;
            let ydi = yi * dr - yr * di;
            self.s_yd_re[k] = alpha_coh * self.s_yd_re[k] + (1.0 - alpha_coh) * ydr;
            self.s_yd_im[k] = alpha_coh * self.s_yd_im[k] + (1.0 - alpha_coh) * ydi;

            let yer = yr * er + yi * ei;
            let yei = yi * er - yr * ei;
            self.s_ye_re[k] = alpha_coh * self.s_ye_re[k] + (1.0 - alpha_coh) * yer;
            self.s_ye_im[k] = alpha_coh * self.s_ye_im[k] + (1.0 - alpha_coh) * yei;

            sum_yd_sq += self.s_yd_re[k] * self.s_yd_re[k] + self.s_yd_im[k] * self.s_yd_im[k];
            sum_yy_dd += self.s_yy[k] * self.s_dd[k];
            sum_ye_sq += self.s_ye_re[k] * self.s_ye_re[k] + self.s_ye_im[k] * self.s_ye_im[k];
            sum_yy_ee += self.s_yy[k] * self.s_ee[k];
        }

        let coh_yd = if sum_yy_dd > 1e-9 {
            (sum_yd_sq / sum_yy_dd).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let coh_ye = if sum_yy_ee > 1e-9 {
            (sum_ye_sq / sum_yy_ee).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let ref_peak_rms = self.ref_peak_pow.sqrt();
        let mic_rms = mic_pow.sqrt();
        let geigel_dt = ref_peak_rms > 1e-4
            && (mic_rms > 2.2 * ref_peak_rms || max_mic_abs > 3.5 * max_ref_abs.max(ref_peak_rms));

        // Track smoothed ERLE when filter predicts meaningful echo.
        let filter_engaged = self.subblocks_active > 16
            && self.echo_pow_ema > 1e-6
            && self.echo_pow_ema > 0.08 * self.mic_pow_ema;
        if filter_engaged && !geigel_dt && self.err_pow_ema > 1e-10 {
            let inst_erle = 10.0 * (self.mic_pow_ema / self.err_pow_ema).max(1.0).log10();
            if coh_yd > 0.45 {
                self.erle_ema_db = 0.92 * self.erle_ema_db + 0.08 * inst_erle;
            }
        }

        let coh_dt = filter_engaged && coh_yd < 0.35;
        let energy_dt = self.erle_ema_db > 6.0 && echo_pow > 1e-6 && mic_pow > 2.2 * echo_pow;
        let is_double_talk = geigel_dt || coh_dt || energy_dt;

        // 6. Adaptive gradient update with overlap-save constraint.
        let dtd_scale = if is_double_talk {
            0.0
        } else if filter_engaged && coh_yd < 0.6 {
            0.15
        } else {
            1.0
        };
        let mu = aec_strength * 0.45 * dtd_scale;

        if mu > 0.0 && ref_pow > 1e-7 {
            let mut mean_xx = 0.0f32;
            for k in 0..FFT_BINS {
                mean_xx += self.s_xx[k];
            }
            mean_xx /= FFT_BINS as f32;
            let reg = (mean_xx * 0.05).max(1e-5);

            for p in 0..NUM_PARTITIONS {
                let h_idx = (self.part_head + NUM_PARTITIONS - p) % NUM_PARTITIONS;
                let xr = &self.x_freq_re[h_idx];
                let xi = &self.x_freq_im[h_idx];

                for k in 0..FFT_BINS {
                    let scale = mu / (self.s_xx[k] + reg);
                    let er = self.e_re[k];
                    let ei = self.e_im[k];
                    // conj(X_p[k]) * E[k]
                    let gr = (xr[k] * er + xi[k] * ei) * scale;
                    let gi = (xr[k] * ei - xi[k] * er) * scale;
                    self.grad_re[k] = gr;
                    self.grad_im[k] = gi;
                }
                self.grad_im[0] = 0.0;
                self.grad_im[FFT_BINS - 1] = 0.0;
                for k in 1..(FFT_BINS - 1) {
                    self.grad_re[FFT_SIZE - k] = self.grad_re[k];
                    self.grad_im[FFT_SIZE - k] = -self.grad_im[k];
                }

                // Gradient constraint: keep first FILTER_LEN (240) taps, zero [240..512].
                self.fft.ifft_in_place(&mut self.grad_re, &mut self.grad_im);
                self.grad_re[FILTER_LEN..FFT_SIZE].fill(0.0);
                self.grad_im.fill(0.0);
                self.fft.fft_in_place(&mut self.grad_re, &mut self.grad_im);

                let wr = &mut self.w_re[p];
                let wi = &mut self.w_im[p];
                for k in 0..FFT_BINS {
                    wr[k] = sanitize_sample(wr[k] + self.grad_re[k]);
                    wi[k] = sanitize_sample(wi[k] + self.grad_im[k]);
                }
            }
            self.subblocks_active = self.subblocks_active.saturating_add(1);
        }

        // 7. Apply linear echo cancellation to L/R mic signal.
        for (i, frame) in mic.iter_mut().enumerate().take(SUBBLOCK_LEN) {
            let yh = sanitize_sample(self.sub_y_hat[i]);
            frame[0] = sanitize_sample(frame[0] - yh);
            frame[1] = sanitize_sample(frame[1] - yh);
        }

        // 8. Residual Echo Suppression (RES) post-filter.
        // Only suppress bins strongly correlated with residual echo so double-talk stays intact.
        if res_strength > 0.0 && filter_engaged && !is_double_talk && coh_ye > 0.10 {
            let dt_suppress_scale = ((coh_yd - 0.3) / 0.5).clamp(0.0, 1.0);
            let res_scale = res_strength * dt_suppress_scale;
            let floor = (1.0 - 0.85 * res_scale).max(0.08);
            for k in 0..FFT_BINS {
                let s_yy = self.s_yy[k];
                let s_ee = self.s_ee[k];
                let ye_sq = self.s_ye_re[k] * self.s_ye_re[k] + self.s_ye_im[k] * self.s_ye_im[k];
                let bin_coh = if s_yy * s_ee > 1e-12 {
                    (ye_sq / (s_yy * s_ee)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let target_g = (1.0 - res_scale * bin_coh * 1.5).clamp(floor, 1.0);
                self.res_gain[k] = 0.7 * self.res_gain[k] + 0.3 * target_g;
            }
            // Compute scalar broadband residual attenuation when echo residual is tightly correlated,
            // preserving stereo imaging and avoiding overlap-save edge clicks.
            let mut mean_g = 0.0f32;
            let mut weight_sum = 0.0f32;
            for k in 1..(FFT_BINS - 1) {
                let w = self.s_ee[k] + 1e-9;
                mean_g += self.res_gain[k] * w;
                weight_sum += w;
            }
            let gain = if weight_sum > 0.0 {
                (mean_g / weight_sum).clamp(floor, 1.0)
            } else {
                1.0
            };
            // Smoothly interpolate across the subblock using the previous error overlap scalar.
            let prev_g = self.err_overlap[0].clamp(0.05, 1.0);
            self.err_overlap[0] = gain;
            let inv_b = 1.0 / (SUBBLOCK_LEN as f32);
            for (i, frame) in mic.iter_mut().enumerate().take(SUBBLOCK_LEN) {
                let g = prev_g + (gain - prev_g) * ((i + 1) as f32 * inv_b);
                frame[0] = sanitize_sample(frame[0] * g);
                frame[1] = sanitize_sample(frame[1] * g);
            }
        } else {
            let prev_g = self.err_overlap[0].clamp(0.05, 1.0);
            self.err_overlap[0] = 1.0;
            if (1.0 - prev_g).abs() > 1e-4 {
                let inv_b = 1.0 / (SUBBLOCK_LEN as f32);
                for (i, frame) in mic.iter_mut().enumerate().take(SUBBLOCK_LEN) {
                    let g = prev_g + (1.0 - prev_g) * ((i + 1) as f32 * inv_b);
                    frame[0] = sanitize_sample(frame[0] * g);
                    frame[1] = sanitize_sample(frame[1] * g);
                }
            }
        }

        self.advance_partition();
    }

    #[inline]
    fn advance_partition(&mut self) {
        self.part_head += 1;
        if self.part_head == NUM_PARTITIONS {
            self.part_head = 0;
        }
    }
}

/// Wrapper around `nnnoiseless::DenoiseState` providing `Debug` and `PartialEq`
/// so `VoiceIsolationProcessor` satisfies `CompiledNode`'s derived traits.
#[cfg(feature = "neural-ns")]
struct NeuralNsChannel(Box<nnnoiseless::DenoiseState<'static>>);

#[cfg(feature = "neural-ns")]
impl std::fmt::Debug for NeuralNsChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NeuralNsChannel").finish_non_exhaustive()
    }
}

#[cfg(feature = "neural-ns")]
impl Clone for NeuralNsChannel {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

#[cfg(feature = "neural-ns")]
impl PartialEq for NeuralNsChannel {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[cfg(feature = "neural-ns")]
impl NeuralNsChannel {
    fn new() -> Self {
        Self(nnnoiseless::DenoiseState::new())
    }

    fn reset(&mut self) {
        self.0 = nnnoiseless::DenoiseState::new();
    }

    #[inline]
    fn process_frame(
        &mut self,
        output: &mut [f32; VOICE_ISOLATION_FRAME_SAMPLES],
        input: &[f32; VOICE_ISOLATION_FRAME_SAMPLES],
    ) -> f32 {
        self.0.process_frame(output, input)
    }
}

/// Pure-Rust fallback spectral Wiener noise suppressor used only when
/// compiled with `--no-default-features` (without `neural-ns`).
#[cfg(not(feature = "neural-ns"))]
#[derive(Debug, Clone, PartialEq)]
struct FallbackSpectralNs {
    fft: Box<Fft512>,
    noise_psd: Box<[f32; FFT_BINS]>,
    re: Box<[f32; FFT_SIZE]>,
    im: Box<[f32; FFT_SIZE]>,
    window: Box<[f32; VOICE_ISOLATION_FRAME_SAMPLES]>,
    initialized: bool,
}

#[cfg(not(feature = "neural-ns"))]
impl FallbackSpectralNs {
    fn new() -> Self {
        let mut window = Box::new([0.0f32; VOICE_ISOLATION_FRAME_SAMPLES]);
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (TAU * i as f32 / VOICE_ISOLATION_FRAME_SAMPLES as f32).cos());
        }
        Self {
            fft: Fft512::new(),
            noise_psd: Box::new([1e-6; FFT_BINS]),
            re: Box::new([0.0; FFT_SIZE]),
            im: Box::new([0.0; FFT_SIZE]),
            window,
            initialized: false,
        }
    }

    fn reset(&mut self) {
        self.noise_psd.fill(1e-6);
        self.re.fill(0.0);
        self.im.fill(0.0);
        self.initialized = false;
    }

    fn process_frame(
        &mut self,
        output: &mut [f32; VOICE_ISOLATION_FRAME_SAMPLES],
        input: &[f32; VOICE_ISOLATION_FRAME_SAMPLES],
    ) -> f32 {
        self.re.fill(0.0);
        self.im.fill(0.0);
        let mut energy = 0.0f32;
        for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
            let s = sanitize_sample(input[i]);
            energy += s * s;
            self.re[i] = s * self.window[i];
        }
        energy /= VOICE_ISOLATION_FRAME_SAMPLES as f32;

        self.fft.fft_in_place(&mut self.re, &mut self.im);
        let mut speech_bins = 0u32;
        for k in 0..FFT_BINS {
            let psd = self.re[k] * self.re[k] + self.im[k] * self.im[k];
            if !self.initialized {
                self.noise_psd[k] = psd.max(1e-7);
            } else if psd < self.noise_psd[k] * 2.5 {
                self.noise_psd[k] = 0.90 * self.noise_psd[k] + 0.10 * psd;
            } else {
                self.noise_psd[k] = 0.995 * self.noise_psd[k] + 0.005 * psd;
                speech_bins += 1;
            }
            let snr = ((psd - self.noise_psd[k]) / (self.noise_psd[k] + 1e-9)).max(0.0);
            let gain = (snr / (snr + 1.0)).clamp(0.08, 1.0);
            self.re[k] *= gain;
            self.im[k] *= gain;
        }
        self.initialized = true;
        self.im[0] = 0.0;
        self.im[FFT_BINS - 1] = 0.0;
        for k in 1..(FFT_BINS - 1) {
            self.re[FFT_SIZE - k] = self.re[k];
            self.im[FFT_SIZE - k] = -self.im[k];
        }
        self.fft.ifft_in_place(&mut self.re, &mut self.im);
        for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
            let w = self.window[i].max(0.05);
            output[i] = sanitize_sample(self.re[i] / w);
        }
        let vad = (speech_bins as f32 / (FFT_BINS as f32 * 0.3)).clamp(0.0, 1.0);
        if energy < 1e-8 { 0.0 } else { vad }
    }
}

/// Zero-allocation 4-tap Catmull-Rom stereo stream resampler for non-48 kHz rates.
#[derive(Debug, Clone, PartialEq)]
struct CatmullRomResampler {
    hist: [StereoFrame; 4],
    phase: f64,
}

impl CatmullRomResampler {
    fn new() -> Self {
        Self {
            hist: [[0.0, 0.0]; 4],
            phase: 0.0,
        }
    }

    fn reset(&mut self) {
        self.hist = [[0.0, 0.0]; 4];
        self.phase = 0.0;
    }

    #[inline]
    fn interp(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
        let t2 = t * t;
        let t3 = t2 * t;
        let v = 0.5
            * ((2.0 * p1)
                + (-p0 + p2) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
        sanitize_sample(v)
    }

    fn resample_chunk(
        &mut self,
        input: &[StereoFrame],
        output: &mut [StereoFrame],
        in_rate: u32,
        out_rate: u32,
    ) -> usize {
        if input.is_empty() || output.is_empty() {
            return 0;
        }
        let ratio = (in_rate as f64) / (out_rate as f64);
        let mut produced = 0usize;
        let mut in_idx = 0usize;

        while produced < output.len() {
            while self.phase >= 1.0 && in_idx < input.len() {
                self.hist[0] = self.hist[1];
                self.hist[1] = self.hist[2];
                self.hist[2] = self.hist[3];
                self.hist[3] = sanitize_frame(input[in_idx]);
                in_idx += 1;
                self.phase -= 1.0;
            }
            if self.phase >= 1.0 {
                break;
            }
            let t = self.phase as f32;
            output[produced] = [
                Self::interp(
                    self.hist[0][0],
                    self.hist[1][0],
                    self.hist[2][0],
                    self.hist[3][0],
                    t,
                ),
                Self::interp(
                    self.hist[0][1],
                    self.hist[1][1],
                    self.hist[2][1],
                    self.hist[3][1],
                    t,
                ),
            ];
            produced += 1;
            self.phase += ratio;
        }
        produced
    }
}

/// Real-time zero-allocation neural NS + PB-FDAF AEC processor (root ADR 0193).
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceIsolationProcessor {
    sample_rate_hz: u32,
    preset: VoiceIsolationPreset,
    ns_enabled: bool,
    ns_strength: f32,
    aec_enabled: bool,
    aec_strength: f32,
    aec_delay_ms: f32,
    residual_echo_suppression: f32,
    voice_gate_threshold_db: f32,

    // Click-free enable/bypass ramping state.
    last_enabled: bool,
    last_bypass: bool,
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    ramp_samples: usize,
    needs_state_reset: bool,

    // Fixed-capacity 48 kHz FIFOs keeping in_fifo_len + out_fifo_len == 480.
    mic_in_fifo: StereoFifo,
    ref_in_fifo: StereoFifo,
    out_fifo: StereoFifo,

    // Optional chunked resamplers for non-48 kHz sample rates.
    mic_up_resampler: CatmullRomResampler,
    ref_up_resampler: CatmullRomResampler,
    out_down_resampler: CatmullRomResampler,

    // 80 Hz HPFs applied at 48 kHz before AEC.
    mic_hpf: BiquadState,
    ref_hpf: BiquadState,

    // Pure-Rust PB-FDAF AEC + DTD + RES.
    aec: PbFdafAec,

    // Neural NS channels (L/R) or pure-Rust spectral fallback.
    #[cfg(feature = "neural-ns")]
    ns_left: NeuralNsChannel,
    #[cfg(feature = "neural-ns")]
    ns_right: NeuralNsChannel,
    #[cfg(not(feature = "neural-ns"))]
    ns_left: FallbackSpectralNs,
    #[cfg(not(feature = "neural-ns"))]
    ns_right: FallbackSpectralNs,

    // VAD-coupled voice gate state.
    gate_env: f32,
    gate_attack_coeff: f32,
    gate_release_coeff: f32,

    // Preallocated scratch buffers (zero RT allocations).
    frame_mic: Box<[StereoFrame; VOICE_ISOLATION_FRAME_SAMPLES]>,
    frame_ref: Box<[StereoFrame; VOICE_ISOLATION_FRAME_SAMPLES]>,
    frame_ref_mono: Box<[f32; VOICE_ISOLATION_FRAME_SAMPLES]>,
    ns_in_l: Box<[f32; VOICE_ISOLATION_FRAME_SAMPLES]>,
    ns_in_r: Box<[f32; VOICE_ISOLATION_FRAME_SAMPLES]>,
    ns_out_l: Box<[f32; VOICE_ISOLATION_FRAME_SAMPLES]>,
    ns_out_r: Box<[f32; VOICE_ISOLATION_FRAME_SAMPLES]>,
    /// 1-frame delay matching `nnnoiseless`'s internal 480-sample overlap-add synthesis window
    /// so dry/wet blending stays phase-aligned without comb filtering.
    ns_dry_delay: Box<[StereoFrame; VOICE_ISOLATION_FRAME_SAMPLES]>,
    wet_scratch: Box<[StereoFrame]>,
    rs_mic_48k: Box<[StereoFrame; VOICE_ISOLATION_FRAME_SAMPLES]>,
    rs_ref_48k: Box<[StereoFrame; VOICE_ISOLATION_FRAME_SAMPLES]>,
    rs_out_48k: Box<[StereoFrame; VOICE_ISOLATION_FRAME_SAMPLES]>,
}

impl VoiceIsolationProcessor {
    /// Warms up `nnnoiseless`'s global `COMMON` `OnceCell` and the calling thread's
    /// `easyfft` thread-local planner and `HashMap` scratch buffers so steady-state
    /// `process_block` calls perform zero allocations (root ADR 0193 `I1`).
    pub fn warmup_thread_local() {
        #[cfg(feature = "neural-ns")]
        {
            let mut state = nnnoiseless::DenoiseState::new();
            let mut dummy_in = [0.0f32; VOICE_ISOLATION_FRAME_SAMPLES];
            let mut dummy_out = [0.0f32; VOICE_ISOLATION_FRAME_SAMPLES];
            // Use a non-zero tone so RNNoise exercises both FFT analysis/synthesis and RNN paths.
            for (i, slot) in dummy_in.iter_mut().enumerate() {
                let phase = TAU * 440.0 * (i as f32) / (INTERNAL_SAMPLE_RATE_HZ as f32);
                *slot = phase.sin() * 1000.0;
            }
            let _ = state.process_frame(&mut dummy_out, &dummy_in);
            let _ = state.process_frame(&mut dummy_out, &dummy_in);
        }
    }

    /// Constructs a preallocated processor from TOML node parameters.
    #[must_use]
    pub fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self {
        Self::warmup_thread_local();
        let sr = sample_rate_hz.max(1);
        let preset = params
            .get("preset")
            .and_then(param_as_preset)
            .unwrap_or(VoiceIsolationPreset::Standard);
        let defaults = preset.defaults();

        let ns_enabled = params
            .get("ns_enabled")
            .and_then(param_as_bool)
            .unwrap_or(defaults.ns_enabled);
        let ns_strength = params
            .get("ns_strength")
            .and_then(param_as_f32)
            .map_or(defaults.ns_strength, |v| {
                clamp_finite(v, MIN_STRENGTH, MAX_STRENGTH, defaults.ns_strength)
            });
        let aec_enabled = params
            .get("aec_enabled")
            .and_then(param_as_bool)
            .unwrap_or(defaults.aec_enabled);
        let aec_strength = params
            .get("aec_strength")
            .and_then(param_as_f32)
            .map_or(defaults.aec_strength, |v| {
                clamp_finite(v, MIN_STRENGTH, MAX_STRENGTH, defaults.aec_strength)
            });
        let aec_delay_ms = params
            .get("aec_delay_ms")
            .and_then(param_as_f32)
            .map_or(0.0, |v| {
                clamp_finite(v, MIN_DELAY_MS, VOICE_ISOLATION_MAX_DELAY_MS, 0.0)
            });
        let residual_echo_suppression = params
            .get("residual_echo_suppression")
            .and_then(param_as_f32)
            .map_or(defaults.residual_echo_suppression, |v| {
                clamp_finite(
                    v,
                    MIN_STRENGTH,
                    MAX_STRENGTH,
                    defaults.residual_echo_suppression,
                )
            });
        let voice_gate_threshold_db = params
            .get("voice_gate_threshold_db")
            .and_then(param_as_f32)
            .map_or(defaults.voice_gate_threshold_db, |v| {
                clamp_finite(
                    v,
                    MIN_GATE_THRESHOLD_DB,
                    MAX_GATE_THRESHOLD_DB,
                    defaults.voice_gate_threshold_db,
                )
            });

        let mut out_fifo = StereoFifo::new(FIFO_CAPACITY);
        out_fifo.prefill_silence(VOICE_ISOLATION_FRAME_SAMPLES);

        let mut mic_hpf = BiquadState::default();
        mic_hpf.set_coefficients(
            BiquadKind::HighPass,
            HPF_CUTOFF_HZ,
            FRAC_1_SQRT_2,
            0.0,
            INTERNAL_SAMPLE_RATE_HZ as f32,
        );
        let mut ref_hpf = BiquadState::default();
        ref_hpf.set_coefficients(
            BiquadKind::HighPass,
            HPF_CUTOFF_HZ,
            FRAC_1_SQRT_2,
            0.0,
            INTERNAL_SAMPLE_RATE_HZ as f32,
        );

        let frame_ms =
            (VOICE_ISOLATION_FRAME_SAMPLES as f32 * 1000.0) / (INTERNAL_SAMPLE_RATE_HZ as f32);
        let gate_attack_coeff = (-frame_ms / GATE_ATTACK_MS).exp();
        let gate_release_coeff = (-frame_ms / GATE_RELEASE_MS).exp();

        Self {
            sample_rate_hz: sr,
            preset,
            ns_enabled,
            ns_strength,
            aec_enabled,
            aec_strength,
            aec_delay_ms,
            residual_echo_suppression,
            voice_gate_threshold_db,
            last_enabled: true,
            last_bypass: false,
            enable_gain: SmoothedParam::new(1.0),
            wet_mix: SmoothedParam::new(1.0),
            ramp_samples: smoothing_samples_for_rate(sr),
            needs_state_reset: false,
            mic_in_fifo: StereoFifo::new(FIFO_CAPACITY),
            ref_in_fifo: StereoFifo::new(FIFO_CAPACITY),
            out_fifo,
            mic_up_resampler: CatmullRomResampler::new(),
            ref_up_resampler: CatmullRomResampler::new(),
            out_down_resampler: CatmullRomResampler::new(),
            mic_hpf,
            ref_hpf,
            aec: PbFdafAec::new(),
            #[cfg(feature = "neural-ns")]
            ns_left: NeuralNsChannel::new(),
            #[cfg(feature = "neural-ns")]
            ns_right: NeuralNsChannel::new(),
            #[cfg(not(feature = "neural-ns"))]
            ns_left: FallbackSpectralNs::new(),
            #[cfg(not(feature = "neural-ns"))]
            ns_right: FallbackSpectralNs::new(),
            gate_env: 1.0,
            gate_attack_coeff,
            gate_release_coeff,
            frame_mic: Box::new([[0.0, 0.0]; VOICE_ISOLATION_FRAME_SAMPLES]),
            frame_ref: Box::new([[0.0, 0.0]; VOICE_ISOLATION_FRAME_SAMPLES]),
            frame_ref_mono: Box::new([0.0; VOICE_ISOLATION_FRAME_SAMPLES]),
            ns_in_l: Box::new([0.0; VOICE_ISOLATION_FRAME_SAMPLES]),
            ns_in_r: Box::new([0.0; VOICE_ISOLATION_FRAME_SAMPLES]),
            ns_out_l: Box::new([0.0; VOICE_ISOLATION_FRAME_SAMPLES]),
            ns_out_r: Box::new([0.0; VOICE_ISOLATION_FRAME_SAMPLES]),
            ns_dry_delay: Box::new([[0.0, 0.0]; VOICE_ISOLATION_FRAME_SAMPLES]),
            wet_scratch: vec![[0.0, 0.0]; MAX_BUFFER_FRAMES as usize].into_boxed_slice(),
            rs_mic_48k: Box::new([[0.0, 0.0]; VOICE_ISOLATION_FRAME_SAMPLES]),
            rs_ref_48k: Box::new([[0.0, 0.0]; VOICE_ISOLATION_FRAME_SAMPLES]),
            rs_out_48k: Box::new([[0.0, 0.0]; VOICE_ISOLATION_FRAME_SAMPLES]),
        }
    }

    /// Returns the fixed algorithmic latency in host sample-rate frames.
    #[must_use]
    pub const fn latency_samples(&self) -> usize {
        if self.sample_rate_hz == INTERNAL_SAMPLE_RATE_HZ {
            VOICE_ISOLATION_FRAME_SAMPLES
        } else {
            ((VOICE_ISOLATION_FRAME_SAMPLES as u64 * self.sample_rate_hz as u64)
                + (INTERNAL_SAMPLE_RATE_HZ as u64 / 2)) as usize
                / (INTERNAL_SAMPLE_RATE_HZ as usize)
        }
    }

    /// Returns current `(in_fifo_len, out_fifo_len)` for latency invariant tests (`I2`).
    #[must_use]
    pub fn fifo_lengths(&self) -> (usize, usize) {
        (self.mic_in_fifo.len(), self.out_fifo.len())
    }

    /// Returns the current preset identifier.
    #[must_use]
    pub const fn preset(&self) -> VoiceIsolationPreset {
        self.preset
    }

    /// Returns the current parameter tuple for clamping/unit verification.
    #[must_use]
    pub const fn current_params(&self) -> (bool, f32, bool, f32, f32, f32, f32) {
        (
            self.ns_enabled,
            self.ns_strength,
            self.aec_enabled,
            self.aec_strength,
            self.aec_delay_ms,
            self.residual_echo_suppression,
            self.voice_gate_threshold_db,
        )
    }

    /// Applies a live parameter update without heap allocation.
    ///
    /// Per ADR 0193 §4, `VoiceIsolationPreset` updates only the preset identifier
    /// and never overwrites the other 7 parameters (avoiding `BTreeMap` key-order races).
    pub fn set_param(&mut self, key: GraphNodeParamKey, value: f32) {
        if !value.is_finite() {
            return;
        }
        match key {
            GraphNodeParamKey::VoiceIsolationPreset => {
                self.preset = VoiceIsolationPreset::from_param_f32(value);
            }
            GraphNodeParamKey::NsEnabled => {
                self.ns_enabled = value >= 0.5;
            }
            GraphNodeParamKey::NsStrength => {
                self.ns_strength = value.clamp(MIN_STRENGTH, MAX_STRENGTH);
            }
            GraphNodeParamKey::AecEnabled => {
                self.aec_enabled = value >= 0.5;
            }
            GraphNodeParamKey::AecStrength => {
                self.aec_strength = value.clamp(MIN_STRENGTH, MAX_STRENGTH);
            }
            GraphNodeParamKey::AecDelayMs => {
                self.aec_delay_ms = value.clamp(MIN_DELAY_MS, VOICE_ISOLATION_MAX_DELAY_MS);
            }
            GraphNodeParamKey::ResidualEchoSuppression => {
                self.residual_echo_suppression = value.clamp(MIN_STRENGTH, MAX_STRENGTH);
            }
            GraphNodeParamKey::VoiceGateThresholdDb => {
                self.voice_gate_threshold_db =
                    value.clamp(MIN_GATE_THRESHOLD_DB, MAX_GATE_THRESHOLD_DB);
            }
            _ => {}
        }
    }

    /// Synchronizes initial enable/bypass smoothing state without ramping (for graph compilation).
    pub fn sync_enable_bypass_state(&mut self, enabled: bool, bypass: bool) {
        self.last_enabled = enabled;
        self.last_bypass = bypass;
        self.enable_gain = SmoothedParam::new(if enabled { 1.0 } else { 0.0 });
        self.wet_mix = SmoothedParam::new(if bypass { 0.0 } else { 1.0 });
        self.needs_state_reset = false;
    }

    /// Clears all FIFOs, filter histories, adaptive weights, NS states, and resamplers.
    pub fn reset_dsp_state(&mut self) {
        self.mic_in_fifo.clear();
        self.ref_in_fifo.clear();
        self.out_fifo.prefill_silence(VOICE_ISOLATION_FRAME_SAMPLES);
        self.mic_up_resampler.reset();
        self.ref_up_resampler.reset();
        self.out_down_resampler.reset();
        self.mic_hpf.reset_state();
        self.ref_hpf.reset_state();
        self.aec.reset();
        self.ns_left.reset();
        self.ns_right.reset();
        self.gate_env = 1.0;
        self.frame_mic.fill([0.0, 0.0]);
        self.frame_ref.fill([0.0, 0.0]);
        self.frame_ref_mono.fill(0.0);
        self.ns_in_l.fill(0.0);
        self.ns_in_r.fill(0.0);
        self.ns_out_l.fill(0.0);
        self.ns_out_r.fill(0.0);
        self.ns_dry_delay.fill([0.0, 0.0]);
        self.wet_scratch.fill([0.0, 0.0]);
        self.rs_mic_48k.fill([0.0, 0.0]);
        self.rs_ref_48k.fill([0.0, 0.0]);
        self.rs_out_48k.fill([0.0, 0.0]);
    }

    fn update_ramp_targets(&mut self, enabled: bool, bypass: bool) {
        if enabled != self.last_enabled {
            self.last_enabled = enabled;
            self.enable_gain
                .set_target(if enabled { 1.0 } else { 0.0 }, self.ramp_samples);
            if !enabled {
                self.needs_state_reset = true;
            } else if !bypass {
                self.needs_state_reset = false;
            }
        }
        if bypass != self.last_bypass {
            self.last_bypass = bypass;
            self.wet_mix
                .set_target(if bypass { 0.0 } else { 1.0 }, self.ramp_samples);
            if bypass {
                self.needs_state_reset = true;
            } else if enabled {
                self.needs_state_reset = false;
            }
        }
    }

    fn process_48k_frame(&mut self, ref_connected: bool) {
        // 1. 80 Hz HPF on mic (L/R) and ref mono sum.
        for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
            let m = sanitize_frame(self.frame_mic[i]);
            let m_hp = self.mic_hpf.process_frame(m);
            self.frame_mic[i] = sanitize_frame(m_hp);

            if ref_connected {
                let r = sanitize_frame(self.frame_ref[i]);
                let r_mono = 0.5 * (r[0] + r[1]);
                let r_hp = self.ref_hpf.process_frame([r_mono, 0.0])[0];
                self.frame_ref_mono[i] = sanitize_sample(r_hp);
            } else {
                self.frame_ref_mono[i] = 0.0;
            }
        }

        // 2. PB-FDAF AEC + 3. Residual Echo Suppression (RES) when enabled & ref_in connected.
        if self.aec_enabled && ref_connected && self.aec_strength > 0.0 {
            self.aec.process_frame(
                &mut self.frame_mic,
                &self.frame_ref_mono,
                self.aec_strength,
                self.aec_delay_ms,
                self.residual_echo_suppression,
            );
        }

        // 4. Neural Noise Suppression (L/R, with mono fast-path) or fallback.
        let mut vad_prob = 1.0f32;
        if self.ns_enabled && self.ns_strength > 0.0 {
            let mut is_mono = true;
            for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
                let l = sanitize_sample(self.frame_mic[i][0]);
                let r = sanitize_sample(self.frame_mic[i][1]);
                if (l - r).abs() >= MONO_DIFF_EPS {
                    is_mono = false;
                }
                self.ns_in_l[i] = (l * NNNOISELESS_SCALE).clamp(-32_768.0, 32_767.0);
                self.ns_in_r[i] = (r * NNNOISELESS_SCALE).clamp(-32_768.0, 32_767.0);
            }

            #[cfg(feature = "neural-ns")]
            {
                let vad_l = self
                    .ns_left
                    .process_frame(&mut self.ns_out_l, &self.ns_in_l);
                if is_mono {
                    self.ns_out_r.copy_from_slice(&*self.ns_out_l);
                    vad_prob = vad_l;
                } else {
                    let vad_r = self
                        .ns_right
                        .process_frame(&mut self.ns_out_r, &self.ns_in_r);
                    vad_prob = vad_l.max(vad_r);
                }
            }
            #[cfg(not(feature = "neural-ns"))]
            {
                let vad_l = self
                    .ns_left
                    .process_frame(&mut self.ns_out_l, &self.ns_in_l);
                if is_mono {
                    self.ns_out_r.copy_from_slice(&*self.ns_out_l);
                    vad_prob = vad_l;
                } else {
                    let vad_r = self
                        .ns_right
                        .process_frame(&mut self.ns_out_r, &self.ns_in_r);
                    vad_prob = vad_l.max(vad_r);
                }
            }

            let mix = self.ns_strength.clamp(0.0, 1.0);
            let dry_mix = 1.0 - mix;
            for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
                let wet_l = sanitize_sample(self.ns_out_l[i] * NNNOISELESS_INV_SCALE);
                let wet_r = sanitize_sample(self.ns_out_r[i] * NNNOISELESS_INV_SCALE);
                #[cfg(feature = "neural-ns")]
                let [dry_l, dry_r] = self.ns_dry_delay[i];
                #[cfg(not(feature = "neural-ns"))]
                let [dry_l, dry_r] = self.frame_mic[i];
                self.ns_dry_delay[i] = self.frame_mic[i];
                self.frame_mic[i] = [
                    sanitize_sample(dry_l * dry_mix + wet_l * mix),
                    sanitize_sample(dry_r * dry_mix + wet_r * mix),
                ];
            }
        }

        // 5. VAD-coupled voice gate (3 ms attack, 60 ms release).
        if self.voice_gate_threshold_db > MIN_GATE_THRESHOLD_DB + 0.1 {
            let mut sum_sq = 0.0f32;
            for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
                let [l, r] = self.frame_mic[i];
                sum_sq += 0.5 * (l * l + r * r);
            }
            let rms = (sum_sq / (VOICE_ISOLATION_FRAME_SAMPLES as f32)).sqrt();
            let thresh = db_to_lin_floor(self.voice_gate_threshold_db);
            let open = if self.ns_enabled && self.ns_strength > 0.0 {
                rms >= thresh && vad_prob >= 0.35
            } else {
                rms >= thresh
            };
            let target = if open { 1.0 } else { 0.0 };
            let start_g = self.gate_env;
            let coeff = if target > start_g {
                self.gate_attack_coeff
            } else {
                self.gate_release_coeff
            };
            let end_g = sanitize_sample(target + coeff * (start_g - target)).clamp(0.0, 1.0);
            self.gate_env = end_g;
            if start_g < 0.9999 || end_g < 0.9999 {
                let inv_n = 1.0 / (VOICE_ISOLATION_FRAME_SAMPLES as f32);
                for i in 0..VOICE_ISOLATION_FRAME_SAMPLES {
                    let g = start_g + (end_g - start_g) * ((i + 1) as f32 * inv_n);
                    self.frame_mic[i] = [
                        sanitize_sample(self.frame_mic[i][0] * g),
                        sanitize_sample(self.frame_mic[i][1] * g),
                    ];
                }
            }
        } else {
            self.gate_env = 1.0;
        }
    }

    #[inline]
    fn step_48k_sample(
        &mut self,
        mic: StereoFrame,
        ref_frame: StereoFrame,
        ref_connected: bool,
    ) -> StereoFrame {
        let out = sanitize_frame(self.out_fifo.pop());
        self.mic_in_fifo.push(sanitize_frame(mic));
        self.ref_in_fifo.push(if ref_connected {
            sanitize_frame(ref_frame)
        } else {
            [0.0, 0.0]
        });
        if self.mic_in_fifo.len() == VOICE_ISOLATION_FRAME_SAMPLES {
            self.mic_in_fifo.pop_into(&mut *self.frame_mic);
            self.ref_in_fifo.pop_into(&mut *self.frame_ref);
            self.process_48k_frame(ref_connected);
            self.out_fifo.push_slice(&*self.frame_mic);
        }
        out
    }

    /// Processes a stereo audio block with zero heap allocations after warmup.
    pub fn process_block(
        &mut self,
        mic_in: &[StereoFrame],
        ref_in: Option<&[StereoFrame]>,
        out: &mut [StereoFrame],
        enabled: bool,
        bypass: bool,
    ) {
        let n = mic_in.len().min(out.len()).min(self.wet_scratch.len());
        if n == 0 {
            return;
        }
        self.update_ramp_targets(enabled, bypass);

        // Settled disabled fast path.
        if !enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0 {
            if self.needs_state_reset {
                self.reset_dsp_state();
                self.needs_state_reset = false;
            }
            out[..n].fill([0.0, 0.0]);
            return;
        }

        // Settled bypass fast path.
        if bypass && self.wet_mix.is_settled() && self.wet_mix.current <= 0.0 {
            if self.needs_state_reset {
                self.reset_dsp_state();
                self.needs_state_reset = false;
            }
            for i in 0..n {
                let dry = sanitize_frame(mic_in[i]);
                let g = self.enable_gain.next_sample();
                out[i] = [sanitize_sample(dry[0] * g), sanitize_sample(dry[1] * g)];
            }
            return;
        }

        let ref_connected = ref_in.is_some();

        if self.sample_rate_hz == INTERNAL_SAMPLE_RATE_HZ {
            for i in 0..n {
                let m = sanitize_frame(mic_in[i]);
                let r = ref_in
                    .and_then(|buf| buf.get(i).copied())
                    .map_or([0.0, 0.0], sanitize_frame);
                self.wet_scratch[i] = self.step_48k_sample(m, r, ref_connected);
            }
        } else {
            // Chunked Catmull-Rom resampling into <= 480-sample 48 kHz chunks so FIFO never overflows.
            let ratio = (INTERNAL_SAMPLE_RATE_HZ as f64) / (self.sample_rate_hz as f64);
            let max_in_chunk = ((VOICE_ISOLATION_FRAME_SAMPLES as f64 * 0.75) / ratio)
                .floor()
                .clamp(1.0, VOICE_ISOLATION_FRAME_SAMPLES as f64)
                as usize;

            let mut offset = 0usize;
            while offset < n {
                let chunk_len = (n - offset).min(max_in_chunk);
                let mic_chunk = &mic_in[offset..offset + chunk_len];
                let produced = self.mic_up_resampler.resample_chunk(
                    mic_chunk,
                    &mut *self.rs_mic_48k,
                    self.sample_rate_hz,
                    INTERNAL_SAMPLE_RATE_HZ,
                );
                let ref_produced = if let Some(ref_buf) = ref_in {
                    let ref_end = (offset + chunk_len).min(ref_buf.len());
                    let ref_chunk = if offset < ref_end {
                        &ref_buf[offset..ref_end]
                    } else {
                        &[]
                    };
                    self.ref_up_resampler.resample_chunk(
                        ref_chunk,
                        &mut self.rs_ref_48k[..produced],
                        self.sample_rate_hz,
                        INTERNAL_SAMPLE_RATE_HZ,
                    )
                } else {
                    0
                };
                for j in 0..produced {
                    let r = if j < ref_produced {
                        self.rs_ref_48k[j]
                    } else {
                        [0.0, 0.0]
                    };
                    self.rs_out_48k[j] = self.step_48k_sample(self.rs_mic_48k[j], r, ref_connected);
                }
                let out_written = self.out_down_resampler.resample_chunk(
                    &self.rs_out_48k[..produced],
                    &mut self.wet_scratch[offset..offset + chunk_len],
                    INTERNAL_SAMPLE_RATE_HZ,
                    self.sample_rate_hz,
                );
                if out_written < chunk_len {
                    let fill_val = if out_written > 0 {
                        self.wet_scratch[offset + out_written - 1]
                    } else {
                        [0.0, 0.0]
                    };
                    self.wet_scratch[offset + out_written..offset + chunk_len].fill(fill_val);
                }
                offset += chunk_len;
            }
        }

        for i in 0..n {
            let dry = sanitize_frame(mic_in[i]);
            let wet = sanitize_frame(self.wet_scratch[i]);
            let g = self.enable_gain.next_sample();
            let w = self.wet_mix.next_sample();
            let mixed = crossfade_wet_dry(dry, wet, w, g);
            out[i] = sanitize_frame(mixed);
        }

        if self.needs_state_reset
            && ((!enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0)
                || (bypass && self.wet_mix.is_settled() && self.wet_mix.current <= 0.0))
        {
            self.reset_dsp_state();
            self.needs_state_reset = false;
        }
    }
}
