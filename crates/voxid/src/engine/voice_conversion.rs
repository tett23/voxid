//! Real-time zero-allocation voice conversion DSP processor (ADR 0038).
//!
//! Combines low-latency YIN F0 / voicing estimation, 512-point STFT phase-vocoder
//! pitch shifting, spectral-envelope formant shifting, M/S stereo width control,
//! and dry/wet mixing without any audio-thread heap allocations or locks.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

use crate::config::{
    SpeakerBaseline, VoiceConversionLatencyMode, VoiceConversionParams, VoiceTuningMode,
};
use crate::engine::compiled_graph::GraphNodeParamKey;
use crate::engine::smoothing::{SmoothedParam, crossfade_wet_dry, smoothing_samples_for_rate};
use crate::mixer::StereoFrame;

const DEFAULT_FFT_SIZE: usize = 512;
const HIGH_SR_FFT_SIZE: usize = 1024;
const LOW_LATENCY_FFT_SIZE: usize = 256;
const HIGH_SR_LOW_LATENCY_FFT_SIZE: usize = 512;
const YIN_WINDOW_SIZE: usize = 1024;
const MIN_F0_HZ: f32 = 47.0;
const MAX_F0_HZ: f32 = 600.0;
const YIN_VOICED_THRESHOLD: f32 = 0.60;
const YIN_LPF_CUTOFF_HZ: f32 = 4000.0;
const YIN_HOP_INTERVAL: usize = 4;
const SILENCE_ENERGY_THRESHOLD: f32 = 1e-10;

#[inline]
fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

#[inline]
const fn yin_decimation_factor(sample_rate_hz: u32) -> usize {
    if sample_rate_hz >= 80_000 {
        4
    } else if sample_rate_hz >= 32_000 {
        2
    } else {
        1
    }
}

#[inline]
fn build_bit_rev_table(n: usize) -> Vec<usize> {
    let log2_n = n.trailing_zeros() as usize;
    let mut bit_rev = vec![0usize; n];
    for (i, rev) in bit_rev.iter_mut().enumerate() {
        let mut x = i;
        let mut r = 0;
        for _ in 0..log2_n {
            r = (r << 1) | (x & 1);
            x >>= 1;
        }
        *rev = r;
    }
    bit_rev
}

#[inline]
fn build_twiddle_tables(n: usize) -> (Vec<f32>, Vec<f32>) {
    let half_n = n / 2;
    let mut cos_tbl = vec![0.0_f32; half_n];
    let mut sin_tbl = vec![0.0_f32; half_n];
    for k in 0..half_n {
        let angle = -TAU * k as f32 / n as f32;
        cos_tbl[k] = angle.cos();
        sin_tbl[k] = angle.sin();
    }
    (cos_tbl, sin_tbl)
}

