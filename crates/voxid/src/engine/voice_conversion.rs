//! Real-time zero-allocation voice conversion DSP processor (ADR 0038).
//!
//! Combines low-latency YIN F0 / voicing estimation, 512-point STFT phase-vocoder
//! pitch shifting, spectral-envelope formant shifting, M/S stereo width control,
//! and dry/wet mixing without any audio-thread heap allocations or locks.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

use crate::config::{SpeakerBaseline, VoiceConversionParams, VoiceTuningMode};
use crate::engine::compiled_graph::GraphNodeParamKey;
use crate::mixer::StereoFrame;

const DEFAULT_FFT_SIZE: usize = 512;
const HIGH_SR_FFT_SIZE: usize = 1024;
const YIN_WINDOW_SIZE: usize = 1024;
const MIN_F0_HZ: f32 = 75.0;
const MAX_F0_HZ: f32 = 600.0;
const YIN_VOICED_THRESHOLD: f32 = 0.60;

#[inline]
fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

/// Pre-allocated, zero-allocation real-time voice conversion processor (ADR 0038).
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceConversionProcessor {
    sample_rate_hz: u32,
    fft_size: usize,
    hop_size: usize,
    mode: VoiceTuningMode,
    params: VoiceConversionParams,
    effective_params: VoiceConversionParams,
    target_f0_hz: f32,
    baseline_f0_hz: f32,
    baseline_formant_ratios: [f32; 3],

    // Live YIN & dynamic adaptation state
    live_f0_hz: f32,
    live_voiced_prob: f32,
    live_pitch_ema_st: f32,
    live_formant_ema_st: f32,

    // Pre-allocated ring buffers (audio-thread zero-alloc)
    in_ring: Vec<f32>,
    side_ring: Vec<f32>,
    dry_ring_l: Vec<f32>,
    dry_ring_r: Vec<f32>,
    ola_ring: Vec<f32>,
    ring_pos: usize,
    hop_counter: usize,

    // Pre-allocated YIN buffers
    yin_ring: Vec<f32>,
    yin_pos: usize,
    yin_cmnd: Vec<f32>,

    // Pre-allocated FFT / Phase-Vocoder / Formant buffers
    window: Vec<f32>,
    fft_re: Vec<f32>,
    fft_im: Vec<f32>,
    mag_buf: Vec<f32>,
    phase_buf: Vec<f32>,
    prev_in_phase: Vec<f32>,
    sum_out_phase: Vec<f32>,
    env_src: Vec<f32>,
    env_log: Vec<f32>,
    out_mag: Vec<f32>,
    out_phase: Vec<f32>,
    bit_rev: Vec<usize>,
    twiddle_cos: Vec<f32>,
    twiddle_sin: Vec<f32>,
}

impl VoiceConversionProcessor {
    /// Allocates all internal DSP buffers for `sample_rate_hz` off the audio thread.
    #[must_use]
    pub fn new(sample_rate_hz: u32) -> Self {
        let sr = sample_rate_hz.max(8_000);
        let fft_size = if sr > 48_000 {
            HIGH_SR_FFT_SIZE
        } else {
            DEFAULT_FFT_SIZE
        };
        let hop_size = fft_size / 4;
        let half_bins = fft_size / 2 + 1;

        let mut window = vec![0.0; fft_size];
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (TAU * i as f32 / fft_size as f32).cos());
        }

        let log2_n = fft_size.trailing_zeros() as usize;
        let mut bit_rev = vec![0usize; fft_size];
        for (i, rev) in bit_rev.iter_mut().enumerate() {
            let mut x = i;
            let mut r = 0;
            for _ in 0..log2_n {
                r = (r << 1) | (x & 1);
                x >>= 1;
            }
            *rev = r;
        }

        let half_n = fft_size / 2;
        let mut twiddle_cos = vec![0.0; half_n];
        let mut twiddle_sin = vec![0.0; half_n];
        for k in 0..half_n {
            let angle = -TAU * k as f32 / fft_size as f32;
            twiddle_cos[k] = angle.cos();
            twiddle_sin[k] = angle.sin();
        }

        let params = VoiceConversionParams::default();

        Self {
            sample_rate_hz: sr,
            fft_size,
            hop_size,
            mode: VoiceTuningMode::Manual,
            params,
            effective_params: params,
            target_f0_hz: 0.0,
            baseline_f0_hz: 0.0,
            baseline_formant_ratios: [1.0, 1.0, 1.0],
            live_f0_hz: 0.0,
            live_voiced_prob: 0.0,
            live_pitch_ema_st: 0.0,
            live_formant_ema_st: 0.0,
            in_ring: vec![0.0; fft_size],
            side_ring: vec![0.0; fft_size],
            dry_ring_l: vec![0.0; fft_size],
            dry_ring_r: vec![0.0; fft_size],
            ola_ring: vec![0.0; fft_size],
            ring_pos: 0,
            hop_counter: 0,
            yin_ring: vec![0.0; YIN_WINDOW_SIZE],
            yin_pos: 0,
            yin_cmnd: vec![0.0; YIN_WINDOW_SIZE / 2],
            window,
            fft_re: vec![0.0; fft_size],
            fft_im: vec![0.0; fft_size],
            mag_buf: vec![0.0; half_bins],
            phase_buf: vec![0.0; half_bins],
            prev_in_phase: vec![0.0; half_bins],
            sum_out_phase: vec![0.0; half_bins],
            env_src: vec![1.0; half_bins],
            env_log: vec![0.0; half_bins],
            out_mag: vec![0.0; half_bins],
            out_phase: vec![0.0; half_bins],
            bit_rev,
            twiddle_cos,
            twiddle_sin,
        }
    }

    /// Builds a processor initialized from TOML node parameters.
    #[must_use]
    pub fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self {
        let mut proc = Self::new(sample_rate_hz);
        let get_f32 = |key: &str| -> Option<f32> {
            params.get(key).and_then(|v| match v {
                toml::Value::Float(f) if f.is_finite() => Some(*f as f32),
                toml::Value::Integer(i) => Some(*i as f32),
                _ => None,
            })
        };
        if let Some(toml::Value::String(mode_str)) = params.get("voice_tuning_mode")
            && let Some(m) = VoiceTuningMode::parse(mode_str)
        {
            proc.mode = m;
        } else if let Some(m_val) = get_f32("voice_tuning_mode") {
            proc.mode = VoiceTuningMode::from_param_f32(m_val);
        }
        if let Some(v) = get_f32("pitch_semitones") {
            proc.set_param(GraphNodeParamKey::PitchSemitones, v);
        }
        if let Some(v) = get_f32("formant_shift_st") {
            proc.set_param(GraphNodeParamKey::FormantShiftSt, v);
        }
        if let Some(v) = get_f32("stereo_width_pct") {
            proc.set_param(GraphNodeParamKey::StereoWidthPct, v);
        }
        if let Some(v) = get_f32("mix_pct") {
            proc.set_param(GraphNodeParamKey::MixPct, v);
        }
        if let Some(v) = get_f32("target_f0_hz") {
            proc.set_param(GraphNodeParamKey::TargetF0Hz, v);
        }
        if let Some(v) = get_f32("baseline_f0_hz") {
            proc.set_param(GraphNodeParamKey::BaselineF0Hz, v);
        }
        proc.recompute_effective_params();
        proc
    }

    /// Algorithmic latency in samples (`<= 15 ms` at 44.1 kHz and 48 kHz).
    #[must_use]
    pub const fn latency_samples(&self) -> usize {
        self.fft_size
    }

    /// Algorithmic latency in milliseconds.
    #[must_use]
    pub fn latency_ms(&self) -> f32 {
        (self.fft_size as f32 * 1000.0) / self.sample_rate_hz as f32
    }

    /// Current tuning mode.
    #[must_use]
    pub const fn mode(&self) -> VoiceTuningMode {
        self.mode
    }

    /// Current clamped manual/base parameters.
    #[must_use]
    pub const fn params(&self) -> VoiceConversionParams {
        self.params
    }

    /// Current effective parameters after mode adaptation and clamping.
    #[must_use]
    pub const fn effective_params(&self) -> VoiceConversionParams {
        self.effective_params
    }

    /// Latest real-time YIN F0 estimate in Hz (`0.0` when unvoiced).
    #[must_use]
    pub const fn live_f0_hz(&self) -> f32 {
        self.live_f0_hz
    }

    /// Latest real-time YIN voicing probability in `[0.0, 1.0]`.
    #[must_use]
    pub const fn live_voiced_prob(&self) -> f32 {
        self.live_voiced_prob
    }

    /// Updates a parameter without allocating or locking.
    pub fn set_param(&mut self, key: GraphNodeParamKey, value: f32) {
        if !value.is_finite() {
            return;
        }
        match key {
            GraphNodeParamKey::PitchSemitones => {
                self.params.pitch_semitones = value.clamp(-12.0, 12.0);
            }
            GraphNodeParamKey::FormantShiftSt => {
                self.params.formant_shift_st = value.clamp(-12.0, 12.0);
            }
            GraphNodeParamKey::StereoWidthPct => {
                self.params.stereo_width_pct = value.clamp(0.0, 200.0);
            }
            GraphNodeParamKey::MixPct => {
                self.params.mix_pct = value.clamp(0.0, 100.0);
            }
            GraphNodeParamKey::VoiceTuningMode => {
                self.mode = VoiceTuningMode::from_param_f32(value);
            }
            GraphNodeParamKey::TargetF0Hz if value > 0.0 => {
                self.target_f0_hz = value;
            }
            GraphNodeParamKey::BaselineF0Hz if value > 0.0 => {
                self.baseline_f0_hz = value;
            }
            _ => return,
        }
        self.recompute_effective_params();
    }

    /// Updates calibration baseline and target F0 without allocating.
    pub fn set_calibration(
        &mut self,
        baseline: Option<SpeakerBaseline>,
        target_f0_hz: Option<f32>,
    ) {
        if let Some(b) = baseline
            && b.f0_median_hz.is_finite()
            && b.f0_median_hz > 0.0
        {
            self.baseline_f0_hz = b.f0_median_hz;
            self.baseline_formant_ratios = b.formant_ratios;
        }
        if let Some(t) = target_f0_hz
            && t.is_finite()
            && t > 0.0
        {
            self.target_f0_hz = t;
        }
        self.recompute_effective_params();
    }

    fn recompute_effective_params(&mut self) {
        let mut eff = self.params.clamped();
        match self.mode {
            VoiceTuningMode::Manual => {}
            VoiceTuningMode::Sampled => {
                let pitch_corr = if self.baseline_f0_hz > 0.0 && self.target_f0_hz > 0.0 {
                    12.0 * (self.target_f0_hz / self.baseline_f0_hz).log2()
                } else {
                    0.0
                };
                let formant_corr = if self.baseline_formant_ratios[0].is_finite()
                    && self.baseline_formant_ratios[0] > 0.0
                    && self.baseline_formant_ratios[0] != 1.0
                {
                    12.0 * self.baseline_formant_ratios[0].log2() * 0.25
                } else {
                    0.0
                };
                eff.pitch_semitones = (eff.pitch_semitones + pitch_corr).clamp(-12.0, 12.0);
                eff.formant_shift_st = (eff.formant_shift_st + formant_corr).clamp(-12.0, 12.0);
            }
            VoiceTuningMode::LiveDynamic => {
                let voiced = self.live_voiced_prob >= YIN_VOICED_THRESHOLD;
                let pitch = if voiced {
                    self.live_pitch_ema_st
                } else {
                    self.live_pitch_ema_st * (self.live_voiced_prob * 0.25)
                };
                eff.pitch_semitones = pitch.clamp(-12.0, 12.0);
                eff.formant_shift_st = self.live_formant_ema_st.clamp(-12.0, 12.0);
            }
        }
        self.effective_params = eff.clamped();
    }

    /// Processes a stereo audio block with zero heap allocations and zero locks.
    pub fn process_block(
        &mut self,
        input: &[StereoFrame],
        output: &mut [StereoFrame],
        enabled: bool,
        bypass: bool,
    ) {
        let n = input.len().min(output.len());
        if !enabled {
            output[..n].fill([0.0, 0.0]);
            return;
        }
        if bypass {
            for i in 0..n {
                output[i] = [sanitize_sample(input[i][0]), sanitize_sample(input[i][1])];
            }
            return;
        }

        let fft_n = self.fft_size;
        let yin_n = YIN_WINDOW_SIZE;
        for i in 0..n {
            let l = sanitize_sample(input[i][0]);
            let r = sanitize_sample(input[i][1]);
            let mid = 0.5 * (l + r);
            let side = 0.5 * (l - r);

            let pos = self.ring_pos;
            let dry_l = sanitize_sample(self.dry_ring_l[pos]);
            let dry_r = sanitize_sample(self.dry_ring_r[pos]);
            let delayed_side = sanitize_sample(self.side_ring[pos]);
            let wet_mid = sanitize_sample(self.ola_ring[pos]);

            self.dry_ring_l[pos] = l;
            self.dry_ring_r[pos] = r;
            self.side_ring[pos] = side;
            self.in_ring[pos] = mid;
            self.ola_ring[pos] = 0.0;
            self.ring_pos = (pos + 1) % fft_n;

            self.yin_ring[self.yin_pos] = mid;
            self.yin_pos = (self.yin_pos + 1) % yin_n;

            self.hop_counter += 1;
            if self.hop_counter >= self.hop_size {
                self.hop_counter = 0;
                self.process_hop();
            }

            let width = self.effective_params.stereo_width_pct * 0.01;
            let wet_l = wet_mid + width * delayed_side;
            let wet_r = wet_mid - width * delayed_side;
            let wet_mix = self.effective_params.mix_pct * 0.01;
            let dry_mix = 1.0 - wet_mix;

            output[i] = [
                sanitize_sample(dry_mix * dry_l + wet_mix * wet_l),
                sanitize_sample(dry_mix * dry_r + wet_mix * wet_r),
            ];
        }
    }

    fn process_hop(&mut self) {
        crate::profile_scope!(crate::profiler::span::SPAN_DSP_VOICE_CONVERSION_STFT);
        let (f0_hz, voiced_prob) = estimate_yin_f0(
            &self.yin_ring,
            self.yin_pos,
            self.sample_rate_hz,
            &mut self.yin_cmnd,
        );
        self.live_f0_hz = f0_hz;
        self.live_voiced_prob = voiced_prob;

        if self.mode == VoiceTuningMode::LiveDynamic {
            if voiced_prob >= YIN_VOICED_THRESHOLD && f0_hz > 0.0 {
                let target = if self.target_f0_hz > 0.0 {
                    self.target_f0_hz
                } else if self.baseline_f0_hz > 0.0 {
                    self.baseline_f0_hz
                } else {
                    f0_hz
                };
                let corr = 12.0 * (target / f0_hz).log2();
                let desired_pitch = (self.params.pitch_semitones + corr).clamp(-12.0, 12.0);
                let desired_formant = self.params.formant_shift_st.clamp(-12.0, 12.0);
                self.live_pitch_ema_st = 0.75 * self.live_pitch_ema_st + 0.25 * desired_pitch;
                self.live_formant_ema_st = 0.75 * self.live_formant_ema_st + 0.25 * desired_formant;
            } else {
                self.live_pitch_ema_st *= 0.65;
            }
        }
        self.recompute_effective_params();

        let fft_n = self.fft_size;
        let half_bins = fft_n / 2 + 1;
        for i in 0..fft_n {
            let idx = (self.ring_pos + i) % fft_n;
            self.fft_re[i] = sanitize_sample(self.in_ring[idx]) * self.window[i];
            self.fft_im[i] = 0.0;
        }

        fft_in_place(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.bit_rev,
            &self.twiddle_cos,
            &self.twiddle_sin,
            false,
        );

        for k in 0..half_bins {
            let re = self.fft_re[k];
            let im = self.fft_im[k];
            let mag = (re * re + im * im).sqrt();
            let phase = im.atan2(re);
            self.mag_buf[k] = mag;
            self.phase_buf[k] = phase;
            self.env_log[k] = (mag + 1e-6).ln();
        }

        // Smooth log-magnitude spectrum for spectral envelope estimation.
        let smooth_radius = 6usize;
        for k in 0..half_bins {
            let start = k.saturating_sub(smooth_radius);
            let end = (k + smooth_radius + 1).min(half_bins);
            let mut sum = 0.0;
            for v in &self.env_log[start..end] {
                sum += *v;
            }
            self.env_src[k] = (sum / (end - start) as f32).exp();
        }

        let pitch_ratio = 2.0_f32.powf(self.effective_params.pitch_semitones / 12.0);
        let formant_ratio = 2.0_f32.powf(self.effective_params.formant_shift_st / 12.0);
        let expected_step = TAU * self.hop_size as f32 / fft_n as f32;

        self.out_mag.fill(0.0);
        self.out_phase.fill(0.0);

        for k in 0..half_bins {
            let k_src_f = k as f32 / pitch_ratio;
            let mag = interp_slice(&self.mag_buf, k_src_f);
            let k_env_src = interp_slice(&self.env_src, k_src_f).max(1e-6);
            let k_env_tgt = interp_slice(&self.env_src, k as f32 / formant_ratio).max(1e-6);
            let env_gain = (k_env_tgt / k_env_src).clamp(0.25, 4.0);

            let src_bin = (k_src_f.round() as usize).min(half_bins - 1);
            let cur_phase = self.phase_buf[src_bin];
            let prev_phase = self.prev_in_phase[src_bin];
            let delta = wrap_phase(cur_phase - prev_phase - src_bin as f32 * expected_step);
            let true_freq = src_bin as f32 * expected_step + delta;
            let shifted_phase = wrap_phase(self.sum_out_phase[k] + true_freq * pitch_ratio);

            self.out_mag[k] = mag * env_gain;
            self.out_phase[k] = shifted_phase;
        }

        for k in 0..half_bins {
            self.prev_in_phase[k] = self.phase_buf[k];
            self.sum_out_phase[k] = self.out_phase[k];
        }

        for k in 0..half_bins {
            let m = self.out_mag[k];
            let p = self.out_phase[k];
            let re = m * p.cos();
            let im = m * p.sin();
            self.fft_re[k] = re;
            self.fft_im[k] = im;
            if k > 0 && k < fft_n / 2 {
                self.fft_re[fft_n - k] = re;
                self.fft_im[fft_n - k] = -im;
            }
        }

        fft_in_place(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.bit_rev,
            &self.twiddle_cos,
            &self.twiddle_sin,
            true,
        );

        // COLA normalization for Hann analysis * Hann synthesis at 75% overlap (sum(w^2) = 1.5).
        let ola_norm = 2.0 / 3.0;
        for i in 0..fft_n {
            let idx = (self.ring_pos + i) % fft_n;
            let sample = sanitize_sample(self.fft_re[i]) * self.window[i] * ola_norm;
            self.ola_ring[idx] += sample;
        }
    }
}