#[inline]
fn yin_lpf_alpha(sample_rate_hz: u32) -> f32 {
    (1.0 - (-TAU * YIN_LPF_CUTOFF_HZ / sample_rate_hz.max(8_000) as f32).exp()).clamp(0.05, 0.95)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn xorshift32(state: &mut u32) -> u32 {
    let mut x = if *state == 0 { 0x9E37_79B9 } else { *state };
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

#[inline]
fn next_unit_signed(state: &mut u32) -> f32 {
    let u = (xorshift32(state) >> 8) as f32 * (1.0 / 16_777_216.0);
    u * 2.0 - 1.0
}

#[derive(Debug, Clone, PartialEq)]
struct StftModeTables {
    fft_size: usize,
    hop_size: usize,
    window: Vec<f32>,
    window_ola_sq: Vec<f32>,
    half_bit_rev: Vec<usize>,
    half_twiddle_cos: Vec<f32>,
    half_twiddle_sin: Vec<f32>,
    twiddle_cos: Vec<f32>,
    twiddle_sin: Vec<f32>,
}

impl StftModeTables {
    fn new(fft_size: usize) -> Self {
        let hop_size = fft_size / 4;
        let ola_norm = 2.0 / 3.0;
        let mut window = vec![0.0; fft_size];
        let mut window_ola_sq = vec![0.0; fft_size];
        for (i, w) in window.iter_mut().enumerate() {
            let v = 0.5 * (1.0 - (TAU * i as f32 / fft_size as f32).cos());
            *w = v;
            window_ola_sq[i] = v * v * ola_norm;
        }
        let half_n = fft_size / 2;
        let half_bit_rev = build_bit_rev_table(half_n);
        let (half_twiddle_cos, half_twiddle_sin) = build_twiddle_tables(half_n);
        let (twiddle_cos, twiddle_sin) = build_twiddle_tables(fft_size);
        Self {
            fft_size,
            hop_size,
            window,
            window_ola_sq,
            half_bit_rev,
            half_twiddle_cos,
            half_twiddle_sin,
            twiddle_cos,
            twiddle_sin,
        }
    }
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
    yin_linear: Vec<f32>,
    yin_pos: usize,
    yin_cmnd: Vec<f32>,
    yin_decim: usize,
    yin_decim_counter: usize,
    yin_hop_counter: usize,
    yin_lpf_state: f32,
    yin_lpf_alpha: f32,
    yin_fft_re: Vec<f32>,
    yin_fft_im: Vec<f32>,
    yin_cum_sq: Vec<f32>,
    yin_bit_rev: Vec<usize>,
    yin_twiddle_cos: Vec<f32>,
    yin_twiddle_sin: Vec<f32>,

    // Voicing / transient / aspiration state (ADR 0085)
    voicing_gate: f32,
    prev_frame_energy: f32,
    noise_rng: u32,

    // Pre-allocated FFT / Phase-Vocoder / Formant buffers
    window: Vec<f32>,
    window_ola_sq: Vec<f32>,
    fft_re: Vec<f32>,
    fft_im: Vec<f32>,
    cep_re: Vec<f32>,
    cep_im: Vec<f32>,
    mag_buf: Vec<f32>,
    phase_buf: Vec<f32>,
    prev_in_phase: Vec<f32>,
    sum_out_phase: Vec<f32>,
    env_src: Vec<f32>,
    env_log: Vec<f32>,
    tilt_gain_buf: Vec<f32>,
    cached_tilt_db: f32,
    out_mag: Vec<f32>,
    out_phase: Vec<f32>,
    peak_bins: Vec<usize>,
    bin_peak: Vec<usize>,
    peak_out_phase: Vec<f32>,
    half_bit_rev: Vec<usize>,
    half_twiddle_cos: Vec<f32>,
    half_twiddle_sin: Vec<f32>,
    twiddle_cos: Vec<f32>,
    twiddle_sin: Vec<f32>,
    alt_tables: Box<StftModeTables>,

    // Click-free enable/bypass transition state (ADR 0133)
    ramp_samples: usize,
    last_enabled: bool,
    last_bypass: bool,
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    needs_state_reset: bool,
    warmup_remaining: usize,
    pending_enable_ramp: bool,
    pending_wet_ramp: bool,
}

impl VoiceConversionProcessor {
    /// Allocates all internal DSP buffers for `sample_rate_hz` off the audio thread.
    #[must_use]
    pub fn new(sample_rate_hz: u32) -> Self {
        Self::new_with_latency_mode(sample_rate_hz, VoiceConversionLatencyMode::Standard)
    }

    /// Allocates all internal DSP buffers for `sample_rate_hz` and `latency_mode` off the audio thread (ADR 0123).
    #[must_use]
    pub fn new_with_latency_mode(
        sample_rate_hz: u32,
        latency_mode: VoiceConversionLatencyMode,
    ) -> Self {
        let sr = sample_rate_hz.max(8_000);
        let std_fft_size = if sr > 48_000 {
            HIGH_SR_FFT_SIZE
        } else {
            DEFAULT_FFT_SIZE
        };
        let low_fft_size = if sr > 48_000 {
            HIGH_SR_LOW_LATENCY_FFT_SIZE
        } else {
            LOW_LATENCY_FFT_SIZE
        };
        let (active_fft_size, alt_fft_size) = match latency_mode {
            VoiceConversionLatencyMode::Standard => (std_fft_size, low_fft_size),
            VoiceConversionLatencyMode::LowLatency => (low_fft_size, std_fft_size),
        };
        let active_tables = StftModeTables::new(active_fft_size);
        let alt_tables = Box::new(StftModeTables::new(alt_fft_size));
        let max_half_bins = std_fft_size / 2 + 1;
        let yin_bit_rev = build_bit_rev_table(YIN_WINDOW_SIZE);
        let (yin_twiddle_cos, yin_twiddle_sin) = build_twiddle_tables(YIN_WINDOW_SIZE);

        let params = VoiceConversionParams {
            latency_mode,
            ..VoiceConversionParams::default()
        };
        let yin_decim = yin_decimation_factor(sr);
        let lpf_alpha = yin_lpf_alpha(sr);

        Self {
            sample_rate_hz: sr,
            fft_size: active_tables.fft_size,
            hop_size: active_tables.hop_size,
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
            in_ring: vec![0.0; std_fft_size],
            side_ring: vec![0.0; std_fft_size],
            dry_ring_l: vec![0.0; std_fft_size],
            dry_ring_r: vec![0.0; std_fft_size],
            ola_ring: vec![0.0; std_fft_size],
            ring_pos: 0,
            hop_counter: 0,
            yin_ring: vec![0.0; YIN_WINDOW_SIZE],
            yin_linear: vec![0.0; YIN_WINDOW_SIZE],
            yin_pos: 0,
            yin_cmnd: vec![0.0; YIN_WINDOW_SIZE / 2],
            yin_decim,
            yin_decim_counter: 0,
            yin_hop_counter: 0,
            yin_lpf_state: 0.0,
            yin_lpf_alpha: lpf_alpha,
            yin_fft_re: vec![0.0; YIN_WINDOW_SIZE],
            yin_fft_im: vec![0.0; YIN_WINDOW_SIZE],
            yin_cum_sq: vec![0.0; YIN_WINDOW_SIZE + 1],
            yin_bit_rev,
            yin_twiddle_cos,
            yin_twiddle_sin,
            voicing_gate: 0.0,
            prev_frame_energy: 0.0,
            noise_rng: 0x9E37_79B9,
            window: active_tables.window,
            window_ola_sq: active_tables.window_ola_sq,
            fft_re: vec![0.0; std_fft_size],
            fft_im: vec![0.0; std_fft_size],
            cep_re: vec![0.0; std_fft_size],
            cep_im: vec![0.0; std_fft_size],
            mag_buf: vec![0.0; max_half_bins],
            phase_buf: vec![0.0; max_half_bins],
            prev_in_phase: vec![0.0; max_half_bins],
            sum_out_phase: vec![0.0; max_half_bins],
            env_src: vec![1.0; max_half_bins],
            env_log: vec![0.0; max_half_bins],
            tilt_gain_buf: vec![1.0; max_half_bins],
            cached_tilt_db: 0.0,
            out_mag: vec![0.0; max_half_bins],
            out_phase: vec![0.0; max_half_bins],
            peak_bins: vec![0; max_half_bins],
            bin_peak: vec![0; max_half_bins],
            peak_out_phase: vec![0.0; max_half_bins],
            half_bit_rev: active_tables.half_bit_rev,
            half_twiddle_cos: active_tables.half_twiddle_cos,
            half_twiddle_sin: active_tables.half_twiddle_sin,
            twiddle_cos: active_tables.twiddle_cos,
            twiddle_sin: active_tables.twiddle_sin,
            alt_tables,
            ramp_samples: smoothing_samples_for_rate(sr),
            last_enabled: true,
            last_bypass: false,
            enable_gain: SmoothedParam::new(1.0),
            wet_mix: SmoothedParam::new(1.0),
            needs_state_reset: false,
            warmup_remaining: 0,
            pending_enable_ramp: false,
            pending_wet_ramp: false,
        }
    }

    /// Builds a processor initialized from TOML node parameters.
    #[must_use]
    pub fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self {
        let get_f32 = |key: &str| -> Option<f32> {
            params.get(key).and_then(|v| match v {
                toml::Value::Float(f) if f.is_finite() => Some(*f as f32),
                toml::Value::Integer(i) => Some(*i as f32),
                _ => None,
            })
        };
        let latency_mode = if let Some(toml::Value::String(mode_str)) = params.get("latency_mode")
            && let Some(m) = VoiceConversionLatencyMode::parse(mode_str)
        {
            m
        } else if let Some(m_val) = get_f32("latency_mode") {
            VoiceConversionLatencyMode::from_param_f32(m_val)
        } else {
            VoiceConversionLatencyMode::Standard
        };
        let mut proc = Self::new_with_latency_mode(sample_rate_hz, latency_mode);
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
        if let Some(v) = get_f32("breathiness_pct") {
            proc.set_param(GraphNodeParamKey::BreathinessPct, v);
        }
        if let Some(v) = get_f32("spectral_tilt_db") {
            proc.set_param(GraphNodeParamKey::SpectralTiltDb, v);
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

    /// Configured STFT FFT window size in samples.
    #[must_use]
    pub const fn fft_size(&self) -> usize {
        self.fft_size
    }

    /// Configured STFT hop size in samples.
    #[must_use]
    pub const fn hop_size(&self) -> usize {
        self.hop_size
    }

    /// Configured STFT latency mode (ADR 0123).
    #[must_use]
    pub const fn latency_mode(&self) -> VoiceConversionLatencyMode {
        self.params.latency_mode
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
            GraphNodeParamKey::BreathinessPct => {
                self.params.breathiness_pct = value.clamp(0.0, 100.0);
            }
            GraphNodeParamKey::SpectralTiltDb => {
                self.params.spectral_tilt_db = value.clamp(-6.0, 6.0);
            }
            GraphNodeParamKey::VoiceTuningMode => {
                self.mode = VoiceTuningMode::from_param_f32(value);
            }
            GraphNodeParamKey::LatencyMode => {
                let next_mode = VoiceConversionLatencyMode::from_param_f32(value);
                if next_mode != self.params.latency_mode {
                    self.params.latency_mode = next_mode;
                    core::mem::swap(&mut self.fft_size, &mut self.alt_tables.fft_size);
                    core::mem::swap(&mut self.hop_size, &mut self.alt_tables.hop_size);
                    core::mem::swap(&mut self.window, &mut self.alt_tables.window);
                    core::mem::swap(&mut self.window_ola_sq, &mut self.alt_tables.window_ola_sq);
                    core::mem::swap(&mut self.half_bit_rev, &mut self.alt_tables.half_bit_rev);
                    core::mem::swap(
                        &mut self.half_twiddle_cos,
                        &mut self.alt_tables.half_twiddle_cos,
                    );
                    core::mem::swap(
                        &mut self.half_twiddle_sin,
                        &mut self.alt_tables.half_twiddle_sin,
                    );
                    core::mem::swap(&mut self.twiddle_cos, &mut self.alt_tables.twiddle_cos);
                    core::mem::swap(&mut self.twiddle_sin, &mut self.alt_tables.twiddle_sin);
                    self.reset_dsp_state();
                }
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
        let tilt_db = self.effective_params.spectral_tilt_db;
        if (tilt_db - self.cached_tilt_db).abs() > 1e-6 {
            self.cached_tilt_db = tilt_db;
            if tilt_db.abs() <= 1e-4 {
                self.tilt_gain_buf.fill(1.0);
            } else {
                let bin_hz = self.sample_rate_hz as f32 / self.fft_size as f32;
                for (k, gain) in self.tilt_gain_buf.iter_mut().enumerate() {
                    let freq = (k as f32 * bin_hz).max(20.0);
                    let gain_db = tilt_db * ((freq / 1000.0).log2() / 3.0).clamp(-1.0, 1.0);
                    *gain = 10.0_f32.powf(gain_db / 20.0);
                }
            }
        }
    }

    /// Synchronizes initial enable/bypass smoothing state without a ramp (for graph compilation).
    pub fn sync_enable_bypass_state(&mut self, enabled: bool, bypass: bool) {
        self.last_enabled = enabled;
        self.last_bypass = bypass;
        self.enable_gain = SmoothedParam::new(if enabled { 1.0 } else { 0.0 });
        self.wet_mix = SmoothedParam::new(if bypass { 0.0 } else { 1.0 });
        self.needs_state_reset = false;
        self.warmup_remaining = 0;
        self.pending_enable_ramp = false;
        self.pending_wet_ramp = false;
    }

    pub(crate) fn reset_dsp_state(&mut self) {
        self.ola_ring.fill(0.0);
        self.dry_ring_l.fill(0.0);
        self.dry_ring_r.fill(0.0);
        self.side_ring.fill(0.0);
        self.in_ring.fill(0.0);
        self.ring_pos = 0;
        self.hop_counter = 0;
        self.prev_in_phase.fill(0.0);
        self.sum_out_phase.fill(0.0);
        self.yin_ring.fill(0.0);
        self.yin_pos = 0;
        self.yin_decim_counter = 0;
        self.yin_hop_counter = 0;
        self.yin_lpf_state = 0.0;
        self.voicing_gate = 0.0;
        self.prev_frame_energy = 0.0;
        self.warmup_remaining = 0;
        self.pending_enable_ramp = false;
        self.pending_wet_ramp = false;
    }

    #[inline]
    fn soft_clip_sample(x: f32) -> f32 {
        let x = sanitize_sample(x);
        let ax = x.abs();
        if ax <= 0.85 {
            x
        } else {
            let excess = (ax - 0.85) / 0.15;
            x.signum() * (0.85 + 0.15 * excess.tanh())
        }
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
        if enabled != self.last_enabled {
            self.last_enabled = enabled;
            if enabled {
                if !bypass && self.enable_gain.current <= f32::EPSILON {
                    self.warmup_remaining = self.fft_size;
                    self.pending_enable_ramp = true;
                } else {
                    self.pending_enable_ramp = false;
                    self.enable_gain.set_target(1.0, self.ramp_samples);
                }
            } else {
                self.pending_enable_ramp = false;
                self.warmup_remaining = 0;
                self.enable_gain.set_target(0.0, self.ramp_samples);
                self.needs_state_reset = true;
            }
        }
        if bypass != self.last_bypass {
            self.last_bypass = bypass;
            if !bypass {
                if enabled && self.wet_mix.current <= f32::EPSILON {
                    self.warmup_remaining = self.fft_size;
                    self.pending_wet_ramp = true;
                } else {
                    self.pending_wet_ramp = false;
                    self.wet_mix.set_target(1.0, self.ramp_samples);
                }
            } else {
                self.pending_wet_ramp = false;
                self.warmup_remaining = 0;
                self.wet_mix.set_target(0.0, self.ramp_samples);
                self.needs_state_reset = true;
            }
        }
        if enabled && !bypass {
            self.needs_state_reset = false;
        }

        if self.warmup_remaining == 0 && !self.pending_enable_ramp && !self.pending_wet_ramp {
            if !enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0 {
                if self.needs_state_reset {
                    self.reset_dsp_state();
                    self.needs_state_reset = false;
                }
                output[..n].fill([0.0, 0.0]);
                return;
            }
            if bypass
                && self.enable_gain.is_settled()
                && self.wet_mix.is_settled()
                && self.wet_mix.current <= 0.0
            {
                if self.needs_state_reset {
                    self.reset_dsp_state();
                    self.needs_state_reset = false;
                }
                for i in 0..n {
                    output[i] = [sanitize_sample(input[i][0]), sanitize_sample(input[i][1])];
                }
                return;
            }
        }

        let fft_mask = self.fft_size - 1;
        let yin_mask = YIN_WINDOW_SIZE - 1;
        let lpf_alpha = self.yin_lpf_alpha;
        for i in 0..n {
            let l = sanitize_sample(input[i][0]);
            let r = sanitize_sample(input[i][1]);
            let mid = 0.5 * (l + r);
            let side = 0.5 * (l - r);

            let pos = self.ring_pos;
            let dry_l = sanitize_sample(self.dry_ring_l[pos]);
            let dry_r = sanitize_sample(self.dry_ring_r[pos]);
            let delayed_side = sanitize_sample(self.side_ring[pos]);
            let wet_mid = Self::soft_clip_sample(self.ola_ring[pos]);

            self.dry_ring_l[pos] = l;
            self.dry_ring_r[pos] = r;
            self.side_ring[pos] = side;
            self.in_ring[pos] = mid;
            self.ola_ring[pos] = 0.0;
            self.ring_pos = (pos + 1) & fft_mask;

            self.yin_lpf_state += lpf_alpha * (mid - self.yin_lpf_state);
            self.yin_decim_counter += 1;
            if self.yin_decim_counter >= self.yin_decim {
                self.yin_decim_counter = 0;
                self.yin_ring[self.yin_pos] = sanitize_sample(self.yin_lpf_state);
                self.yin_pos = (self.yin_pos + 1) & yin_mask;
            }

            self.hop_counter += 1;
            if self.hop_counter >= self.hop_size {
                self.hop_counter = 0;
                self.process_hop();
            }

            let width = self.effective_params.stereo_width_pct * 0.01;
            let wet_l = Self::soft_clip_sample(wet_mid + width * delayed_side);
            let wet_r = Self::soft_clip_sample(wet_mid - width * delayed_side);
            let wet_mix = self.effective_params.mix_pct * 0.01;
            let dry_mix = 1.0 - wet_mix;

            let processed = [
                sanitize_sample(dry_mix * dry_l + wet_mix * wet_l),
                sanitize_sample(dry_mix * dry_r + wet_mix * wet_r),
            ];
            let g = self.enable_gain.next_sample();
            let w = self.wet_mix.next_sample();
            let out = crossfade_wet_dry([l, r], processed, w, g);
            output[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
            if self.warmup_remaining > 0 {
                self.warmup_remaining -= 1;
                if self.warmup_remaining == 0 {
                    if self.pending_enable_ramp {
                        self.pending_enable_ramp = false;
                        if enabled {
                            self.enable_gain.set_target(1.0, self.ramp_samples);
                        }
                    }
                    if self.pending_wet_ramp {
                        self.pending_wet_ramp = false;
                        if !bypass {
                            self.wet_mix.set_target(1.0, self.ramp_samples);
                        }
                    }
                }
            }
        }

        if self.needs_state_reset
            && ((!enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0)
                || (bypass && self.wet_mix.is_settled() && self.wet_mix.current <= 0.0))
        {
            self.reset_dsp_state();
            self.needs_state_reset = false;
        }
    }

    fn process_hop(&mut self) {
        crate::profile_scope!(crate::profiler::span::SPAN_DSP_VOICE_CONVERSION_STFT);
        self.recompute_effective_params();
        if self.effective_params.mix_pct <= 1e-4 {
            return;
        }

        let fft_n = self.fft_size;
        let half_bins = fft_n / 2 + 1;
        let ring_pos = self.ring_pos;
        let first_len = fft_n - ring_pos;

        let mut input_energy = 0.0_f32;
        for (i, &raw) in self.in_ring[ring_pos..fft_n].iter().enumerate() {
            let s = sanitize_sample(raw);
            input_energy += s * s;
            self.cep_re[i] = s * self.window[i];
        }
        for (j, &raw) in self.in_ring[..ring_pos].iter().enumerate() {
            let i = first_len + j;
            let s = sanitize_sample(raw);
            input_energy += s * s;
            self.cep_re[i] = s * self.window[i];
        }
        if !input_energy.is_finite() || input_energy < SILENCE_ENERGY_THRESHOLD {
            self.prev_frame_energy = 0.0;
            self.voicing_gate *= 0.5;
            if self.mode == VoiceTuningMode::LiveDynamic {
                self.live_f0_hz = 0.0;
                self.live_voiced_prob = 0.0;
                self.live_pitch_ema_st *= 0.65;
                self.recompute_effective_params();
            }
            return;
        }

        if self.yin_hop_counter == 0 {
            let yin_sr = (self.sample_rate_hz / self.yin_decim as u32).max(8_000);
            let (f0_hz, voiced_prob) = estimate_yin_f0_fft(
                &self.yin_ring,
                self.yin_pos,
                yin_sr,
                &mut self.yin_cmnd,
                &mut self.yin_linear,
                &mut self.yin_fft_re,
                &mut self.yin_fft_im,
                &mut self.yin_cum_sq,
                &self.yin_bit_rev,
                &self.yin_twiddle_cos,
                &self.yin_twiddle_sin,
            );
            self.live_f0_hz = f0_hz;
            self.live_voiced_prob = voiced_prob;
        }
        self.yin_hop_counter = (self.yin_hop_counter + 1) & (YIN_HOP_INTERVAL - 1);

        let is_identity_transform = self.mode != VoiceTuningMode::LiveDynamic
            && self.effective_params.pitch_semitones.abs() <= 1e-4
            && self.effective_params.formant_shift_st.abs() <= 1e-4
            && self.effective_params.spectral_tilt_db.abs() <= 1e-4
            && self.effective_params.breathiness_pct.abs() <= 1e-4;
        if is_identity_transform {
            for (i, (&raw, &w)) in self.in_ring[ring_pos..fft_n]
                .iter()
                .zip(self.window_ola_sq[..first_len].iter())
                .enumerate()
            {
                self.ola_ring[ring_pos + i] += sanitize_sample(raw) * w;
            }
            for (j, (&raw, &w)) in self.in_ring[..ring_pos]
                .iter()
                .zip(self.window_ola_sq[first_len..fft_n].iter())
                .enumerate()
            {
                self.ola_ring[j] += sanitize_sample(raw) * w;
            }
            return;
        }

        let f0_hz = self.live_f0_hz;
        let voiced_prob = self.live_voiced_prob;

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
            self.recompute_effective_params();
        }

        real_fft_forward(
            &self.cep_re[..fft_n],
            &mut self.fft_re[..fft_n],
            &mut self.fft_im[..fft_n],
            &self.half_bit_rev,
            &self.half_twiddle_cos,
            &self.half_twiddle_sin,
            &self.twiddle_cos,
            &self.twiddle_sin,
        );

        // All-mode unvoiced consonant protection via smoothstep + asymmetric EMA (ADR 0085).
        let target_gate = smoothstep(0.20, 0.55, voiced_prob);
        let gate_alpha = if target_gate > self.voicing_gate {
            0.45
        } else {
            0.12
        };
        self.voicing_gate =
            (self.voicing_gate + gate_alpha * (target_gate - self.voicing_gate)).clamp(0.0, 1.0);

        let eff_pitch_st = self.effective_params.pitch_semitones * self.voicing_gate;
        let eff_formant_st =
            self.effective_params.formant_shift_st * (0.25 + 0.75 * self.voicing_gate);
        let need_envelope = eff_pitch_st.abs() > 1e-4 || eff_formant_st.abs() > 1e-4;

        let mut frame_energy = 0.0_f32;
        for k in 0..half_bins {
            let re = self.fft_re[k];
            let im = self.fft_im[k];
            let mag2 = re * re + im * im;
            frame_energy += mag2;
            let mag = mag2.sqrt();
            let phase = im.atan2(re);
            self.mag_buf[k] = mag;
            self.phase_buf[k] = phase;
            if need_envelope {
                self.env_log[k] = (mag + 1e-6).ln();
            }
        }

        // Transient onset reset on unvoiced attack frames.
        if frame_energy > self.prev_frame_energy * 4.0 && voiced_prob < 0.55 {
            self.sum_out_phase[..half_bins].copy_from_slice(&self.phase_buf[..half_bins]);
        }
        self.prev_frame_energy = frame_energy;

        if need_envelope {
            // Cepstral liftering spectral envelope estimation (ADR 0085).
            self.cep_re[..half_bins].copy_from_slice(&self.env_log[..half_bins]);
            self.cep_im[..half_bins].fill(0.0);

            real_fft_inverse(
                &mut self.cep_re[..fft_n],
                &mut self.cep_im[..fft_n],
                &mut self.fft_re[..fft_n],
                &self.half_bit_rev,
                &self.half_twiddle_cos,
                &self.half_twiddle_sin,
                &self.twiddle_cos,
                &self.twiddle_sin,
            );

            let base_lifter = ((self.sample_rate_hz as f32) * 0.0016).round() as usize;
            let f0_capped = if voiced_prob >= YIN_VOICED_THRESHOLD && f0_hz > 0.0 {
                let t0 = self.sample_rate_hz as f32 / f0_hz;
                base_lifter.min((t0 * 0.65).floor() as usize)
            } else {
                base_lifter
            };
            let lifter = f0_capped.clamp(16, fft_n / 4);

            let (sin_step, cos_step) = (PI / lifter as f32).sin_cos();
            let mut cos_q = 1.0_f32;
            let mut sin_q = 0.0_f32;
            for q in 0..=lifter {
                let w = 0.5 * (1.0 + cos_q);
                self.fft_re[q] *= w;
                if q > 0 && q < fft_n / 2 {
                    self.fft_re[fft_n - q] *= w;
                }
                let next_cos = cos_q * cos_step - sin_q * sin_step;
                let next_sin = sin_q * cos_step + cos_q * sin_step;
                cos_q = next_cos;
                sin_q = next_sin;
            }
            self.fft_re[(lifter + 1)..(fft_n - lifter)].fill(0.0);

            real_fft_forward(
                &self.fft_re[..fft_n],
                &mut self.cep_re[..fft_n],
                &mut self.cep_im[..fft_n],
                &self.half_bit_rev,
                &self.half_twiddle_cos,
                &self.half_twiddle_sin,
                &self.twiddle_cos,
                &self.twiddle_sin,
            );
            for k in 0..half_bins {
                self.env_src[k] = self.cep_re[k].clamp(-20.0, 20.0).exp();
            }
        }

        let pitch_ratio = 2.0_f32.powf(eff_pitch_st / 12.0);
        let formant_ratio = 2.0_f32.powf(eff_formant_st / 12.0);
        let expected_step = TAU * self.hop_size as f32 / fft_n as f32;

        // Laroche & Dolson vertical phase locking: 1) detect local peaks & map every bin.
        let mut num_peaks = 0usize;
        for b in 1..half_bins.saturating_sub(1) {
            if self.mag_buf[b] >= self.mag_buf[b - 1] && self.mag_buf[b] > self.mag_buf[b + 1] {
                self.peak_bins[num_peaks] = b;
                num_peaks += 1;
            }
        }
        if num_peaks > 0 {
            let mut p_cursor = 0usize;
            for b in 0..half_bins {
                while p_cursor + 1 < num_peaks
                    && self.peak_bins[p_cursor + 1].abs_diff(b)
                        <= self.peak_bins[p_cursor].abs_diff(b)
                {
                    p_cursor += 1;
                }
                self.bin_peak[b] = p_cursor;
            }
            // Pass 1: advance output center-bin phase for each peak.
            for p_idx in 0..num_peaks {
                let p_bin = self.peak_bins[p_idx];
                let cur_phase = self.phase_buf[p_bin];
                let prev_phase = self.prev_in_phase[p_bin];
                let delta = wrap_phase(cur_phase - prev_phase - p_bin as f32 * expected_step);
                let true_freq = p_bin as f32 * expected_step + delta;
                let out_center_bin =
                    ((p_bin as f32 * pitch_ratio).round() as usize).min(half_bins - 1);
                self.peak_out_phase[p_idx] =
                    wrap_phase(self.sum_out_phase[out_center_bin] + true_freq * pitch_ratio);
            }
        }

        let tilt_active = self.effective_params.spectral_tilt_db.abs() > 1e-4;
        let bin_hz = self.sample_rate_hz as f32 / fft_n as f32;

        // Pass 2: magnitude envelope + spectral tilt + phase locking.
        for k in 0..half_bins {
            let k_src_f = k as f32 / pitch_ratio;
            let mag = interp_slice(&self.mag_buf, k_src_f);
            let env_gain = if need_envelope {
                let k_env_src = interp_slice(&self.env_src, k_src_f).max(1e-6);
                let k_env_tgt = interp_slice(&self.env_src, k as f32 / formant_ratio).max(1e-6);
                (k_env_tgt / k_env_src).clamp(0.25, 4.0)
            } else {
                1.0
            };

            let tilt_gain = if tilt_active {
                self.tilt_gain_buf[k]
            } else {
                1.0
            };

            let src_bin = (k_src_f.round() as usize).min(half_bins - 1);
            let shifted_phase = if num_peaks > 0 {
                let p_idx = self.bin_peak[src_bin];
                let p_src = self.peak_bins[p_idx];
                wrap_phase(
                    self.peak_out_phase[p_idx] + (self.phase_buf[src_bin] - self.phase_buf[p_src]),
                )
            } else {
                let cur_phase = self.phase_buf[src_bin];
                let prev_phase = self.prev_in_phase[src_bin];
                let delta = wrap_phase(cur_phase - prev_phase - src_bin as f32 * expected_step);
                let true_freq = src_bin as f32 * expected_step + delta;
                wrap_phase(self.sum_out_phase[k] + true_freq * pitch_ratio)
            };

            self.out_mag[k] = mag * env_gain * tilt_gain;
            self.out_phase[k] = shifted_phase;
        }

        self.prev_in_phase[..half_bins].copy_from_slice(&self.phase_buf[..half_bins]);
        self.sum_out_phase[..half_bins].copy_from_slice(&self.out_phase[..half_bins]);

        let breath_amount = (self.effective_params.breathiness_pct * 0.01) * self.voicing_gate;
        let add_breath = breath_amount > 1e-4 && frame_energy > 1e-10;
        let mean_mag = if add_breath {
            (frame_energy / half_bins as f32).sqrt()
        } else {
            0.0
        };

        for k in 0..half_bins {
            let m = self.out_mag[k];
            let p = self.out_phase[k];
            let (sin_p, cos_p) = p.sin_cos();
            let mut re = m * cos_p;
            let mut im = m * sin_p;

            if add_breath && k > 0 {
                let freq = k as f32 * bin_hz;
                let band_w = if freq < 1500.0 {
                    (freq / 1500.0).powi(2)
                } else if freq <= 8000.0 {
                    1.0
                } else {
                    (8000.0 / freq).powi(2)
                };
                if band_w > 0.02 {
                    let noise_amp = breath_amount
                        * 0.35
                        * band_w
                        * mean_mag
                        * next_unit_signed(&mut self.noise_rng);
                    let noise_phase = next_unit_signed(&mut self.noise_rng) * PI;
                    let (n_sin, n_cos) = noise_phase.sin_cos();
                    re += noise_amp * n_cos;
                    im += noise_amp * n_sin;
                }
            }

            self.fft_re[k] = re;
            self.fft_im[k] = im;
        }

        real_fft_inverse(
            &mut self.fft_re[..fft_n],
            &mut self.fft_im[..fft_n],
            &mut self.cep_re[..fft_n],
            &self.half_bit_rev,
            &self.half_twiddle_cos,
            &self.half_twiddle_sin,
            &self.twiddle_cos,
            &self.twiddle_sin,
        );

        // COLA normalization for Hann analysis * Hann synthesis at 75% overlap (sum(w^2) = 1.5).
        let ola_norm = 2.0 / 3.0;
        for (i, (&raw, &w)) in self.cep_re[..first_len]
            .iter()
            .zip(self.window[..first_len].iter())
            .enumerate()
        {
            self.ola_ring[ring_pos + i] += sanitize_sample(raw) * w * ola_norm;
        }
        for (j, (&raw, &w)) in self.cep_re[first_len..fft_n]
            .iter()
            .zip(self.window[first_len..fft_n].iter())
            .enumerate()
        {
            self.ola_ring[j] += sanitize_sample(raw) * w * ola_norm;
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
    let yin_decim = yin_decimation_factor(sr);
    let yin_sr = (sr / yin_decim as u32).max(8_000);
    let lpf_alpha = yin_lpf_alpha(sr);
    let mut lpf_state = 0.0_f32;
    let mut decim_samples = Vec::with_capacity(samples.len() / yin_decim + 1);
    for (idx, &s) in samples.iter().enumerate() {
        let x = sanitize_sample(s);
        lpf_state += lpf_alpha * (x - lpf_state);
        if (idx + 1) % yin_decim == 0 {
            decim_samples.push(lpf_state);
        }
    }

    let (yin_samples, effective_yin_sr) = if decim_samples.len() >= YIN_WINDOW_SIZE {
        (decim_samples.as_slice(), yin_sr)
    } else {
        (samples, sr)
    };

    let hop = 256usize;
    let mut ring = vec![0.0_f32; YIN_WINDOW_SIZE];
    let mut cmnd = vec![0.0_f32; YIN_WINDOW_SIZE / 2];
    let mut f0s = Vec::new();

    let mut pos = 0usize;
    while pos + YIN_WINDOW_SIZE <= yin_samples.len() {
        for (i, slot) in ring.iter_mut().enumerate() {
            *slot = sanitize_sample(yin_samples[pos + i]);
        }
        let (f0, prob) = estimate_yin_f0(&ring, 0, effective_yin_sr, &mut cmnd);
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
    let mut linear = vec![0.0_f32; ring.len()];
    estimate_yin_f0_with_scratch(ring, ring_pos, sample_rate_hz, cmnd, &mut linear)
}

#[allow(clippy::too_many_arguments)]
fn estimate_yin_f0_fft(
    ring: &[f32],
    ring_pos: usize,
    sample_rate_hz: u32,
    cmnd: &mut [f32],
    linear: &mut [f32],
    fft_re: &mut [f32],
    fft_im: &mut [f32],
    cum_sq: &mut [f32],
    bit_rev: &[usize],
    tw_cos: &[f32],
    tw_sin: &[f32],
) -> (f32, f32) {
    let n = ring.len();
    let max_lag = cmnd.len().min(n / 2);
    if max_lag < 4 || linear.len() < n || fft_re.len() < n || fft_im.len() < n || cum_sq.len() <= n
    {
        return (0.0, 0.0);
    }

    let (tail, head) = ring.split_at(ring_pos);
    linear[..head.len()].copy_from_slice(head);
    linear[head.len()..n].copy_from_slice(tail);

    cum_sq[0] = 0.0;
    let mut acc = 0.0_f32;
    for (i, &s) in linear[..n].iter().enumerate() {
        acc += s * s;
        cum_sq[i + 1] = acc;
    }
    let rms = (acc / n as f32).sqrt();
    if !rms.is_finite() || rms < 1e-4 {
        return (0.0, 0.0);
    }

    let min_lag = ((sample_rate_hz as f32 / MAX_F0_HZ).floor() as usize).max(2);
    let upper_lag = ((sample_rate_hz as f32 / MIN_F0_HZ).ceil() as usize).min(max_lag - 1);
    if min_lag >= upper_lag {
        return (0.0, 0.0);
    }

    let half = n / 2;
    // Pack a = [linear[0..half], 0..0] in real part and b = linear[0..n] in imag part.
    fft_re[..half].copy_from_slice(&linear[..half]);
    fft_re[half..n].fill(0.0);
    fft_im[..n].copy_from_slice(&linear[..n]);

    fft_in_place(
        &mut fft_re[..n],
        &mut fft_im[..n],
        bit_rev,
        tw_cos,
        tw_sin,
        false,
    );

    // Cross-correlation spectrum: conj(A[k]) * B[k]
    fft_re[0] *= fft_im[0];
    fft_im[0] = 0.0;
    fft_re[half] *= fft_im[half];
    fft_im[half] = 0.0;
    for k in 1..half {
        let m = n - k;
        let zr_k = fft_re[k];
        let zi_k = fft_im[k];
        let zr_m = fft_re[m];
        let zi_m = fft_im[m];

        let a_re = 0.5 * (zr_k + zr_m);
        let a_im = 0.5 * (zi_k - zi_m);
        let b_re = 0.5 * (zi_k + zi_m);
        let b_im = -0.5 * (zr_k - zr_m);

        let c_re = a_re * b_re + a_im * b_im;
        let c_im = a_re * b_im - a_im * b_re;

        fft_re[k] = c_re;
        fft_im[k] = c_im;
        fft_re[m] = c_re;
        fft_im[m] = -c_im;
    }

    fft_in_place(
        &mut fft_re[..n],
        &mut fft_im[..n],
        bit_rev,
        tw_cos,
        tw_sin,
        true,
    );

    cmnd[0] = 1.0;
    let base_energy = cum_sq[half];
    let mut running_sum = 0.0_f32;
    for tau in 1..=upper_lag {
        let shifted_energy = cum_sq[tau + half] - cum_sq[tau];
        let diff_sum = (base_energy + shifted_energy - 2.0 * fft_re[tau]).max(0.0);
        running_sum += diff_sum;
        cmnd[tau] = if running_sum > 1e-12 {
            diff_sum * (tau as f32) / running_sum
        } else {
            1.0
        };
    }

    pick_yin_f0(cmnd, min_lag, upper_lag, sample_rate_hz)
}

fn estimate_yin_f0_with_scratch(
    ring: &[f32],
    ring_pos: usize,
    sample_rate_hz: u32,
    cmnd: &mut [f32],
    linear: &mut [f32],
) -> (f32, f32) {
    let n = ring.len();
    let max_lag = cmnd.len().min(n / 2);
    if max_lag < 4 || linear.len() < n {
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

    let (tail, head) = ring.split_at(ring_pos);
    linear[..head.len()].copy_from_slice(head);
    linear[head.len()..n].copy_from_slice(tail);

    cmnd[0] = 1.0;
    let mut running_sum = 0.0_f32;
    let half = n / 2;
    let base = &linear[..half];

    for tau in 1..=upper_lag {
        let shifted = &linear[tau..tau + half];
        let mut diff_sum = 0.0_f32;
        for (&x0, &x1) in base.iter().zip(shifted.iter()) {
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

    pick_yin_f0(cmnd, min_lag, upper_lag, sample_rate_hz)
}

fn pick_yin_f0(cmnd: &[f32], min_lag: usize, upper_lag: usize, sample_rate_hz: u32) -> (f32, f32) {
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
fn wrap_phase(phase: f32) -> f32 {
    phase - TAU * (phase * (1.0 / TAU)).round()
}

#[allow(clippy::too_many_arguments)]
fn real_fft_forward(
    input_real: &[f32],
    out_re: &mut [f32],
    out_im: &mut [f32],
    half_bit_rev: &[usize],
    half_tw_cos: &[f32],
    half_tw_sin: &[f32],
    tw_cos: &[f32],
    tw_sin: &[f32],
) {
    let n = input_real.len();
    let half_n = n / 2;
    let quarter_n = half_n / 2;
    for k in 0..half_n {
        out_re[k] = input_real[2 * k];
        out_im[k] = input_real[2 * k + 1];
    }
    fft_in_place(
        &mut out_re[..half_n],
        &mut out_im[..half_n],
        half_bit_rev,
        half_tw_cos,
        half_tw_sin,
        false,
    );

    let z0_re = out_re[0];
    let z0_im = out_im[0];
    out_re[0] = z0_re + z0_im;
    out_im[0] = 0.0;
    out_re[half_n] = z0_re - z0_im;
    out_im[half_n] = 0.0;
    out_im[quarter_n] = -out_im[quarter_n];

    for k in 1..quarter_n {
        let m = half_n - k;
        let zk_re = out_re[k];
        let zk_im = out_im[k];
        let zm_re = out_re[m];
        let zm_im = out_im[m];

        let ze_re = 0.5 * (zk_re + zm_re);
        let ze_im = 0.5 * (zk_im - zm_im);
        let zo_re = 0.5 * (zk_im + zm_im);
        let zo_im = -0.5 * (zk_re - zm_re);

        let w_re = tw_cos[k];
        let w_im = tw_sin[k];
        let t_re = w_re * zo_re - w_im * zo_im;
        let t_im = w_re * zo_im + w_im * zo_re;

        out_re[k] = ze_re + t_re;
        out_im[k] = ze_im + t_im;
        out_re[m] = ze_re - t_re;
        out_im[m] = -ze_im + t_im;
    }
}

#[allow(clippy::too_many_arguments)]
fn real_fft_inverse(
    spec_re: &mut [f32],
    spec_im: &mut [f32],
    out_real: &mut [f32],
    half_bit_rev: &[usize],
    half_tw_cos: &[f32],
    half_tw_sin: &[f32],
    tw_cos: &[f32],
    tw_sin: &[f32],
) {
    let n = out_real.len();
    let half_n = n / 2;
    let quarter_n = half_n / 2;

    let x0 = spec_re[0];
    let xn2 = spec_re[half_n];
    spec_re[0] = 0.5 * (x0 + xn2);
    spec_im[0] = 0.5 * (x0 - xn2);
    spec_im[quarter_n] = -spec_im[quarter_n];

    for k in 1..quarter_n {
        let m = half_n - k;
        let xk_re = spec_re[k];
        let xk_im = spec_im[k];
        let xm_re = spec_re[m];
        let xm_im = spec_im[m];

        let ze_re = 0.5 * (xk_re + xm_re);
        let ze_im = 0.5 * (xk_im - xm_im);
        let d_re = xk_re - xm_re;
        let d_im = xk_im + xm_im;

        let w_re = tw_cos[k];
        let w_im = -tw_sin[k];
        let t_re = 0.5 * (w_re * d_re - w_im * d_im);
        let t_im = 0.5 * (w_re * d_im + w_im * d_re);

        spec_re[k] = ze_re - t_im;
        spec_im[k] = ze_im + t_re;
        spec_re[m] = ze_re + t_im;
        spec_im[m] = -ze_im + t_re;
    }

    fft_in_place(
        &mut spec_re[..half_n],
        &mut spec_im[..half_n],
        half_bit_rev,
        half_tw_cos,
        half_tw_sin,
        true,
    );

    for k in 0..half_n {
        out_real[2 * k] = spec_re[k];
        out_real[2 * k + 1] = spec_im[k];
    }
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