/// Non-realtime speaker baseline calibration from a mono audio sample (ADR 0038).
///
/// Extracts median F0, F0 IQR, and 3-band spectral formant ratios using YIN and FFT.
#[must_use]
pub fn calibrate_speaker_baseline(samples: &[f32], sample_rate_hz: u32) -> Option<SpeakerBaseline> {
    if samples.len() < YIN_WINDOW_SIZE || sample_rate_hz < 8_000 {
        return None;
    }
    let sr = sample_rate_hz;
    let hop = 256usize;
    let mut ring = vec![0.0_f32; YIN_WINDOW_SIZE];
    let mut cmnd = vec![0.0_f32; YIN_WINDOW_SIZE / 2];
    let mut f0s = Vec::new();

    let mut pos = 0usize;
    while pos + YIN_WINDOW_SIZE <= samples.len() {
        for (i, slot) in ring.iter_mut().enumerate() {
            *slot = sanitize_sample(samples[pos + i]);
        }
        let (f0, prob) = estimate_yin_f0(&ring, 0, sr, &mut cmnd);
        if prob >= YIN_VOICED_THRESHOLD && (MIN_F0_HZ..=MAX_F0_HZ).contains(&f0) {
            f0s.push(f0);
        }
        pos += hop;
    }

    if f0s.is_empty() {
        return None;
    }

    f0s.sort_by(|a, b| a.total_cmp(b));
    let len = f0s.len();
    let f0_median_hz = if len % 2 == 1 {
        f0s[len / 2]
    } else {
        0.5 * (f0s[len / 2 - 1] + f0s[len / 2])
    };
    let q1 = f0s[len / 4];
    let q3 = f0s[(len * 3) / 4];
    let f0_iqr_hz = (q3 - q1).max(0.0);

    // Estimate rough 3-band energy ratios normalized to band 0.
    let mut band_e = [0.0_f64; 3];
    let fft_n = 512usize;
    let mut re = vec![0.0_f32; fft_n];
    let mut im = vec![0.0_f32; fft_n];
    let log2_n = fft_n.trailing_zeros() as usize;
    let bit_rev: Vec<usize> = (0..fft_n)
        .map(|i| {
            let mut x = i;
            let mut r = 0;
            for _ in 0..log2_n {
                r = (r << 1) | (x & 1);
                x >>= 1;
            }
            r
        })
        .collect();
    let twiddle_cos: Vec<f32> = (0..fft_n / 2)
        .map(|k| (-TAU * k as f32 / fft_n as f32).cos())
        .collect();
    let twiddle_sin: Vec<f32> = (0..fft_n / 2)
        .map(|k| (-TAU * k as f32 / fft_n as f32).sin())
        .collect();

    let mut frame_pos = 0usize;
    while frame_pos + fft_n <= samples.len() {
        for i in 0..fft_n {
            let w = 0.5 * (1.0 - (TAU * i as f32 / fft_n as f32).cos());
            re[i] = sanitize_sample(samples[frame_pos + i]) * w;
            im[i] = 0.0;
        }
        fft_in_place(
            &mut re,
            &mut im,
            &bit_rev,
            &twiddle_cos,
            &twiddle_sin,
            false,
        );
        for k in 1..=fft_n / 2 {
            let freq = k as f32 * sr as f32 / fft_n as f32;
            let mag2 = (re[k] * re[k] + im[k] * im[k]) as f64;
            if (200.0..800.0).contains(&freq) {
                band_e[0] += mag2;
            } else if (800.0..2400.0).contains(&freq) {
                band_e[1] += mag2;
            } else if (2400.0..5000.0).contains(&freq) {
                band_e[2] += mag2;
            }
        }
        frame_pos += fft_n;
    }

    let base = band_e[0].max(1e-9);
    let formant_ratios = [
        1.0,
        ((band_e[1] / base).sqrt() as f32).clamp(0.05, 20.0),
        ((band_e[2] / base).sqrt() as f32).clamp(0.05, 20.0),
    ];
    let sample_duration_ms = ((samples.len() as u64 * 1000) / u64::from(sr)) as u32;

    Some(SpeakerBaseline {
        f0_median_hz,
        f0_iqr_hz,
        formant_ratios,
        sample_duration_ms,
    })
}

fn estimate_yin_f0(
    ring: &[f32],
    ring_pos: usize,
    sample_rate_hz: u32,
    cmnd: &mut [f32],
) -> (f32, f32) {
    let n = ring.len();
    let max_lag = cmnd.len().min(n / 2);
    if max_lag < 4 {
        return (0.0, 0.0);
    }

    let mut energy = 0.0_f32;
    for &s in ring {
        energy += s * s;
    }
    let rms = (energy / n as f32).sqrt();
    if !rms.is_finite() || rms < 1e-4 {
        return (0.0, 0.0);
    }

    let min_lag = ((sample_rate_hz as f32 / MAX_F0_HZ).floor() as usize).max(2);
    let upper_lag = ((sample_rate_hz as f32 / MIN_F0_HZ).ceil() as usize).min(max_lag - 1);
    if min_lag >= upper_lag {
        return (0.0, 0.0);
    }

    cmnd[0] = 1.0;
    let mut running_sum = 0.0_f32;
    let half = n / 2;

    for tau in 1..=upper_lag {
        let mut diff_sum = 0.0_f32;
        for j in 0..half {
            let x0 = ring[(ring_pos + j) % n];
            let x1 = ring[(ring_pos + j + tau) % n];
            let d = x0 - x1;
            diff_sum += d * d;
        }
        running_sum += diff_sum;
        cmnd[tau] = if running_sum > 1e-12 {
            diff_sum * (tau as f32) / running_sum
        } else {
            1.0
        };
    }

    let mut best_tau = 0usize;
    let mut best_val = f32::MAX;
    for (tau, &val) in cmnd.iter().enumerate().take(upper_lag + 1).skip(min_lag) {
        if val < 0.15 {
            best_tau = tau;
            best_val = val;
            // Walk to local minimum
            let mut t = tau;
            while t < upper_lag && cmnd[t + 1] < cmnd[t] {
                t += 1;
                best_tau = t;
                best_val = cmnd[t];
            }
            break;
        }
        if val < best_val {
            best_val = val;
            best_tau = tau;
        }
    }

    if best_tau == 0 || !best_val.is_finite() {
        return (0.0, 0.0);
    }

    // Parabolic interpolation around best_tau
    let refined_tau = if best_tau > min_lag && best_tau < upper_lag {
        let s0 = cmnd[best_tau - 1];
        let s1 = cmnd[best_tau];
        let s2 = cmnd[best_tau + 1];
        let denom = 2.0 * (2.0 * s1 - s2 - s0);
        if denom.abs() > 1e-9 {
            best_tau as f32 + (s2 - s0) / denom
        } else {
            best_tau as f32
        }
    } else {
        best_tau as f32
    };

    let f0 = (sample_rate_hz as f32) / refined_tau.max(1.0);
    let voiced_prob = (1.0 - best_val).clamp(0.0, 1.0);
    (f0, voiced_prob)
}

#[inline]
fn interp_slice(buf: &[f32], pos: f32) -> f32 {
    if buf.is_empty() || !pos.is_finite() || pos < 0.0 {
        return 0.0;
    }
    let idx = pos as usize;
    if idx + 1 >= buf.len() {
        return if idx < buf.len() { buf[idx] } else { 0.0 };
    }
    let frac = pos - idx as f32;
    buf[idx] * (1.0 - frac) + buf[idx + 1] * frac
}

#[inline]
fn wrap_phase(mut phase: f32) -> f32 {
    while phase > PI {
        phase -= TAU;
    }
    while phase < -PI {
        phase += TAU;
    }
    phase
}

fn fft_in_place(
    re: &mut [f32],
    im: &mut [f32],
    bit_rev: &[usize],
    twiddle_cos: &[f32],
    twiddle_sin: &[f32],
    inverse: bool,
) {
    let n = re.len();
    for (i, &j) in bit_rev.iter().enumerate() {
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len / 2;
        let step = n / len;
        let mut start = 0usize;
        while start < n {
            for k in 0..half {
                let tw_idx = k * step;
                let w_re = twiddle_cos[tw_idx];
                let w_im = if inverse {
                    -twiddle_sin[tw_idx]
                } else {
                    twiddle_sin[tw_idx]
                };

                let even = start + k;
                let odd = even + half;
                let t_re = re[odd] * w_re - im[odd] * w_im;
                let t_im = re[odd] * w_im + im[odd] * w_re;

                re[odd] = re[even] - t_re;
                im[odd] = im[even] - t_im;
                re[even] += t_re;
                im[even] += t_im;
            }
            start += len;
        }
        len <<= 1;
    }

    if inverse {
        let inv_n = 1.0 / n as f32;
        for i in 0..n {
            re[i] *= inv_n;
            im[i] *= inv_n;
        }
    }
}
