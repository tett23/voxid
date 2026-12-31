//! Pre-compiled DAG audio graph and lock-free SPSC return queue for
//! zero-allocation audio-thread graph swapping
//! (docs/adr/0011-node-editor-audio-graph.md).

use std::cell::UnsafeCell;
use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::config::{
    AudioGraphConfig, BuiltInVoicePreset, DuckingTarget, EQ_MAX_FREQ_HZ, EQ_MAX_GAIN_DB, EQ_MAX_Q,
    EQ_MIN_FREQ_HZ, EQ_MIN_GAIN_DB, EQ_MIN_Q, EqBandConfig, EqFilterType, GraphNodeKind,
    InputChannelMode, MAX_EQ_BANDS, NodeGroupKind, ParametricEqConfig, SidechainDuckingConfig,
    VoxidConfig, classify_node_group,
};
use crate::mixer::{StereoFrame, db_to_linear, pan_gains};
use crate::profile_scope;
use crate::profiler::span::{
    SPAN_COMPILED_GRAPH_BLOCK, SPAN_COMPILED_NODE_CONVERSION, SPAN_COMPILED_NODE_DELAY,
    SPAN_COMPILED_NODE_GAIN_PAN, SPAN_COMPILED_NODE_INPUT, SPAN_COMPILED_NODE_OUTPUT,
    SPAN_COMPILED_NODE_SPLITTER, SPAN_COMPILED_NODE_SUM, SPAN_DSP_DUCKING,
    SPAN_DSP_NOISE_SUPPRESSOR, SPAN_DSP_PARAMETRIC_EQ, SPAN_DSP_VOICE_ISOLATION,
};

use super::EngineError;
use super::binaural::BinauralPannerProcessor;
use super::reverb::ReverbProcessor;
use super::smoothing::{SmoothedParam, crossfade_wet_dry, smoothing_samples_for_rate};
use super::voice_conversion::VoiceConversionProcessor;
use super::voice_isolation::VoiceIsolationProcessor;

/// Default capacity of the SPSC queue returning replaced graphs to the control thread.
pub const DEFAULT_GRAPH_RETURN_CAPACITY: usize = 32;

#[inline]
pub(crate) fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

#[inline]
fn effective_enable_bypass(node: &CompiledNode) -> (bool, bool) {
    if node.group_kind == Some(NodeGroupKind::Series) {
        (true, !node.enabled || node.bypass)
    } else {
        (node.enabled, node.bypass)
    }
}

fn fill_compiled_input_node(
    node: &mut CompiledNode,
    inputs: &[&[StereoFrame]],
    input_duck_gains: &[Vec<f32>],
    input_eqs: &mut [ParametricEqProcessor],
    n: usize,
    apply_input_routing: bool,
) {
    let (eff_enabled, _) = effective_enable_bypass(node);
    if !eff_enabled && node.enable_gain.is_settled() && node.enable_gain.current <= 0.0 {
        node.output_buffer[..n].fill([0.0, 0.0]);
        return;
    }
    let Some(dev_idx) = node.device_index else {
        node.output_buffer[..n].fill([0.0, 0.0]);
        return;
    };
    let Some(in_buf) = inputs.get(dev_idx) else {
        node.output_buffer[..n].fill([0.0, 0.0]);
        return;
    };

    let copy_n = n.min(in_buf.len());
    let duck = input_duck_gains.get(dev_idx);
    let mut eq_opt = input_eqs.get_mut(dev_idx);
    for i in 0..n {
        let dry = if i < copy_n {
            [sanitize_sample(in_buf[i][0]), sanitize_sample(in_buf[i][1])]
        } else {
            [0.0, 0.0]
        };
        let dg = duck.and_then(|v| v.get(i).copied()).unwrap_or(1.0);
        let routed = if apply_input_routing {
            node.channel_mode.route_frame(dry)
        } else {
            dry
        };
        let pre_eq = [
            sanitize_sample(routed[0] * dg),
            sanitize_sample(routed[1] * dg),
        ];
        let wet = if let Some(eq) = eq_opt.as_deref_mut() {
            let out = eq.process_frame(pre_eq);
            [sanitize_sample(out[0]), sanitize_sample(out[1])]
        } else {
            pre_eq
        };
        let g = node.enable_gain.next_sample();
        let w = node.wet_mix.next_sample();
        let out = crossfade_wet_dry(dry, wet, w, g);
        node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
    }
}

#[inline]
fn process_passthrough_node(node: &mut CompiledNode, scratch: &[StereoFrame], n: usize) {
    if !try_output_settled_node(node, scratch, n) {
        for i in 0..n {
            let dry = [
                sanitize_sample(scratch[i][0]),
                sanitize_sample(scratch[i][1]),
            ];
            let g = node.enable_gain.next_sample();
            let w = node.wet_mix.next_sample();
            let out = crossfade_wet_dry(dry, dry, w, g);
            node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
        }
        maybe_reset_settled_node_state(node);
    }
}

/// Fixed-size parameter identifier for zero-allocation live graph node updates (ADR 0037).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GraphNodeParamKey {
    GainDb,
    Pan,
    DelayMs,
    ThresholdDb,
    Ratio,
    AttackMs,
    ReleaseMs,
    MakeupDb,
    CeilingDb,
    LowGainDb,
    MidGainDb,
    HighGainDb,
    Strength,
    PitchSemitones,
    FormantShiftSt,
    StereoWidthPct,
    MixPct,
    BreathinessPct,
    SpectralTiltDb,
    VoiceTuningMode,
    LatencyMode,
    TargetF0Hz,
    BaselineF0Hz,
    AzimuthDeg,
    ElevationDeg,
    DistanceM,
    ReferenceYawDeg,
    BinauralMode,
    RoomSize,
    Damping,
    PreDelayMs,
    LowCutHz,
    StereoWidth,
    VoiceIsolationPreset,
    NsEnabled,
    NsStrength,
    AecEnabled,
    AecStrength,
    AecDelayMs,
    ResidualEchoSuppression,
    VoiceGateThresholdDb,
}

impl GraphNodeParamKey {
    /// Parses a TOML parameter key into a [`GraphNodeParamKey`].
    #[must_use]
    pub fn parse(key: &str) -> Option<Self> {
        match key {
            "gain_db" => Some(Self::GainDb),
            "pan" => Some(Self::Pan),
            "delay_ms" => Some(Self::DelayMs),
            "threshold_db" => Some(Self::ThresholdDb),
            "ratio" => Some(Self::Ratio),
            "attack_ms" => Some(Self::AttackMs),
            "release_ms" => Some(Self::ReleaseMs),
            "makeup_db" => Some(Self::MakeupDb),
            "ceiling_db" => Some(Self::CeilingDb),
            "low_gain_db" => Some(Self::LowGainDb),
            "mid_gain_db" => Some(Self::MidGainDb),
            "high_gain_db" => Some(Self::HighGainDb),
            "strength" => Some(Self::Strength),
            "pitch_semitones" => Some(Self::PitchSemitones),
            "formant_shift_st" => Some(Self::FormantShiftSt),
            "stereo_width_pct" => Some(Self::StereoWidthPct),
            "mix_pct" => Some(Self::MixPct),
            "breathiness_pct" => Some(Self::BreathinessPct),
            "spectral_tilt_db" => Some(Self::SpectralTiltDb),
            "voice_tuning_mode" => Some(Self::VoiceTuningMode),
            "latency_mode" => Some(Self::LatencyMode),
            "target_f0_hz" => Some(Self::TargetF0Hz),
            "baseline_f0_hz" => Some(Self::BaselineF0Hz),
            "azimuth_deg" => Some(Self::AzimuthDeg),
            "elevation_deg" => Some(Self::ElevationDeg),
            "distance_m" => Some(Self::DistanceM),
            "reference_yaw_deg" => Some(Self::ReferenceYawDeg),
            "binaural_mode" => Some(Self::BinauralMode),
            "room_size" => Some(Self::RoomSize),
            "damping" => Some(Self::Damping),
            "pre_delay_ms" => Some(Self::PreDelayMs),
            "low_cut_hz" => Some(Self::LowCutHz),
            "stereo_width" => Some(Self::StereoWidth),
            "preset" => Some(Self::VoiceIsolationPreset),
            "ns_enabled" => Some(Self::NsEnabled),
            "ns_strength" => Some(Self::NsStrength),
            "aec_enabled" => Some(Self::AecEnabled),
            "aec_strength" => Some(Self::AecStrength),
            "aec_delay_ms" => Some(Self::AecDelayMs),
            "residual_echo_suppression" => Some(Self::ResidualEchoSuppression),
            "voice_gate_threshold_db" => Some(Self::VoiceGateThresholdDb),
            _ => None,
        }
    }

    /// Returns the canonical TOML parameter key string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GainDb => "gain_db",
            Self::Pan => "pan",
            Self::DelayMs => "delay_ms",
            Self::ThresholdDb => "threshold_db",
            Self::Ratio => "ratio",
            Self::AttackMs => "attack_ms",
            Self::ReleaseMs => "release_ms",
            Self::MakeupDb => "makeup_db",
            Self::CeilingDb => "ceiling_db",
            Self::LowGainDb => "low_gain_db",
            Self::MidGainDb => "mid_gain_db",
            Self::HighGainDb => "high_gain_db",
            Self::Strength => "strength",
            Self::PitchSemitones => "pitch_semitones",
            Self::FormantShiftSt => "formant_shift_st",
            Self::StereoWidthPct => "stereo_width_pct",
            Self::MixPct => "mix_pct",
            Self::BreathinessPct => "breathiness_pct",
            Self::SpectralTiltDb => "spectral_tilt_db",
            Self::VoiceTuningMode => "voice_tuning_mode",
            Self::LatencyMode => "latency_mode",
            Self::TargetF0Hz => "target_f0_hz",
            Self::BaselineF0Hz => "baseline_f0_hz",
            Self::AzimuthDeg => "azimuth_deg",
            Self::ElevationDeg => "elevation_deg",
            Self::DistanceM => "distance_m",
            Self::ReferenceYawDeg => "reference_yaw_deg",
            Self::BinauralMode => "binaural_mode",
            Self::RoomSize => "room_size",
            Self::Damping => "damping",
            Self::PreDelayMs => "pre_delay_ms",
            Self::LowCutHz => "low_cut_hz",
            Self::StereoWidth => "stereo_width",
            Self::VoiceIsolationPreset => "preset",
            Self::NsEnabled => "ns_enabled",
            Self::NsStrength => "ns_strength",
            Self::AecEnabled => "aec_enabled",
            Self::AecStrength => "aec_strength",
            Self::AecDelayMs => "aec_delay_ms",
            Self::ResidualEchoSuppression => "residual_echo_suppression",
            Self::VoiceGateThresholdDb => "voice_gate_threshold_db",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BiquadKind {
    LowShelf,
    Peaking,
    HighShelf,
    LowPass,
    HighPass,
}

impl From<EqFilterType> for BiquadKind {
    fn from(ft: EqFilterType) -> Self {
        match ft {
            EqFilterType::LowShelf => Self::LowShelf,
            EqFilterType::Peaking => Self::Peaking,
            EqFilterType::HighShelf => Self::HighShelf,
            EqFilterType::LowPass => Self::LowPass,
            EqFilterType::HighPass => Self::HighPass,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BiquadState {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Default for BiquadState {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: [0.0, 0.0],
            z2: [0.0, 0.0],
        }
    }
}

impl BiquadState {
    pub(crate) fn reset_state(&mut self) {
        self.z1 = [0.0, 0.0];
        self.z2 = [0.0, 0.0];
    }

    #[inline]
    pub(crate) fn flush_denormals(&mut self, threshold: f32) {
        for slot in self.z1.iter_mut().chain(self.z2.iter_mut()) {
            if !slot.is_finite() || slot.abs() < threshold {
                *slot = 0.0;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn is_clean_state(&self, threshold: f32) -> bool {
        self.z1
            .iter()
            .chain(self.z2.iter())
            .all(|&x| x.is_finite() && (x == 0.0 || x.abs() >= threshold))
    }

    pub(crate) fn set_coefficients(
        &mut self,
        kind: BiquadKind,
        freq_hz: f32,
        q: f32,
        gain_db: f32,
        sr: f32,
    ) {
        let sr = if sr.is_finite() {
            sr.max(1.0)
        } else {
            48_000.0
        };
        let freq_clamped = if freq_hz.is_finite() {
            freq_hz.clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ)
        } else {
            1000.0
        };
        let f0 = freq_clamped.clamp(10.0, sr * 0.45);
        let q = if q.is_finite() {
            q.clamp(EQ_MIN_Q, EQ_MAX_Q)
        } else {
            1.0
        };
        let gain_db = if gain_db.is_finite() {
            gain_db.clamp(EQ_MIN_GAIN_DB, EQ_MAX_GAIN_DB)
        } else {
            0.0
        };
        let w0 = TAU * f0 / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let a = 10.0_f32.powf(gain_db / 40.0);

        let (b0, b1, b2, a0, a1, a2) = match kind {
            BiquadKind::Peaking => {
                let alpha = sin_w0 / (2.0 * q);
                (
                    1.0 + alpha * a,
                    -2.0 * cos_w0,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos_w0,
                    1.0 - alpha / a,
                )
            }
            BiquadKind::LowShelf => {
                let alpha = sin_w0 / std::f32::consts::SQRT_2;
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            BiquadKind::HighShelf => {
                let alpha = sin_w0 / std::f32::consts::SQRT_2;
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            BiquadKind::LowPass => {
                let alpha = sin_w0 / (2.0 * q);
                let one_minus_cos = 1.0 - cos_w0;
                (
                    one_minus_cos * 0.5,
                    one_minus_cos,
                    one_minus_cos * 0.5,
                    1.0 + alpha,
                    -2.0 * cos_w0,
                    1.0 - alpha,
                )
            }
            BiquadKind::HighPass => {
                let alpha = sin_w0 / (2.0 * q);
                let one_plus_cos = 1.0 + cos_w0;
                (
                    one_plus_cos * 0.5,
                    -one_plus_cos,
                    one_plus_cos * 0.5,
                    1.0 + alpha,
                    -2.0 * cos_w0,
                    1.0 - alpha,
                )
            }
        };

        let inv_a0 = if a0.abs() > 1e-12 { 1.0 / a0 } else { 1.0 };
        self.b0 = b0 * inv_a0;
        self.b1 = b1 * inv_a0;
        self.b2 = b2 * inv_a0;
        self.a1 = a1 * inv_a0;
        self.a2 = a2 * inv_a0;
    }

    #[inline]
    pub(crate) fn process_sample(&mut self, ch: usize, raw_x: f32) -> f32 {
        let x = sanitize_sample(raw_x);
        let y = self.b0 * x + self.z1[ch];
        if y.is_finite() {
            self.z1[ch] = sanitize_sample(self.b1 * x - self.a1 * y + self.z2[ch]);
            self.z2[ch] = sanitize_sample(self.b2 * x - self.a2 * y);
            y
        } else {
            self.z1[ch] = 0.0;
            self.z2[ch] = 0.0;
            0.0
        }
    }

    #[inline]
    pub(crate) fn process_frame(&mut self, frame: StereoFrame) -> StereoFrame {
        [
            self.process_sample(0, frame[0]),
            self.process_sample(1, frame[1]),
        ]
    }

    #[inline]
    fn magnitude_sq(&self, w: f32) -> f32 {
        let cos1 = w.cos();
        let sin1 = w.sin();
        let cos2 = (2.0 * w).cos();
        let sin2 = (2.0 * w).sin();
        let num_re = self.b0 + self.b1 * cos1 + self.b2 * cos2;
        let num_im = -self.b1 * sin1 - self.b2 * sin2;
        let den_re = 1.0 + self.a1 * cos1 + self.a2 * cos2;
        let den_im = -self.a1 * sin1 - self.a2 * sin2;
        let num_sq = num_re * num_re + num_im * num_im;
        let den_sq = (den_re * den_re + den_im * den_im).max(1e-12);
        (num_sq / den_sq).max(1e-12)
    }
}

/// Fixed-size, `Copy` snapshot of [`ParametricEqConfig`] for lock-free audio-thread updates (ADR 0040).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParametricEqSnapshot {
    pub bypass: bool,
    pub band_count: u8,
    pub bands: [EqBandConfig; MAX_EQ_BANDS],
}

impl Default for ParametricEqSnapshot {
    fn default() -> Self {
        Self {
            bypass: false,
            band_count: 0,
            bands: [EqBandConfig::default(); MAX_EQ_BANDS],
        }
    }
}

impl ParametricEqSnapshot {
    /// Converts a [`ParametricEqConfig`] into a clamped, fixed-size snapshot.
    #[must_use]
    pub fn from_config(config: &ParametricEqConfig) -> Self {
        let mut snap = Self {
            bypass: config.bypass,
            band_count: config.bands.len().min(MAX_EQ_BANDS) as u8,
            bands: [EqBandConfig::default(); MAX_EQ_BANDS],
        };
        for (dst, src) in snap
            .bands
            .iter_mut()
            .zip(config.bands.iter().take(MAX_EQ_BANDS))
        {
            *dst = src.clamped();
        }
        snap
    }

    /// Converts this snapshot back into a [`ParametricEqConfig`].
    #[must_use]
    pub fn to_config(self) -> ParametricEqConfig {
        let count = usize::from(self.band_count).min(MAX_EQ_BANDS);
        ParametricEqConfig {
            bypass: self.bypass,
            bands: self.bands[..count].to_vec(),
        }
    }
}

/// Maximum biquad cascade stages per EQ band (12 / 24 / 48 dB/oct -> 1 / 2 / 4 stages) (ADR 0057).
pub const MAX_EQ_SLOPE_STAGES: usize = 4;

const BUTTERWORTH_2_QS: [f32; 1] = [std::f32::consts::FRAC_1_SQRT_2];
const BUTTERWORTH_4_QS: [f32; 2] = [0.541_196_1, 1.306_563];
const BUTTERWORTH_8_QS: [f32; 4] = [0.509_795_6, 0.601_344_9, 0.899_976_2, 2.562_915_4];

fn configure_eq_band_stages(
    band: EqBandConfig,
    sr: f32,
    stages: &mut [BiquadState; MAX_EQ_SLOPE_STAGES],
) -> usize {
    let b = band.clamped();
    let kind = BiquadKind::from(b.filter_type);
    if matches!(
        b.filter_type,
        EqFilterType::LowPass | EqFilterType::HighPass
    ) {
        let base_qs: &[f32] = match b.slope_db_oct {
            48 => &BUTTERWORTH_8_QS,
            24 => &BUTTERWORTH_4_QS,
            _ => &BUTTERWORTH_2_QS,
        };
        let stage_count = base_qs.len();
        let q_scale = b.q / std::f32::consts::FRAC_1_SQRT_2;
        for (idx, &base_q) in base_qs.iter().enumerate() {
            let stage_q = if idx + 1 == stage_count {
                (base_q * q_scale).clamp(EQ_MIN_Q, EQ_MAX_Q)
            } else {
                base_q
            };
            stages[idx].set_coefficients(kind, b.freq_hz, stage_q, b.gain_db, sr);
        }
        for stage in stages.iter_mut().skip(stage_count) {
            *stage = BiquadState::default();
        }
        stage_count
    } else {
        stages[0].set_coefficients(kind, b.freq_hz, b.q, b.gain_db, sr);
        for stage in stages.iter_mut().skip(1) {
            *stage = BiquadState::default();
        }
        1
    }
}

/// Zero-allocation stereo parametric EQ processor with up to [`MAX_EQ_BANDS`] bands
/// and up to [`MAX_EQ_SLOPE_STAGES`] biquad cascade stages per band (ADR 0040, ADR 0057).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParametricEqProcessor {
    bypass: bool,
    band_count: usize,
    stages: [[BiquadState; MAX_EQ_SLOPE_STAGES]; MAX_EQ_BANDS],
    stage_counts: [u8; MAX_EQ_BANDS],
    band_enabled: [bool; MAX_EQ_BANDS],
}

impl Default for ParametricEqProcessor {
    fn default() -> Self {
        Self {
            bypass: false,
            band_count: 0,
            stages: [[BiquadState::default(); MAX_EQ_SLOPE_STAGES]; MAX_EQ_BANDS],
            stage_counts: [0; MAX_EQ_BANDS],
            band_enabled: [false; MAX_EQ_BANDS],
        }
    }
}

impl ParametricEqProcessor {
    /// Creates a preallocated processor from [`ParametricEqConfig`].
    #[must_use]
    pub fn new(config: &ParametricEqConfig, sample_rate_hz: u32) -> Self {
        let mut proc = Self::default();
        proc.update_from_config(config, sample_rate_hz);
        proc
    }

    /// Updates coefficients in place from [`ParametricEqConfig`] with zero heap allocation.
    pub fn update_from_config(&mut self, config: &ParametricEqConfig, sample_rate_hz: u32) {
        let snap = ParametricEqSnapshot::from_config(config);
        self.update_from_snapshot(&snap, sample_rate_hz);
    }

    /// Updates coefficients in place from [`ParametricEqSnapshot`] with zero heap allocation.
    pub fn update_from_snapshot(&mut self, snap: &ParametricEqSnapshot, sample_rate_hz: u32) {
        let sr = sample_rate_hz.max(1) as f32;
        self.bypass = snap.bypass;
        self.band_count = (snap.band_count as usize).min(MAX_EQ_BANDS);
        for i in 0..MAX_EQ_BANDS {
            if i < self.band_count {
                let band = snap.bands[i].clamped();
                self.band_enabled[i] = band.enabled;
                self.stage_counts[i] =
                    configure_eq_band_stages(band, sr, &mut self.stages[i]) as u8;
            } else {
                self.band_enabled[i] = false;
                self.stage_counts[i] = 0;
                self.stages[i] = [BiquadState::default(); MAX_EQ_SLOPE_STAGES];
            }
        }
    }

    /// Processes a single stereo frame in place without allocating.
    #[inline]
    pub fn process_frame(&mut self, frame: StereoFrame) -> StereoFrame {
        let mut out = [sanitize_sample(frame[0]), sanitize_sample(frame[1])];
        if self.bypass || self.band_count == 0 {
            return out;
        }
        let count = self.band_count.min(MAX_EQ_BANDS);
        for i in 0..count {
            if self.band_enabled[i] {
                let stage_count = (self.stage_counts[i] as usize).min(MAX_EQ_SLOPE_STAGES);
                for stage in self.stages[i].iter_mut().take(stage_count) {
                    out = stage.process_frame(out);
                }
            }
        }
        [sanitize_sample(out[0]), sanitize_sample(out[1])]
    }

    /// Processes a block of stereo frames in place without allocating.
    #[inline]
    pub fn process_block(&mut self, frames: &mut [StereoFrame]) {
        profile_scope!(SPAN_DSP_PARAMETRIC_EQ);
        if self.bypass || self.band_count == 0 {
            for frame in frames.iter_mut() {
                frame[0] = sanitize_sample(frame[0]);
                frame[1] = sanitize_sample(frame[1]);
            }
            return;
        }
        for frame in frames.iter_mut() {
            *frame = self.process_frame(*frame);
        }
    }
}

/// Computes the combined magnitude response `H(f)` in dB for an EQ band slice (ADR 0040, ADR 0057).
#[must_use]
pub fn eq_magnitude_db(
    bands: &[EqBandConfig],
    bypass: bool,
    freq_hz: f32,
    sample_rate_hz: f32,
) -> f32 {
    if bypass || bands.is_empty() {
        return 0.0;
    }
    let sr = if sample_rate_hz.is_finite() {
        sample_rate_hz.max(1.0)
    } else {
        48_000.0
    };
    let f = if freq_hz.is_finite() {
        freq_hz.clamp(EQ_MIN_FREQ_HZ, (sr * 0.49).min(EQ_MAX_FREQ_HZ))
    } else {
        1000.0
    };
    let w = TAU * f / sr;
    let mut total_mag_sq = 1.0_f32;
    let mut stages = [BiquadState::default(); MAX_EQ_SLOPE_STAGES];
    for band in bands.iter().take(MAX_EQ_BANDS) {
        if !band.enabled {
            continue;
        }
        let stage_count = configure_eq_band_stages(*band, sr, &mut stages);
        for stage in stages.iter().take(stage_count) {
            total_mag_sq *= stage.magnitude_sq(w);
        }
    }
    let db = 10.0 * total_mag_sq.max(1e-12).log10();
    if db.is_finite() { db } else { 0.0 }
}

/// Fixed-size, zero-allocation time-domain adaptive noise suppressor state (ADR 0040).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseSuppressorState {
    pub strength: f32,
    pub threshold_db: f32,
    signal_env: f32,
    noise_floor: f32,
    gain: f32,
    env_attack_coeff: f32,
    env_release_coeff: f32,
    floor_up_coeff: f32,
    floor_down_coeff: f32,
    gain_attack_coeff: f32,
    gain_release_coeff: f32,
}

impl NoiseSuppressorState {
    /// Creates a new [`NoiseSuppressorState`] with clamped parameters and precomputed coefficients.
    #[must_use]
    pub fn new(strength: f32, threshold_db: f32, sample_rate_hz: u32) -> Self {
        let strength = if strength.is_finite() {
            strength.clamp(0.0, 1.0)
        } else {
            0.7
        };
        let threshold_db = if threshold_db.is_finite() {
            threshold_db.clamp(-90.0, 0.0)
        } else {
            -35.0
        };
        let thresh_lin = 10.0_f32.powf(threshold_db / 20.0);
        Self {
            strength,
            threshold_db,
            signal_env: 0.0,
            noise_floor: thresh_lin * 0.25,
            gain: 1.0,
            env_attack_coeff: time_coeff_ms(3.0, sample_rate_hz),
            env_release_coeff: time_coeff_ms(40.0, sample_rate_hz),
            floor_up_coeff: time_coeff_ms(400.0, sample_rate_hz),
            floor_down_coeff: time_coeff_ms(30.0, sample_rate_hz),
            gain_attack_coeff: time_coeff_ms(3.0, sample_rate_hz),
            gain_release_coeff: time_coeff_ms(35.0, sample_rate_hz),
        }
    }

    /// Resets internal envelope and noise floor state without changing parameters.
    pub fn reset_state(&mut self) {
        self.signal_env = 0.0;
        let thresh_lin = 10.0_f32.powf(self.threshold_db.clamp(-90.0, 0.0) / 20.0);
        self.noise_floor = thresh_lin * 0.25;
        self.gain = 1.0;
    }

    /// Processes a single stereo frame with zero heap allocations.
    #[inline]
    pub fn process_frame(&mut self, frame: StereoFrame) -> StereoFrame {
        let l = sanitize_sample(frame[0]);
        let r = sanitize_sample(frame[1]);
        if !self.signal_env.is_finite() || !self.noise_floor.is_finite() || !self.gain.is_finite() {
            self.signal_env = 0.0;
            self.noise_floor = 10.0_f32.powf(self.threshold_db / 20.0) * 0.25;
            self.gain = 1.0;
        }
        let level = (0.5 * (l * l + r * r)).sqrt();
        let env_coeff = if level > self.signal_env {
            self.env_attack_coeff
        } else {
            self.env_release_coeff
        };
        self.signal_env = env_coeff * self.signal_env + (1.0 - env_coeff) * level;

        let thresh_lin = 10.0_f32.powf(self.threshold_db.clamp(-90.0, 0.0) / 20.0);
        let floor_coeff = if self.signal_env < self.noise_floor {
            self.floor_down_coeff
        } else {
            self.floor_up_coeff
        };
        self.noise_floor = (floor_coeff * self.noise_floor + (1.0 - floor_coeff) * self.signal_env)
            .min(thresh_lin);

        let eff_thresh = self.noise_floor.max(thresh_lin * 0.5).min(thresh_lin);
        let upper_thresh = (eff_thresh * 2.5).max(eff_thresh + 1e-6);
        let min_gain = 1.0 - self.strength.clamp(0.0, 1.0) * 0.95;
        let target_gain = if self.signal_env <= eff_thresh {
            min_gain
        } else if self.signal_env >= upper_thresh {
            1.0
        } else {
            let t = (self.signal_env - eff_thresh) / (upper_thresh - eff_thresh);
            min_gain + (1.0 - min_gain) * t
        };

        let g_coeff = if target_gain > self.gain {
            self.gain_attack_coeff
        } else {
            self.gain_release_coeff
        };
        self.gain = (g_coeff * self.gain + (1.0 - g_coeff) * target_gain).clamp(0.0, 1.0);
        [
            sanitize_sample(l * self.gain),
            sanitize_sample(r * self.gain),
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DspNodeParams {
    // Compressor
    comp_threshold_db: f32,
    comp_ratio: f32,
    comp_attack_ms: f32,
    comp_release_ms: f32,
    comp_makeup_db: f32,
    comp_envelope: f32,
    // Limiter
    limiter_ceiling_db: f32,
    limiter_release_ms: f32,
    limiter_envelope: f32,
    // NoiseGate
    gate_threshold_db: f32,
    gate_attack_ms: f32,
    gate_release_ms: f32,
    gate_envelope: f32,
    // Equalizer (3-band biquad)
    eq_low_gain_db: f32,
    eq_mid_gain_db: f32,
    eq_high_gain_db: f32,
    eq_bands: [BiquadState; 3],
    // NoiseSuppressor
    noise_suppressor: NoiseSuppressorState,
}

impl DspNodeParams {
    fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self {
        let get = |key: &str, default: f32| -> f32 {
            params.get(key).and_then(param_f32).unwrap_or(default)
        };
        let mut dsp = Self {
            comp_threshold_db: get("threshold_db", -18.0).clamp(-60.0, 0.0),
            comp_ratio: get("ratio", 4.0).clamp(1.0, 20.0),
            comp_attack_ms: get("attack_ms", 10.0).clamp(0.1, 200.0),
            comp_release_ms: get("release_ms", 100.0).clamp(5.0, 1000.0),
            comp_makeup_db: get("makeup_db", 0.0).clamp(-12.0, 24.0),
            comp_envelope: 0.0,
            limiter_ceiling_db: get("ceiling_db", -1.0).clamp(-24.0, 0.0),
            limiter_release_ms: get("release_ms", 50.0).clamp(5.0, 500.0),
            limiter_envelope: 0.0,
            gate_threshold_db: get("threshold_db", -40.0).clamp(-90.0, 0.0),
            gate_attack_ms: get("attack_ms", 2.0).clamp(0.1, 100.0),
            gate_release_ms: get("release_ms", 100.0).clamp(5.0, 1000.0),
            gate_envelope: 0.0,
            eq_low_gain_db: get("low_gain_db", 0.0).clamp(-18.0, 18.0),
            eq_mid_gain_db: get("mid_gain_db", 0.0).clamp(-18.0, 18.0),
            eq_high_gain_db: get("high_gain_db", 0.0).clamp(-18.0, 18.0),
            eq_bands: [BiquadState::default(); 3],
            noise_suppressor: NoiseSuppressorState::new(
                get("strength", 0.7),
                get("threshold_db", -35.0),
                sample_rate_hz,
            ),
        };
        dsp.update_eq_coefficients(sample_rate_hz);
        dsp
    }

    fn update_eq_coefficients(&mut self, sample_rate_hz: u32) {
        let sr = sample_rate_hz as f32;
        self.eq_bands[0].set_coefficients(
            BiquadKind::LowShelf,
            100.0,
            0.707,
            self.eq_low_gain_db,
            sr,
        );
        self.eq_bands[1].set_coefficients(
            BiquadKind::Peaking,
            1000.0,
            1.0,
            self.eq_mid_gain_db,
            sr,
        );
        self.eq_bands[2].set_coefficients(
            BiquadKind::HighShelf,
            8000.0,
            0.707,
            self.eq_high_gain_db,
            sr,
        );
    }
}

#[inline]
fn time_coeff_ms(ms: f32, sample_rate_hz: u32) -> f32 {
    let samples = (ms.max(0.01) * 0.001 * sample_rate_hz.max(1) as f32).max(1.0);
    (-1.0 / samples).exp()
}

/// Maximum number of sidechain ducking rules supported in real-time processing.
pub const MAX_DUCKING_RULES: usize = 64;

/// Target index for a compiled sidechain ducking rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompiledDuckingTarget {
    Input(usize),
    OutputBus(usize),
}

/// Precomputed, zero-allocation runtime state for one sidechain ducking rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompiledDuckingRule {
    pub trigger_input_index: usize,
    pub target_kind: CompiledDuckingTarget,
    pub enabled: bool,
    pub threshold_linear: f32,
    pub min_gain_linear: f32,
    pub ratio: f32,
    pub attack_coeff: f32,
    pub release_coeff: f32,
    pub hold_samples: u32,
    pub envelope: f32,
    pub hold_remaining: u32,
    pub current_gain: f32,
    pub enable_gain: SmoothedParam,
    pub gain_smoother: SmoothedParam,
    pub ramp_samples: usize,
}

impl CompiledDuckingRule {
    /// Precomputes runtime coefficients from a validated [`SidechainDuckingConfig`].
    #[must_use]
    pub fn from_config(
        cfg: &SidechainDuckingConfig,
        trigger_input_index: usize,
        target_kind: CompiledDuckingTarget,
        sample_rate_hz: u32,
    ) -> Self {
        let sr = sample_rate_hz.max(1);
        let hold_samples = ((cfg.hold_ms.max(0.0) * 0.001) * sr as f32)
            .round()
            .max(0.0) as u32;
        let ramp_samples = smoothing_samples_for_rate(sr);
        Self {
            trigger_input_index,
            target_kind,
            enabled: cfg.enabled,
            threshold_linear: db_to_linear(cfg.threshold_db),
            min_gain_linear: db_to_linear(cfg.range_db.clamp(-60.0, 0.0)),
            ratio: cfg.ratio.clamp(1.0, 20.0),
            attack_coeff: time_coeff_ms(cfg.attack_ms, sr),
            release_coeff: time_coeff_ms(cfg.release_ms, sr),
            hold_samples,
            envelope: 0.0,
            hold_remaining: 0,
            current_gain: 1.0,
            enable_gain: SmoothedParam::new(if cfg.enabled { 1.0 } else { 0.0 }),
            gain_smoother: SmoothedParam::new(1.0),
            ramp_samples,
        }
    }

    /// Updates `enabled` in place and ramps `enable_gain` smoothly over `ramp_samples`.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.enable_gain
            .set_target(if enabled { 1.0 } else { 0.0 }, self.ramp_samples);
    }

    /// Updates rule parameters from `updated` while preserving live envelope and smoother state.
    pub fn update_live_from(&mut self, updated: &CompiledDuckingRule) {
        let prev_enabled = self.enabled;
        self.trigger_input_index = updated.trigger_input_index;
        self.target_kind = updated.target_kind;
        self.threshold_linear = updated.threshold_linear;
        self.min_gain_linear = updated.min_gain_linear;
        self.ratio = updated.ratio;
        self.attack_coeff = updated.attack_coeff;
        self.release_coeff = updated.release_coeff;
        self.hold_samples = updated.hold_samples;
        self.ramp_samples = updated.ramp_samples;
        if updated.enabled != prev_enabled {
            self.set_enabled(updated.enabled);
        }
    }

    /// Advances the envelope follower and returns the smoothed linear gain in `[min_gain_linear, 1.0]`.
    pub fn process_sample(&mut self, trigger: StereoFrame) -> f32 {
        if !self.enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0 {
            self.current_gain = 1.0;
            self.envelope = 0.0;
            self.hold_remaining = 0;
            return 1.0;
        }
        let l = sanitize_sample(trigger[0]);
        let r = sanitize_sample(trigger[1]);
        let level = l.abs().max(r.abs());

        if level > self.threshold_linear {
            self.hold_remaining = self.hold_samples;
            let env_coeff = if level > self.envelope {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.envelope = env_coeff * self.envelope + (1.0 - env_coeff) * level;
            let target_gain = self.target_gain_for_envelope();
            let gain_coeff = if target_gain < self.current_gain {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.current_gain = gain_coeff * self.current_gain + (1.0 - gain_coeff) * target_gain;
        } else if self.hold_remaining > 0 {
            self.hold_remaining -= 1;
            // Maintain current attenuation during hold; only duck deeper if envelope still demands it.
            let target_gain = self.target_gain_for_envelope();
            if target_gain < self.current_gain {
                self.current_gain =
                    self.attack_coeff * self.current_gain + (1.0 - self.attack_coeff) * target_gain;
            }
        } else {
            self.envelope = self.release_coeff * self.envelope + (1.0 - self.release_coeff) * level;
            let target_gain = self.target_gain_for_envelope();
            let gain_coeff = if target_gain < self.current_gain {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.current_gain = gain_coeff * self.current_gain + (1.0 - gain_coeff) * target_gain;
        }

        self.current_gain = sanitize_sample(self.current_gain).clamp(self.min_gain_linear, 1.0);
        let duck_gain = self.current_gain;
        let enable_g = self.enable_gain.next_sample().clamp(0.0, 1.0);
        if !self.enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0 {
            self.envelope = 0.0;
            self.hold_remaining = 0;
            self.current_gain = 1.0;
        }
        1.0 + (duck_gain - 1.0) * enable_g
    }

    #[inline]
    fn target_gain_for_envelope(&self) -> f32 {
        if self.envelope > self.threshold_linear
            && self.threshold_linear > 1e-12
            && self.ratio > 1.0
        {
            let over_ratio = (self.envelope / self.threshold_linear).max(1.0);
            let slope = 1.0 - 1.0 / self.ratio;
            over_ratio.powf(-slope).clamp(self.min_gain_linear, 1.0)
        } else {
            1.0
        }
    }
}

/// Compiles all ducking rules from a normalized [`VoxidConfig`].
#[must_use]
pub fn compile_ducking_rules(norm: &VoxidConfig) -> Vec<CompiledDuckingRule> {
    let input_dev_map: BTreeMap<&str, usize> = norm
        .inputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), i))
        .collect();
    let output_dev_map: BTreeMap<&str, usize> = norm
        .outputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), i))
        .collect();
    let sample_rate_hz = norm.audio.sample_rate.max(1);

    norm.ducking
        .iter()
        .take(MAX_DUCKING_RULES)
        .filter_map(|rule| {
            let trigger_idx = *input_dev_map.get(rule.trigger_source_id.as_str())?;
            let target_kind = match &rule.target_id {
                DuckingTarget::Input(id) => {
                    CompiledDuckingTarget::Input(*input_dev_map.get(id.as_str())?)
                }
                DuckingTarget::OutputBus(id) => {
                    CompiledDuckingTarget::OutputBus(*output_dev_map.get(id.as_str())?)
                }
            };
            Some(CompiledDuckingRule::from_config(
                rule,
                trigger_idx,
                target_kind,
                sample_rate_hz,
            ))
        })
        .collect()
}

/// Computes per-sample ducking gain multipliers for inputs and output buses with zero allocations.
pub(crate) fn compute_ducking_gains(
    rules: &mut [CompiledDuckingRule],
    inputs: &[&[StereoFrame]],
    input_gains: &mut [Vec<f32>],
    output_gains: &mut [Vec<f32>],
    frames: usize,
) {
    profile_scope!(SPAN_DSP_DUCKING);
    for g in input_gains.iter_mut() {
        let len = frames.min(g.len());
        g[..len].fill(1.0);
    }
    for g in output_gains.iter_mut() {
        let len = frames.min(g.len());
        g[..len].fill(1.0);
    }
    for rule in rules.iter_mut() {
        if !rule.enabled && rule.enable_gain.is_settled() && rule.enable_gain.current <= 0.0 {
            rule.envelope = 0.0;
            rule.hold_remaining = 0;
            rule.current_gain = 1.0;
            continue;
        }
        let trig_buf = inputs.get(rule.trigger_input_index).copied().unwrap_or(&[]);
        let target_buf = match rule.target_kind {
            CompiledDuckingTarget::Input(idx) => input_gains.get_mut(idx),
            CompiledDuckingTarget::OutputBus(idx) => output_gains.get_mut(idx),
        };
        let Some(tg) = target_buf else {
            continue;
        };
        let len = frames.min(tg.len());
        for (f, dst) in tg[..len].iter_mut().enumerate() {
            let trig_frame = trig_buf.get(f).copied().unwrap_or([0.0, 0.0]);
            *dst *= rule.process_sample(trig_frame);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignalSource {
    Node(usize),
    Group(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompiledStep {
    Node(usize),
    Group(usize),
}

#[derive(Debug, Clone, PartialEq)]
struct CompiledNode {
    id: String,
    kind: GraphNodeKind,
    enabled: bool,
    bypass: bool,
    device_index: Option<usize>,
    channel_mode: InputChannelMode,
    input_sources: Vec<SignalSource>,
    ref_sources: Vec<SignalSource>,
    output_buffer: Vec<StereoFrame>,
    gain_db: f32,
    pan: f32,
    delay_samples: usize,
    delay_ring: Vec<StereoFrame>,
    delay_write_pos: usize,
    dsp: DspNodeParams,
    voice_conversion: Option<VoiceConversionProcessor>,
    binaural: Option<Box<BinauralPannerProcessor>>,
    reverb: Option<Box<ReverbProcessor>>,
    voice_isolation: Option<Box<VoiceIsolationProcessor>>,
    group_index: Option<usize>,
    group_kind: Option<NodeGroupKind>,
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    ramp_samples: usize,
    needs_state_reset: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct CompiledNodeGroup {
    kind: NodeGroupKind,
    enabled: bool,
    bypass: bool,
    input_sources: Vec<SignalSource>,
    member_indices: Vec<usize>,
    output_buffer: Vec<StereoFrame>,
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    ramp_samples: usize,
    needs_state_reset: bool,
}

/// Preallocated, topologically sorted audio graph executed on the audio thread
/// with zero heap allocations, zero deallocations, and zero locks.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledAudioGraph {
    sample_rate_hz: u32,
    max_block_frames: usize,
    nodes: Vec<CompiledNode>,
    node_groups: Vec<CompiledNodeGroup>,
    steps: Vec<CompiledStep>,
    scratch: Vec<StereoFrame>,
    ref_scratch: Vec<StereoFrame>,
    ducking_rules: Vec<CompiledDuckingRule>,
    input_duck_gains: Vec<Vec<f32>>,
    output_duck_gains: Vec<Vec<f32>>,
    input_eqs: Vec<ParametricEqProcessor>,
    output_eqs: Vec<ParametricEqProcessor>,
    master_eqs: Vec<ParametricEqProcessor>,
}

impl CompiledAudioGraph {
    /// Returns the compiled ducking rules slice.
    #[must_use]
    pub fn ducking_rules(&self) -> &[CompiledDuckingRule] {
        &self.ducking_rules
    }

    /// Updates `enabled` on compiled ducking rule `index` without allocating.
    pub fn set_ducking_rule_enabled(&mut self, index: usize, enabled: bool) {
        if let Some(rule) = self.ducking_rules.get_mut(index) {
            rule.set_enabled(enabled);
        }
    }

    /// Updates compiled ducking rule `index` in place while preserving live state, or appends if at end.
    pub fn update_ducking_rule(&mut self, index: usize, rule: CompiledDuckingRule) {
        if let Some(existing) = self.ducking_rules.get_mut(index) {
            existing.update_live_from(&rule);
        } else if index == self.ducking_rules.len()
            && self.ducking_rules.len() < self.ducking_rules.capacity()
        {
            self.ducking_rules.push(rule);
        }
    }

    /// Compiles a validated [`VoxidConfig`] into a preallocated [`CompiledAudioGraph`].
    pub fn compile(
        config: &VoxidConfig,
        max_block_frames: usize,
    ) -> Result<Box<Self>, EngineError> {
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = config.normalized();
        let graph_cfg = norm
            .graph
            .clone()
            .unwrap_or_else(|| AudioGraphConfig::from_legacy_sends(&norm));

        let sorted_ids = graph_cfg
            .validate_and_sort(&norm.inputs, &norm.outputs)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let sorted_node_ids = graph_cfg
            .sorted_node_ids(&norm.inputs, &norm.outputs)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let max_block_frames = max_block_frames.clamp(
            crate::config::MIN_BUFFER_FRAMES as usize,
            crate::config::MAX_BUFFER_FRAMES as usize,
        );
        let alloc_frames = crate::config::MAX_BUFFER_FRAMES as usize;
        let sample_rate_hz = norm.audio.sample_rate.max(1);
        let max_delay_samples = ((500.0_f32 * sample_rate_hz as f32) / 1000.0).round() as usize;

        let input_dev_map: BTreeMap<&str, usize> = norm
            .inputs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.id.as_str(), i))
            .collect();
        let output_dev_map: BTreeMap<&str, usize> = norm
            .outputs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.id.as_str(), i))
            .collect();

        let node_cfg_map: BTreeMap<&str, _> =
            graph_cfg.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let group_cfg_map: BTreeMap<&str, _> = graph_cfg
            .node_groups
            .iter()
            .map(|g| (g.id.as_str(), g))
            .collect();

        let mut nodes = Vec::with_capacity(graph_cfg.nodes.len());
        let mut node_index_by_id: BTreeMap<&str, usize> = BTreeMap::new();
        for id in &sorted_node_ids {
            let Some(&cfg) = node_cfg_map.get(id.as_str()) else {
                continue;
            };
            let device_index = match cfg.kind {
                GraphNodeKind::Input => cfg
                    .device_id
                    .as_deref()
                    .and_then(|d| input_dev_map.get(d).copied()),
                GraphNodeKind::Output => cfg
                    .device_id
                    .as_deref()
                    .and_then(|d| output_dev_map.get(d).copied()),
                _ => None,
            };

            let gain_db = cfg.params.get("gain_db").and_then(param_f32).unwrap_or(0.0);
            let pan = cfg
                .params
                .get("pan")
                .and_then(param_f32)
                .unwrap_or(0.0)
                .clamp(-1.0, 1.0);
            let delay_ms = cfg
                .params
                .get("delay_ms")
                .and_then(param_f32)
                .unwrap_or(0.0)
                .clamp(0.0, 500.0);
            let delay_samples = ((delay_ms * sample_rate_hz as f32) / 1000.0)
                .round()
                .clamp(0.0, max_delay_samples as f32) as usize;
            let delay_ring = if cfg.kind == GraphNodeKind::Delay {
                vec![[0.0, 0.0]; max_delay_samples + 1]
            } else {
                Vec::new()
            };

            let dsp = DspNodeParams::from_params(&cfg.params, sample_rate_hz);
            let mut voice_conversion = match cfg.kind {
                GraphNodeKind::VoiceConversion => Some(VoiceConversionProcessor::from_params(
                    &cfg.params,
                    sample_rate_hz,
                )),
                GraphNodeKind::VoiceProfile => Some(voice_conversion_from_voice_profile_params(
                    &cfg.params,
                    sample_rate_hz,
                )),
                _ => None,
            };
            if let Some(ref mut vc) = voice_conversion {
                vc.sync_enable_bypass_state(cfg.enabled, cfg.bypass);
            }
            let mut binaural = if cfg.kind == GraphNodeKind::BinauralPanner {
                let mut bin = BinauralPannerProcessor::from_params(&cfg.params, sample_rate_hz);
                bin.sync_enable_bypass_state(cfg.enabled, cfg.bypass);
                Some(Box::new(bin))
            } else {
                None
            };
            let _ = &mut binaural;
            let reverb = if cfg.kind == GraphNodeKind::Reverb {
                let mut rev = ReverbProcessor::from_params(&cfg.params, sample_rate_hz);
                rev.sync_enable_bypass_state(cfg.enabled, cfg.bypass);
                Some(Box::new(rev))
            } else {
                None
            };
            let voice_isolation = if cfg.kind == GraphNodeKind::VoiceIsolation {
                let mut vi = VoiceIsolationProcessor::from_params(&cfg.params, sample_rate_hz);
                vi.sync_enable_bypass_state(cfg.enabled, cfg.bypass);
                Some(Box::new(vi))
            } else {
                None
            };

            let channel_mode = if cfg.kind == GraphNodeKind::Input {
                device_index
                    .and_then(|di| norm.inputs.get(di))
                    .map_or(InputChannelMode::Stereo, |d| d.channel_mode)
            } else {
                InputChannelMode::Stereo
            };

            let ramp_samples = smoothing_samples_for_rate(sample_rate_hz);
            let n_idx = nodes.len();
            node_index_by_id.insert(cfg.id.as_str(), n_idx);
            nodes.push(CompiledNode {
                id: cfg.id.clone(),
                kind: cfg.kind,
                enabled: cfg.enabled,
                bypass: cfg.bypass,
                device_index,
                channel_mode,
                input_sources: Vec::new(),
                ref_sources: Vec::new(),
                output_buffer: vec![[0.0, 0.0]; alloc_frames],
                gain_db,
                pan,
                delay_samples,
                delay_ring,
                delay_write_pos: 0,
                dsp,
                voice_conversion,
                binaural,
                reverb,
                voice_isolation,
                group_index: None,
                group_kind: None,
                enable_gain: SmoothedParam::new(if cfg.enabled { 1.0 } else { 0.0 }),
                wet_mix: SmoothedParam::new(if cfg.bypass { 0.0 } else { 1.0 }),
                ramp_samples,
                needs_state_reset: false,
            });
        }

        let mut node_groups = Vec::with_capacity(graph_cfg.node_groups.len());
        let mut group_index_by_id: BTreeMap<&str, usize> = BTreeMap::new();
        for (g_idx, group_cfg) in graph_cfg.node_groups.iter().enumerate() {
            let group_kind = classify_node_group(group_cfg, &node_cfg_map)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            let member_indices: Vec<usize> = group_cfg
                .node_ids
                .iter()
                .filter_map(|nid| node_index_by_id.get(nid.as_str()).copied())
                .collect();
            for &m_idx in &member_indices {
                nodes[m_idx].group_index = Some(g_idx);
                nodes[m_idx].group_kind = Some(group_kind);
                if group_kind == NodeGroupKind::Series {
                    let eff_bypass = !nodes[m_idx].enabled || nodes[m_idx].bypass;
                    nodes[m_idx].enable_gain = SmoothedParam::new(1.0);
                    nodes[m_idx].wet_mix = SmoothedParam::new(if eff_bypass { 0.0 } else { 1.0 });
                    if let Some(ref mut vc) = nodes[m_idx].voice_conversion {
                        vc.sync_enable_bypass_state(true, eff_bypass);
                    }
                    if let Some(ref mut bin) = nodes[m_idx].binaural {
                        bin.sync_enable_bypass_state(true, eff_bypass);
                    }
                    if let Some(ref mut rev) = nodes[m_idx].reverb {
                        rev.sync_enable_bypass_state(true, eff_bypass);
                    }
                    if let Some(ref mut vi) = nodes[m_idx].voice_isolation {
                        vi.sync_enable_bypass_state(true, eff_bypass);
                    }
                }
            }
            group_index_by_id.insert(group_cfg.id.as_str(), g_idx);
            let group_ramp_samples = smoothing_samples_for_rate(sample_rate_hz);
            let is_endpoint_group = matches!(
                group_kind,
                NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint
            );
            node_groups.push(CompiledNodeGroup {
                kind: group_kind,
                enabled: group_cfg.enabled,
                bypass: group_cfg.bypass,
                input_sources: Vec::new(),
                member_indices,
                output_buffer: vec![[0.0, 0.0]; alloc_frames],
                enable_gain: SmoothedParam::new(if is_endpoint_group && !group_cfg.enabled {
                    0.0
                } else {
                    1.0
                }),
                wet_mix: SmoothedParam::new(
                    if is_endpoint_group || (group_cfg.enabled && !group_cfg.bypass) {
                        1.0
                    } else {
                        0.0
                    },
                ),
                ramp_samples: group_ramp_samples,
                needs_state_reset: false,
            });
        }

        for edge in graph_cfg.edges.iter().filter(|e| e.enabled) {
            let from_src = if let Some(&n_idx) = node_index_by_id.get(edge.from.node_id.as_str()) {
                SignalSource::Node(n_idx)
            } else if let Some(&g_idx) = group_index_by_id.get(edge.from.node_id.as_str()) {
                SignalSource::Group(g_idx)
            } else {
                continue;
            };

            if let Some(&to_n) = node_index_by_id.get(edge.to.node_id.as_str()) {
                if nodes[to_n].kind == GraphNodeKind::VoiceIsolation && edge.to.port == "ref_in" {
                    nodes[to_n].ref_sources.push(from_src);
                } else {
                    nodes[to_n].input_sources.push(from_src);
                }
            } else if let Some(&to_g) = group_index_by_id.get(edge.to.node_id.as_str()) {
                node_groups[to_g].input_sources.push(from_src);
            }
        }

        let mut steps = Vec::with_capacity(sorted_ids.len());
        for id in &sorted_ids {
            if let Some(&n_idx) = node_index_by_id.get(id.as_str()) {
                if nodes[n_idx].group_index.is_none() {
                    steps.push(CompiledStep::Node(n_idx));
                }
            } else if group_cfg_map.contains_key(id.as_str())
                && let Some(&g_idx) = group_index_by_id.get(id.as_str())
            {
                steps.push(CompiledStep::Group(g_idx));
            }
        }

        let ducking_rules = compile_ducking_rules(&norm);
        let input_duck_gains = vec![vec![1.0_f32; alloc_frames]; norm.inputs.len()];
        let output_duck_gains = vec![vec![1.0_f32; alloc_frames]; norm.outputs.len()];
        let input_eqs = norm
            .inputs
            .iter()
            .map(|d| ParametricEqProcessor::new(&d.eq, sample_rate_hz))
            .collect();
        let output_eqs = norm
            .outputs
            .iter()
            .map(|d| ParametricEqProcessor::new(&d.eq, sample_rate_hz))
            .collect();
        let master_eqs = norm
            .outputs
            .iter()
            .map(|_| ParametricEqProcessor::new(&norm.master_eq, sample_rate_hz))
            .collect();

        Ok(Box::new(Self {
            sample_rate_hz,
            max_block_frames,
            nodes,
            node_groups,
            steps,
            scratch: vec![[0.0, 0.0]; alloc_frames],
            ref_scratch: vec![[0.0, 0.0]; alloc_frames],
            ducking_rules,
            input_duck_gains,
            output_duck_gains,
            input_eqs,
            output_eqs,
            master_eqs,
        }))
    }

    /// Moves the state of the kept nodes, groups, rules, and devices of `kept` to their new numbers.
    /// What they are connected to belongs to this graph. Neither allocates nor frees
    /// (root ADR 0279).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn take_over(&mut self, kept: &mut Self, map: &super::graph::input_swap::SwapMap) {
        use std::mem::swap;

        for (new, old) in map.nodes.iter().enumerate() {
            let Some(old) = *old else { continue };
            if let (Some(node), Some(kept)) = (self.nodes.get_mut(new), kept.nodes.get_mut(old)) {
                swap(node, kept);
                swap(&mut node.device_index, &mut kept.device_index);
                swap(&mut node.input_sources, &mut kept.input_sources);
                swap(&mut node.ref_sources, &mut kept.ref_sources);
                swap(&mut node.group_index, &mut kept.group_index);
                swap(&mut node.group_kind, &mut kept.group_kind);
            }
        }
        for (new, old) in map.node_groups.iter().enumerate() {
            let Some(old) = *old else { continue };
            if let (Some(group), Some(kept)) =
                (self.node_groups.get_mut(new), kept.node_groups.get_mut(old))
            {
                swap(group, kept);
                swap(&mut group.kind, &mut kept.kind);
                swap(&mut group.input_sources, &mut kept.input_sources);
                swap(&mut group.member_indices, &mut kept.member_indices);
            }
        }
        for (new, old) in map.inputs.iter().enumerate() {
            let old = old.and_then(|old| kept.input_eqs.get(old));
            if let (Some(eq), Some(old)) = (self.input_eqs.get_mut(new), old) {
                *eq = *old;
            }
        }
        swap(&mut self.output_eqs, &mut kept.output_eqs);
        swap(&mut self.master_eqs, &mut kept.master_eqs);
        super::graph::input_swap::take_over_ducking(
            &mut self.ducking_rules,
            &kept.ducking_rules,
            &map.ducking_rules,
        );
        self.max_block_frames = kept.max_block_frames;
    }

    /// Writes to the memory of the work buffers, so that the audio thread does not wait for its
    /// pages.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn touch_memory(&mut self) {
        use super::graph::input_swap::touch;

        for node in &mut self.nodes {
            touch(&mut node.output_buffer);
            touch(&mut node.delay_ring);
        }
        for group in &mut self.node_groups {
            touch(&mut group.output_buffer);
        }
        for gains in self
            .input_duck_gains
            .iter_mut()
            .chain(&mut self.output_duck_gains)
        {
            touch(gains);
        }
        touch(&mut self.scratch);
        touch(&mut self.ref_scratch);
    }

    /// Returns the minimum preallocated length across all internal work buffers.
    #[must_use]
    pub fn min_work_buffer_len(&self) -> usize {
        let mut min_len = self.scratch.len().min(self.ref_scratch.len());
        for node in &self.nodes {
            min_len = min_len.min(node.output_buffer.len());
        }
        for group in &self.node_groups {
            min_len = min_len.min(group.output_buffer.len());
        }
        for g in &self.input_duck_gains {
            min_len = min_len.min(g.len());
        }
        for g in &self.output_duck_gains {
            min_len = min_len.min(g.len());
        }
        min_len
    }

    /// Returns `(capacity, ptr_addr)` pairs for internal work buffers (for zero-realloc tests).
    #[must_use]
    pub fn work_buffer_capacities_and_ptrs(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::with_capacity(
            2 + self.nodes.len()
                + self.node_groups.len()
                + self.input_duck_gains.len()
                + self.output_duck_gains.len(),
        );
        out.push((self.scratch.capacity(), self.scratch.as_ptr() as usize));
        out.push((
            self.ref_scratch.capacity(),
            self.ref_scratch.as_ptr() as usize,
        ));
        for node in &self.nodes {
            out.push((
                node.output_buffer.capacity(),
                node.output_buffer.as_ptr() as usize,
            ));
        }
        for group in &self.node_groups {
            out.push((
                group.output_buffer.capacity(),
                group.output_buffer.as_ptr() as usize,
            ));
        }
        for g in &self.input_duck_gains {
            out.push((g.capacity(), g.as_ptr() as usize));
        }
        for g in &self.output_duck_gains {
            out.push((g.capacity(), g.as_ptr() as usize));
        }
        out
    }

    /// Updates the active block upper bound without reallocating preallocated scratch buffers (ADR 0087).
    pub fn set_max_block_frames(&mut self, max_block_frames: usize) {
        let min_len = self.min_work_buffer_len();
        let clamped = max_block_frames
            .clamp(
                crate::config::MIN_BUFFER_FRAMES as usize,
                crate::config::MAX_BUFFER_FRAMES as usize,
            )
            .min(min_len);
        self.max_block_frames = clamped;
    }

    /// Returns the topological index of `node_id` for zero-alloc parameter commands.
    #[must_use]
    pub fn node_index(&self, node_id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == node_id)
    }

    /// Returns a reference to the preallocated [`VoiceConversionProcessor`] for `node_index`, if any.
    #[must_use]
    pub fn voice_conversion_processor(
        &self,
        node_index: usize,
    ) -> Option<&VoiceConversionProcessor> {
        self.nodes
            .get(node_index)
            .and_then(|n| n.voice_conversion.as_ref())
    }

    /// Returns a reference to the preallocated [`VoiceIsolationProcessor`] for `node_index`, if any.
    #[must_use]
    pub fn voice_isolation_processor(&self, node_index: usize) -> Option<&VoiceIsolationProcessor> {
        self.nodes
            .get(node_index)
            .and_then(|n| n.voice_isolation.as_deref())
    }

    /// Returns the maximum cumulative algorithmic latency across the active graph paths in frames (ADR 0108).
    #[must_use]
    pub fn latency_frames(&self) -> u32 {
        let mut node_latencies = vec![0usize; self.nodes.len()];
        let mut group_latencies = vec![0usize; self.node_groups.len()];

        let source_latency = |src: SignalSource, n_lat: &[usize], g_lat: &[usize]| -> usize {
            match src {
                SignalSource::Node(idx) => n_lat.get(idx).copied().unwrap_or(0),
                SignalSource::Group(gi) => g_lat.get(gi).copied().unwrap_or(0),
            }
        };

        let own_latency = |node: &CompiledNode, group_active: bool| -> usize {
            if !group_active || !node.enabled || node.bypass {
                return 0;
            }
            match node.kind {
                GraphNodeKind::VoiceConversion | GraphNodeKind::VoiceProfile => node
                    .voice_conversion
                    .as_ref()
                    .map_or(0, VoiceConversionProcessor::latency_samples),
                GraphNodeKind::BinauralPanner => {
                    node.binaural.as_ref().map_or(0, |b| b.latency_samples())
                }
                GraphNodeKind::Reverb => 0,
                GraphNodeKind::VoiceIsolation => node
                    .voice_isolation
                    .as_ref()
                    .map_or(0, |vi| vi.latency_samples()),
                GraphNodeKind::Delay => node.delay_samples,
                _ => 0,
            }
        };

        for &step in &self.steps {
            match step {
                CompiledStep::Node(idx) => {
                    let node = &self.nodes[idx];
                    let in_lat = node
                        .input_sources
                        .iter()
                        .map(|&s| source_latency(s, &node_latencies, &group_latencies))
                        .max()
                        .unwrap_or(0);
                    let group_active = node.group_index.is_none_or(|gi| {
                        self.node_groups[gi].enabled && !self.node_groups[gi].bypass
                    });
                    node_latencies[idx] = in_lat.saturating_add(own_latency(node, group_active));
                }
                CompiledStep::Group(gi) => {
                    let group = &self.node_groups[gi];
                    let mut cur_lat = group
                        .input_sources
                        .iter()
                        .map(|&s| source_latency(s, &node_latencies, &group_latencies))
                        .max()
                        .unwrap_or(0);
                    let group_active = group.enabled && !group.bypass;
                    for &member_idx in &group.member_indices {
                        let node = &self.nodes[member_idx];
                        cur_lat = cur_lat.saturating_add(own_latency(node, group_active));
                        node_latencies[member_idx] = cur_lat;
                    }
                    group_latencies[gi] = cur_lat;
                }
            }
        }

        let max_frames = node_latencies
            .iter()
            .copied()
            .chain(group_latencies.iter().copied())
            .max()
            .unwrap_or(0);
        u32::try_from(max_frames).unwrap_or(u32::MAX)
    }

    /// Updates the linear smoothing ramp length across all compiled nodes and node groups.
    pub fn set_ramp_samples(&mut self, ramp_samples: usize) {
        for node in &mut self.nodes {
            node.ramp_samples = ramp_samples;
        }
        for group in &mut self.node_groups {
            group.ramp_samples = ramp_samples;
        }
    }

    /// Updates `enabled` on node `node_index` without allocating.
    pub fn set_node_enabled(&mut self, node_index: usize, enabled: bool) {
        if let Some(node) = self.nodes.get_mut(node_index)
            && node.enabled != enabled
        {
            node.enabled = enabled;
            if node.group_kind == Some(NodeGroupKind::Series) {
                let eff_bypass = !node.enabled || node.bypass;
                node.enable_gain = SmoothedParam::new(1.0);
                node.wet_mix
                    .set_target(if eff_bypass { 0.0 } else { 1.0 }, node.ramp_samples);
                node.needs_state_reset = eff_bypass;
            } else {
                node.enable_gain
                    .set_target(if enabled { 1.0 } else { 0.0 }, node.ramp_samples);
                if !enabled {
                    node.needs_state_reset = true;
                } else if !node.bypass {
                    node.needs_state_reset = false;
                }
            }
        }
    }

    /// Updates `bypass` on node `node_index` without allocating.
    pub fn set_node_bypass(&mut self, node_index: usize, bypass: bool) {
        if let Some(node) = self.nodes.get_mut(node_index)
            && node.bypass != bypass
        {
            node.bypass = bypass;
            if node.group_kind == Some(NodeGroupKind::Series) {
                let eff_bypass = !node.enabled || node.bypass;
                node.enable_gain = SmoothedParam::new(1.0);
                node.wet_mix
                    .set_target(if eff_bypass { 0.0 } else { 1.0 }, node.ramp_samples);
                node.needs_state_reset = eff_bypass;
            } else {
                node.wet_mix
                    .set_target(if bypass { 0.0 } else { 1.0 }, node.ramp_samples);
                if bypass {
                    node.needs_state_reset = true;
                } else if node.enabled {
                    node.needs_state_reset = false;
                }
            }
        }
    }

    /// Clears all compiled ducking rules without releasing capacity.
    pub fn clear_ducking_rules(&mut self) {
        self.ducking_rules.clear();
    }

    /// Updates `enabled` on node group `group_index` without allocating.
    pub fn set_node_group_enabled(&mut self, group_index: usize, enabled: bool) {
        if let Some(group) = self.node_groups.get_mut(group_index)
            && group.enabled != enabled
        {
            group.enabled = enabled;
            if matches!(
                group.kind,
                NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint
            ) {
                group
                    .enable_gain
                    .set_target(if enabled { 1.0 } else { 0.0 }, group.ramp_samples);
                group.needs_state_reset = !enabled;
            } else {
                let eff_bypass = !group.enabled || group.bypass;
                group.enable_gain = SmoothedParam::new(1.0);
                group
                    .wet_mix
                    .set_target(if eff_bypass { 0.0 } else { 1.0 }, group.ramp_samples);
                group.needs_state_reset = eff_bypass;
            }
        }
    }

    /// Updates `bypass` on node group `group_index` without allocating.
    pub fn set_node_group_bypass(&mut self, group_index: usize, bypass: bool) {
        if let Some(group) = self.node_groups.get_mut(group_index)
            && group.bypass != bypass
        {
            group.bypass = bypass;
            if !matches!(
                group.kind,
                NodeGroupKind::InputEndpoint | NodeGroupKind::OutputEndpoint
            ) {
                let eff_bypass = !group.enabled || group.bypass;
                group.enable_gain = SmoothedParam::new(1.0);
                group
                    .wet_mix
                    .set_target(if eff_bypass { 0.0 } else { 1.0 }, group.ramp_samples);
                group.needs_state_reset = eff_bypass;
            }
        }
    }

    /// Updates `gain_db` and `pan` on node `node_index` without allocating.
    pub fn set_node_gain_pan(&mut self, node_index: usize, gain_db: f32, pan: f32) {
        if let Some(node) = self.nodes.get_mut(node_index) {
            if gain_db.is_finite() {
                node.gain_db = gain_db.clamp(-120.0, 24.0);
            }
            if pan.is_finite() {
                node.pan = pan.clamp(-1.0, 1.0);
            }
        }
    }

    /// Updates `delay_ms` on node `node_index` without allocating.
    pub fn set_node_delay_ms(&mut self, node_index: usize, delay_ms: f32) {
        if let Some(node) = self.nodes.get_mut(node_index)
            && delay_ms.is_finite()
            && !node.delay_ring.is_empty()
        {
            let max_delay = node.delay_ring.len() - 1;
            let clamped = delay_ms.clamp(0.0, 500.0);
            node.delay_samples = ((clamped * self.sample_rate_hz as f32) / 1000.0)
                .round()
                .clamp(0.0, max_delay as f32) as usize;
        }
    }

    /// Updates a live DSP/node parameter on `node_index` without allocating (ADR 0037).
    pub fn set_node_param(&mut self, node_index: usize, key: GraphNodeParamKey, value: f32) {
        if !value.is_finite() {
            return;
        }
        let sr = self.sample_rate_hz;
        let Some(node) = self.nodes.get_mut(node_index) else {
            return;
        };
        match (node.kind, key) {
            (GraphNodeKind::GainPan, GraphNodeParamKey::GainDb) => {
                node.gain_db = value.clamp(-120.0, 24.0);
            }
            (GraphNodeKind::GainPan, GraphNodeParamKey::Pan) => {
                node.pan = value.clamp(-1.0, 1.0);
            }
            (GraphNodeKind::Delay, GraphNodeParamKey::DelayMs) => {
                if !node.delay_ring.is_empty() {
                    let max_delay = node.delay_ring.len() - 1;
                    let clamped = value.clamp(0.0, 500.0);
                    node.delay_samples = ((clamped * sr as f32) / 1000.0)
                        .round()
                        .clamp(0.0, max_delay as f32)
                        as usize;
                }
            }
            (GraphNodeKind::Compressor, GraphNodeParamKey::ThresholdDb) => {
                node.dsp.comp_threshold_db = value.clamp(-60.0, 0.0);
            }
            (GraphNodeKind::Compressor, GraphNodeParamKey::Ratio) => {
                node.dsp.comp_ratio = value.clamp(1.0, 20.0);
            }
            (GraphNodeKind::Compressor, GraphNodeParamKey::AttackMs) => {
                node.dsp.comp_attack_ms = value.clamp(0.1, 200.0);
            }
            (GraphNodeKind::Compressor, GraphNodeParamKey::ReleaseMs) => {
                node.dsp.comp_release_ms = value.clamp(5.0, 1000.0);
            }
            (GraphNodeKind::Compressor, GraphNodeParamKey::MakeupDb) => {
                node.dsp.comp_makeup_db = value.clamp(-12.0, 24.0);
            }
            (GraphNodeKind::Limiter, GraphNodeParamKey::CeilingDb) => {
                node.dsp.limiter_ceiling_db = value.clamp(-24.0, 0.0);
            }
            (GraphNodeKind::Limiter, GraphNodeParamKey::ReleaseMs) => {
                node.dsp.limiter_release_ms = value.clamp(5.0, 500.0);
            }
            (GraphNodeKind::NoiseGate, GraphNodeParamKey::ThresholdDb) => {
                node.dsp.gate_threshold_db = value.clamp(-90.0, 0.0);
            }
            (GraphNodeKind::NoiseGate, GraphNodeParamKey::AttackMs) => {
                node.dsp.gate_attack_ms = value.clamp(0.1, 100.0);
            }
            (GraphNodeKind::NoiseGate, GraphNodeParamKey::ReleaseMs) => {
                node.dsp.gate_release_ms = value.clamp(5.0, 1000.0);
            }
            (GraphNodeKind::Equalizer, GraphNodeParamKey::LowGainDb) => {
                node.dsp.eq_low_gain_db = value.clamp(-18.0, 18.0);
                node.dsp.update_eq_coefficients(sr);
            }
            (GraphNodeKind::Equalizer, GraphNodeParamKey::MidGainDb) => {
                node.dsp.eq_mid_gain_db = value.clamp(-18.0, 18.0);
                node.dsp.update_eq_coefficients(sr);
            }
            (GraphNodeKind::Equalizer, GraphNodeParamKey::HighGainDb) => {
                node.dsp.eq_high_gain_db = value.clamp(-18.0, 18.0);
                node.dsp.update_eq_coefficients(sr);
            }
            (GraphNodeKind::NoiseSuppressor, GraphNodeParamKey::Strength) => {
                node.dsp.noise_suppressor.strength = value.clamp(0.0, 1.0);
            }
            (GraphNodeKind::NoiseSuppressor, GraphNodeParamKey::ThresholdDb) => {
                node.dsp.noise_suppressor.threshold_db = value.clamp(-90.0, 0.0);
            }
            (GraphNodeKind::VoiceConversion | GraphNodeKind::VoiceProfile, _) => {
                if let Some(ref mut vc) = node.voice_conversion {
                    vc.set_param(key, value);
                }
            }
            (GraphNodeKind::BinauralPanner, _) => {
                if let Some(ref mut bin) = node.binaural {
                    bin.set_param(key, value);
                }
            }
            (GraphNodeKind::Reverb, _) => {
                if let Some(ref mut rev) = node.reverb {
                    rev.set_param(key, value);
                }
            }
            (GraphNodeKind::VoiceIsolation, _) => {
                if let Some(ref mut vi) = node.voice_isolation {
                    vi.set_param(key, value);
                }
            }
            _ => {}
        }
    }

    /// Updates the input device parametric EQ processor in place without heap allocation.
    pub fn set_input_eq(&mut self, device_index: usize, snap: &ParametricEqSnapshot) {
        if let Some(eq) = self.input_eqs.get_mut(device_index) {
            eq.update_from_snapshot(snap, self.sample_rate_hz);
        }
    }

    /// Updates the output bus parametric EQ processor in place without heap allocation.
    pub fn set_output_eq(&mut self, device_index: usize, snap: &ParametricEqSnapshot) {
        if let Some(eq) = self.output_eqs.get_mut(device_index) {
            eq.update_from_snapshot(snap, self.sample_rate_hz);
        }
    }

    /// Updates all master EQ processors in place without heap allocation.
    pub fn set_master_eq(&mut self, snap: &ParametricEqSnapshot) {
        for eq in &mut self.master_eqs {
            eq.update_from_snapshot(snap, self.sample_rate_hz);
        }
    }

    /// Updates the mono/stereo channel routing mode for all input nodes bound to `device_index` without allocating.
    pub fn set_input_channel_mode(&mut self, device_index: usize, channel_mode: InputChannelMode) {
        for node in &mut self.nodes {
            if node.kind == GraphNodeKind::Input && node.device_index == Some(device_index) {
                node.channel_mode = channel_mode;
            }
        }
    }

    /// Executes one audio block in topological order with zero heap allocations.
    pub fn process_block(
        &mut self,
        inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        frames: usize,
    ) -> usize {
        self.process_block_with_routing(inputs, inputs, outputs, frames, true)
    }

    /// Executes one audio block when `AudioGraph` has already applied `InputChannelMode` routing.
    #[allow(dead_code)]
    pub(crate) fn process_block_pre_routed(
        &mut self,
        inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        frames: usize,
    ) -> usize {
        self.process_block_with_routing(inputs, inputs, outputs, frames, false)
    }

    /// Executes one pre-routed block while detecting sidechain ducking from `ducking_inputs`.
    pub(crate) fn process_block_pre_routed_with_ducking(
        &mut self,
        inputs: &[&[StereoFrame]],
        ducking_inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        frames: usize,
    ) -> usize {
        self.process_block_with_routing(inputs, ducking_inputs, outputs, frames, false)
    }

    fn process_block_with_routing(
        &mut self,
        inputs: &[&[StereoFrame]],
        ducking_inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        frames: usize,
        apply_input_routing: bool,
    ) -> usize {
        profile_scope!(SPAN_COMPILED_GRAPH_BLOCK);
        let n = frames.min(self.max_block_frames);
        for out in outputs.iter_mut() {
            let out_n = n.min(out.len());
            out[..out_n].fill([0.0, 0.0]);
        }
        if n == 0 {
            return 0;
        }

        compute_ducking_gains(
            &mut self.ducking_rules,
            ducking_inputs,
            &mut self.input_duck_gains,
            &mut self.output_duck_gains,
            n,
        );

        for step_idx in 0..self.steps.len() {
            match self.steps[step_idx] {
                CompiledStep::Node(idx) => {
                    sum_signal_sources(
                        &self.nodes[idx].input_sources,
                        &self.nodes,
                        &self.node_groups,
                        &mut self.scratch,
                        n,
                    );
                    let ref_in = if !self.nodes[idx].ref_sources.is_empty() {
                        sum_signal_sources(
                            &self.nodes[idx].ref_sources,
                            &self.nodes,
                            &self.node_groups,
                            &mut self.ref_scratch,
                            n,
                        );
                        Some(&self.ref_scratch[..n])
                    } else {
                        None
                    };
                    process_compiled_node(
                        &mut self.nodes[idx],
                        &self.scratch,
                        ref_in,
                        self.sample_rate_hz,
                        inputs,
                        outputs,
                        &self.input_duck_gains,
                        &mut self.input_eqs,
                        n,
                        apply_input_routing,
                    );
                }
                CompiledStep::Group(g_idx) => {
                    let group_kind = self.node_groups[g_idx].kind;
                    let group_enabled = self.node_groups[g_idx].enabled;
                    let group_bypass = self.node_groups[g_idx].bypass;
                    let member_len = self.node_groups[g_idx].member_indices.len();

                    // Branch on derived group kind BEFORE settled_bypass (ADR 0194).
                    match group_kind {
                        NodeGroupKind::InputEndpoint => {
                            let settled_muted = !group_enabled
                                && self.node_groups[g_idx].enable_gain.is_settled()
                                && self.node_groups[g_idx].enable_gain.current <= 0.0;
                            if settled_muted {
                                if self.node_groups[g_idx].needs_state_reset {
                                    for m_pos in 0..member_len {
                                        let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                                        reset_compiled_node_state(&mut self.nodes[m_idx]);
                                        self.nodes[m_idx].needs_state_reset = false;
                                    }
                                    self.node_groups[g_idx].needs_state_reset = false;
                                }
                                self.node_groups[g_idx].output_buffer[..n].fill([0.0, 0.0]);
                                continue;
                            }

                            self.node_groups[g_idx].output_buffer[..n].fill([0.0, 0.0]);
                            for m_pos in 0..member_len {
                                let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                                fill_compiled_input_node(
                                    &mut self.nodes[m_idx],
                                    inputs,
                                    &self.input_duck_gains,
                                    &mut self.input_eqs,
                                    n,
                                    apply_input_routing,
                                );
                                let dst = &mut self.node_groups[g_idx].output_buffer[..n];
                                let src = &self.nodes[m_idx].output_buffer[..n];
                                for (d, s) in dst.iter_mut().zip(src.iter()) {
                                    d[0] = sanitize_sample(d[0] + sanitize_sample(s[0]));
                                    d[1] = sanitize_sample(d[1] + sanitize_sample(s[1]));
                                }
                            }
                            for i in 0..n {
                                let g = self.node_groups[g_idx].enable_gain.next_sample();
                                let frame = self.node_groups[g_idx].output_buffer[i];
                                self.node_groups[g_idx].output_buffer[i] =
                                    [sanitize_sample(frame[0] * g), sanitize_sample(frame[1] * g)];
                            }
                            if self.node_groups[g_idx].needs_state_reset
                                && !group_enabled
                                && self.node_groups[g_idx].enable_gain.is_settled()
                                && self.node_groups[g_idx].enable_gain.current <= 0.0
                            {
                                for m_pos in 0..member_len {
                                    let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                                    reset_compiled_node_state(&mut self.nodes[m_idx]);
                                    self.nodes[m_idx].needs_state_reset = false;
                                }
                                self.node_groups[g_idx].needs_state_reset = false;
                            }
                            continue;
                        }
                        NodeGroupKind::OutputEndpoint => {
                            sum_signal_sources(
                                &self.node_groups[g_idx].input_sources,
                                &self.nodes,
                                &self.node_groups,
                                &mut self.scratch,
                                n,
                            );
                            let settled_muted = !group_enabled
                                && self.node_groups[g_idx].enable_gain.is_settled()
                                && self.node_groups[g_idx].enable_gain.current <= 0.0;
                            if settled_muted {
                                if self.node_groups[g_idx].needs_state_reset {
                                    for m_pos in 0..member_len {
                                        let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                                        reset_compiled_node_state(&mut self.nodes[m_idx]);
                                        self.nodes[m_idx].needs_state_reset = false;
                                    }
                                    self.node_groups[g_idx].needs_state_reset = false;
                                }
                                self.node_groups[g_idx].output_buffer[..n].fill([0.0, 0.0]);
                                continue;
                            }

                            for i in 0..n {
                                let g = self.node_groups[g_idx].enable_gain.next_sample();
                                self.scratch[i][0] = sanitize_sample(self.scratch[i][0] * g);
                                self.scratch[i][1] = sanitize_sample(self.scratch[i][1] * g);
                            }
                            for m_pos in 0..member_len {
                                let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                                // Read-only fanout: do NOT overwrite self.scratch.
                                process_compiled_node(
                                    &mut self.nodes[m_idx],
                                    &self.scratch,
                                    None,
                                    self.sample_rate_hz,
                                    inputs,
                                    outputs,
                                    &self.input_duck_gains,
                                    &mut self.input_eqs,
                                    n,
                                    apply_input_routing,
                                );
                            }
                            self.node_groups[g_idx].output_buffer[..n].fill([0.0, 0.0]);
                            if self.node_groups[g_idx].needs_state_reset
                                && !group_enabled
                                && self.node_groups[g_idx].enable_gain.is_settled()
                                && self.node_groups[g_idx].enable_gain.current <= 0.0
                            {
                                for m_pos in 0..member_len {
                                    let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                                    reset_compiled_node_state(&mut self.nodes[m_idx]);
                                    self.nodes[m_idx].needs_state_reset = false;
                                }
                                self.node_groups[g_idx].needs_state_reset = false;
                            }
                            continue;
                        }
                        NodeGroupKind::Empty | NodeGroupKind::Series => {}
                    }

                    sum_signal_sources(
                        &self.node_groups[g_idx].input_sources,
                        &self.nodes,
                        &self.node_groups,
                        &mut self.scratch,
                        n,
                    );

                    let eff_bypass = !group_enabled || group_bypass;
                    let settled_bypass = eff_bypass
                        && self.node_groups[g_idx].wet_mix.is_settled()
                        && self.node_groups[g_idx].wet_mix.current <= 0.0;
                    if settled_bypass {
                        if self.node_groups[g_idx].needs_state_reset {
                            for m_pos in 0..member_len {
                                let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                                reset_compiled_node_state(&mut self.nodes[m_idx]);
                                self.nodes[m_idx].needs_state_reset = false;
                            }
                            self.node_groups[g_idx].needs_state_reset = false;
                        }
                        for i in 0..n {
                            self.node_groups[g_idx].output_buffer[i] = [
                                sanitize_sample(self.scratch[i][0]),
                                sanitize_sample(self.scratch[i][1]),
                            ];
                        }
                        continue;
                    }

                    for i in 0..n {
                        self.node_groups[g_idx].output_buffer[i] = [
                            sanitize_sample(self.scratch[i][0]),
                            sanitize_sample(self.scratch[i][1]),
                        ];
                    }

                    for m_pos in 0..member_len {
                        let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                        process_compiled_node(
                            &mut self.nodes[m_idx],
                            &self.scratch,
                            None,
                            self.sample_rate_hz,
                            inputs,
                            outputs,
                            &self.input_duck_gains,
                            &mut self.input_eqs,
                            n,
                            apply_input_routing,
                        );
                        self.scratch[..n].copy_from_slice(&self.nodes[m_idx].output_buffer[..n]);
                    }

                    for i in 0..n {
                        let dry = self.node_groups[g_idx].output_buffer[i];
                        let wet = [
                            sanitize_sample(self.scratch[i][0]),
                            sanitize_sample(self.scratch[i][1]),
                        ];
                        let g = self.node_groups[g_idx].enable_gain.next_sample();
                        let w = self.node_groups[g_idx].wet_mix.next_sample();
                        let out = crossfade_wet_dry(dry, wet, w, g);
                        self.node_groups[g_idx].output_buffer[i] =
                            [sanitize_sample(out[0]), sanitize_sample(out[1])];
                    }

                    if self.node_groups[g_idx].needs_state_reset
                        && eff_bypass
                        && self.node_groups[g_idx].wet_mix.is_settled()
                        && self.node_groups[g_idx].wet_mix.current <= 0.0
                    {
                        for m_pos in 0..member_len {
                            let m_idx = self.node_groups[g_idx].member_indices[m_pos];
                            reset_compiled_node_state(&mut self.nodes[m_idx]);
                            self.nodes[m_idx].needs_state_reset = false;
                        }
                        self.node_groups[g_idx].needs_state_reset = false;
                    }
                }
            }
        }
        for (dev_idx, out_buf) in outputs.iter_mut().enumerate() {
            let out_n = n.min(out_buf.len());
            if let Some(eq) = self.output_eqs.get_mut(dev_idx) {
                eq.process_block(&mut out_buf[..out_n]);
            }
            if let Some(master_eq) = self.master_eqs.get_mut(dev_idx) {
                master_eq.process_block(&mut out_buf[..out_n]);
            }
        }
        for (bus_idx, out_buf) in outputs.iter_mut().enumerate() {
            if let Some(dg) = self.output_duck_gains.get(bus_idx) {
                let out_n = n.min(out_buf.len()).min(dg.len());
                for i in 0..out_n {
                    out_buf[i][0] = sanitize_sample(out_buf[i][0] * dg[i]);
                    out_buf[i][1] = sanitize_sample(out_buf[i][1] * dg[i]);
                }
            }
        }
        n
    }
}

fn sum_signal_sources(
    sources: &[SignalSource],
    nodes: &[CompiledNode],
    node_groups: &[CompiledNodeGroup],
    scratch: &mut [StereoFrame],
    n: usize,
) {
    scratch[..n].fill([0.0, 0.0]);
    for &src in sources {
        let src_buf = match src {
            SignalSource::Node(idx) => &nodes[idx].output_buffer[..n],
            SignalSource::Group(g_idx) => &node_groups[g_idx].output_buffer[..n],
        };
        for (dst, s) in scratch[..n].iter_mut().zip(src_buf.iter()) {
            dst[0] += sanitize_sample(s[0]);
            dst[1] += sanitize_sample(s[1]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn process_compiled_node(
    node: &mut CompiledNode,
    scratch: &[StereoFrame],
    ref_in: Option<&[StereoFrame]>,
    sample_rate_hz: u32,
    inputs: &[&[StereoFrame]],
    outputs: &mut [&mut [StereoFrame]],
    input_duck_gains: &[Vec<f32>],
    input_eqs: &mut [ParametricEqProcessor],
    n: usize,
    apply_input_routing: bool,
) {
    match node.kind {
        GraphNodeKind::Input => {
            profile_scope!(SPAN_COMPILED_NODE_INPUT);
            fill_compiled_input_node(
                node,
                inputs,
                input_duck_gains,
                input_eqs,
                n,
                apply_input_routing,
            );
        }
        GraphNodeKind::Output => {
            profile_scope!(SPAN_COMPILED_NODE_OUTPUT);
            let (eff_enabled, _) = effective_enable_bypass(node);
            if !(!eff_enabled && node.enable_gain.is_settled() && node.enable_gain.current <= 0.0)
                && let Some(dev_idx) = node.device_index
                && let Some(out_buf) = outputs.get_mut(dev_idx)
            {
                let out_n = n.min(out_buf.len());
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    if i < out_n {
                        let out = crossfade_wet_dry(dry, dry, w, g);
                        out_buf[i][0] += sanitize_sample(out[0]);
                        out_buf[i][1] += sanitize_sample(out[1]);
                    }
                }
            }
            node.output_buffer[..n].fill([0.0, 0.0]);
        }
        GraphNodeKind::GainPan => {
            profile_scope!(SPAN_COMPILED_NODE_GAIN_PAN);
            if !try_output_settled_node(node, scratch, n) {
                let gain = db_to_linear(node.gain_db);
                let (pl, pr) = pan_gains(node.pan * 100.0);
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let wet = [
                        sanitize_sample(dry[0] * gain * pl),
                        sanitize_sample(dry[1] * gain * pr),
                    ];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry(dry, wet, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
                maybe_reset_settled_node_state(node);
            }
        }
        GraphNodeKind::Delay => {
            profile_scope!(SPAN_COMPILED_NODE_DELAY);
            if !try_output_settled_node(node, scratch, n) {
                if node.delay_ring.is_empty() || node.delay_samples == 0 {
                    for i in 0..n {
                        let dry = [
                            sanitize_sample(scratch[i][0]),
                            sanitize_sample(scratch[i][1]),
                        ];
                        let g = node.enable_gain.next_sample();
                        let w = node.wet_mix.next_sample();
                        let out = crossfade_wet_dry(dry, dry, w, g);
                        node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                    }
                } else {
                    let ring_len = node.delay_ring.len();
                    for i in 0..n {
                        let dry = [
                            sanitize_sample(scratch[i][0]),
                            sanitize_sample(scratch[i][1]),
                        ];
                        let read_pos =
                            (node.delay_write_pos + ring_len - node.delay_samples) % ring_len;
                        let delayed = node.delay_ring[read_pos];
                        node.delay_ring[node.delay_write_pos] = dry;
                        node.delay_write_pos = (node.delay_write_pos + 1) % ring_len;
                        let g = node.enable_gain.next_sample();
                        let w = node.wet_mix.next_sample();
                        let out = crossfade_wet_dry(dry, delayed, w, g);
                        node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                    }
                }
                maybe_reset_settled_node_state(node);
            }
        }
        GraphNodeKind::Splitter => {
            profile_scope!(SPAN_COMPILED_NODE_SPLITTER);
            process_passthrough_node(node, scratch, n);
        }
        GraphNodeKind::Mixer => {
            profile_scope!(SPAN_COMPILED_NODE_SUM);
            process_passthrough_node(node, scratch, n);
        }
        GraphNodeKind::Compressor => {
            profile_scope!(SPAN_COMPILED_NODE_CONVERSION);
            if !try_output_settled_node(node, scratch, n) {
                let attack_coeff = time_coeff_ms(node.dsp.comp_attack_ms, sample_rate_hz);
                let release_coeff = time_coeff_ms(node.dsp.comp_release_ms, sample_rate_hz);
                let threshold_db = node.dsp.comp_threshold_db;
                let slope = 1.0 - 1.0 / node.dsp.comp_ratio.max(1.0);
                let makeup_db = node.dsp.comp_makeup_db;
                for i in 0..n {
                    let l = sanitize_sample(scratch[i][0]);
                    let r = sanitize_sample(scratch[i][1]);
                    let level = l.abs().max(r.abs());
                    let coeff = if level > node.dsp.comp_envelope {
                        attack_coeff
                    } else {
                        release_coeff
                    };
                    node.dsp.comp_envelope = coeff * node.dsp.comp_envelope + (1.0 - coeff) * level;
                    let env_db = if node.dsp.comp_envelope > 1e-12 {
                        20.0 * node.dsp.comp_envelope.log10()
                    } else {
                        -120.0
                    };
                    let over_db = (env_db - threshold_db).max(0.0);
                    let gain = db_to_linear(makeup_db - over_db * slope);
                    let wet = [sanitize_sample(l * gain), sanitize_sample(r * gain)];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry([l, r], wet, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
                maybe_reset_settled_node_state(node);
            }
        }
        GraphNodeKind::Limiter => {
            profile_scope!(SPAN_COMPILED_NODE_CONVERSION);
            if !try_output_settled_node(node, scratch, n) {
                let ceiling_lin = db_to_linear(node.dsp.limiter_ceiling_db);
                let release_coeff = time_coeff_ms(node.dsp.limiter_release_ms, sample_rate_hz);
                for i in 0..n {
                    let l = sanitize_sample(scratch[i][0]);
                    let r = sanitize_sample(scratch[i][1]);
                    let peak = l.abs().max(r.abs());
                    if peak > node.dsp.limiter_envelope {
                        node.dsp.limiter_envelope = peak;
                    } else {
                        node.dsp.limiter_envelope = release_coeff * node.dsp.limiter_envelope
                            + (1.0 - release_coeff) * peak;
                    }
                    let gain = if node.dsp.limiter_envelope > ceiling_lin
                        && node.dsp.limiter_envelope > 1e-12
                    {
                        ceiling_lin / node.dsp.limiter_envelope
                    } else {
                        1.0
                    };
                    let wet = [sanitize_sample(l * gain), sanitize_sample(r * gain)];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry([l, r], wet, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
                maybe_reset_settled_node_state(node);
            }
        }
        GraphNodeKind::NoiseGate => {
            profile_scope!(SPAN_COMPILED_NODE_CONVERSION);
            if !try_output_settled_node(node, scratch, n) {
                let threshold_lin = db_to_linear(node.dsp.gate_threshold_db);
                let attack_coeff = time_coeff_ms(node.dsp.gate_attack_ms, sample_rate_hz);
                let release_coeff = time_coeff_ms(node.dsp.gate_release_ms, sample_rate_hz);
                for i in 0..n {
                    let l = sanitize_sample(scratch[i][0]);
                    let r = sanitize_sample(scratch[i][1]);
                    let level = l.abs().max(r.abs());
                    let target = if level >= threshold_lin { 1.0 } else { 0.0 };
                    let coeff = if target > node.dsp.gate_envelope {
                        attack_coeff
                    } else {
                        release_coeff
                    };
                    node.dsp.gate_envelope =
                        coeff * node.dsp.gate_envelope + (1.0 - coeff) * target;
                    let gate_g = node.dsp.gate_envelope;
                    let wet = [sanitize_sample(l * gate_g), sanitize_sample(r * gate_g)];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry([l, r], wet, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
                maybe_reset_settled_node_state(node);
            }
        }
        GraphNodeKind::Equalizer => {
            profile_scope!(SPAN_DSP_PARAMETRIC_EQ);
            if !try_output_settled_node(node, scratch, n) {
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let mut wet = dry;
                    for band in &mut node.dsp.eq_bands {
                        wet = band.process_frame(wet);
                    }
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry(dry, wet, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
                maybe_reset_settled_node_state(node);
            }
        }
        GraphNodeKind::VoiceConversion | GraphNodeKind::VoiceProfile => {
            profile_scope!(SPAN_COMPILED_NODE_CONVERSION);
            let (eff_enabled, eff_bypass) = if node.group_index.is_some() {
                (true, !node.enabled || node.bypass)
            } else {
                (node.enabled, node.bypass)
            };
            if let Some(ref mut vc) = node.voice_conversion {
                vc.process_block(
                    &scratch[..n],
                    &mut node.output_buffer[..n],
                    eff_enabled,
                    eff_bypass,
                );
            } else if !try_output_settled_node(node, scratch, n) {
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry(dry, dry, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
            }
        }
        GraphNodeKind::BinauralPanner => {
            profile_scope!(SPAN_COMPILED_NODE_CONVERSION);
            let (eff_enabled, eff_bypass) = effective_enable_bypass(node);
            if let Some(ref mut bin) = node.binaural {
                bin.process_block(
                    &scratch[..n],
                    &mut node.output_buffer[..n],
                    eff_enabled,
                    eff_bypass,
                );
            } else if !try_output_settled_node(node, scratch, n) {
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry(dry, dry, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
            }
        }
        GraphNodeKind::Reverb => {
            profile_scope!(SPAN_COMPILED_NODE_CONVERSION);
            let (eff_enabled, eff_bypass) = effective_enable_bypass(node);
            if let Some(ref mut rev) = node.reverb {
                rev.process_block(
                    &scratch[..n],
                    &mut node.output_buffer[..n],
                    eff_enabled,
                    eff_bypass,
                );
            } else if !try_output_settled_node(node, scratch, n) {
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry(dry, dry, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
            }
        }
        GraphNodeKind::VoiceIsolation => {
            profile_scope!(SPAN_DSP_VOICE_ISOLATION);
            let (eff_enabled, eff_bypass) = effective_enable_bypass(node);
            if let Some(ref mut vi) = node.voice_isolation {
                vi.process_block(
                    &scratch[..n],
                    ref_in,
                    &mut node.output_buffer[..n],
                    eff_enabled,
                    eff_bypass,
                );
            } else if !try_output_settled_node(node, scratch, n) {
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry(dry, dry, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
            }
        }
        GraphNodeKind::NoiseSuppressor => {
            profile_scope!(SPAN_DSP_NOISE_SUPPRESSOR);
            if !try_output_settled_node(node, scratch, n) {
                for i in 0..n {
                    let dry = [
                        sanitize_sample(scratch[i][0]),
                        sanitize_sample(scratch[i][1]),
                    ];
                    let wet = node.dsp.noise_suppressor.process_frame(dry);
                    let g = node.enable_gain.next_sample();
                    let w = node.wet_mix.next_sample();
                    let out = crossfade_wet_dry(dry, wet, w, g);
                    node.output_buffer[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
                }
                maybe_reset_settled_node_state(node);
            }
        }
    }
}

fn reset_compiled_node_state(node: &mut CompiledNode) {
    node.delay_ring.fill([0.0, 0.0]);
    node.delay_write_pos = 0;
    for band in &mut node.dsp.eq_bands {
        band.reset_state();
    }
    node.dsp.comp_envelope = 0.0;
    node.dsp.limiter_envelope = 0.0;
    node.dsp.gate_envelope = 0.0;
    node.dsp.noise_suppressor.reset_state();
    if let Some(ref mut vc) = node.voice_conversion {
        vc.reset_dsp_state();
    }
    if let Some(ref mut bin) = node.binaural {
        bin.reset_dsp_state();
    }
    if let Some(ref mut rev) = node.reverb {
        rev.reset_dsp_state();
    }
    if let Some(ref mut vi) = node.voice_isolation {
        vi.reset_dsp_state();
    }
}

fn maybe_reset_settled_node_state(node: &mut CompiledNode) {
    let (eff_enabled, eff_bypass) = effective_enable_bypass(node);
    if node.needs_state_reset
        && ((!eff_enabled && node.enable_gain.is_settled() && node.enable_gain.current <= 0.0)
            || (eff_bypass && node.wet_mix.is_settled() && node.wet_mix.current <= 0.0))
    {
        reset_compiled_node_state(node);
        node.needs_state_reset = false;
    }
}

fn try_output_settled_node(node: &mut CompiledNode, scratch: &[StereoFrame], n: usize) -> bool {
    let (eff_enabled, eff_bypass) = effective_enable_bypass(node);
    if !eff_enabled && node.enable_gain.is_settled() && node.enable_gain.current <= 0.0 {
        if node.needs_state_reset {
            reset_compiled_node_state(node);
            node.needs_state_reset = false;
        }
        node.output_buffer[..n].fill([0.0, 0.0]);
        return true;
    }
    if eff_bypass
        && node.enable_gain.is_settled()
        && node.wet_mix.is_settled()
        && node.wet_mix.current <= 0.0
    {
        if node.needs_state_reset {
            reset_compiled_node_state(node);
            node.needs_state_reset = false;
        }
        for i in 0..n {
            node.output_buffer[i] = [
                sanitize_sample(scratch[i][0]),
                sanitize_sample(scratch[i][1]),
            ];
        }
        return true;
    }
    false
}

fn param_f32(val: &toml::Value) -> Option<f32> {
    match val {
        toml::Value::Float(f) if f.is_finite() => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        _ => None,
    }
}

struct ReturnQueueInner<T> {
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
    capacity: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

unsafe impl<T: Send> Sync for ReturnQueueInner<T> {}
unsafe impl<T: Send> Send for ReturnQueueInner<T> {}

impl<T> Drop for ReturnQueueInner<T> {
    fn drop(&mut self) {
        let mut head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Relaxed);
        while head != tail {
            unsafe {
                (*self.buffer[head].get()).assume_init_drop();
            }
            head = (head + 1) % self.capacity;
        }
    }
}

/// Lock-free SPSC queue returning replaced values, such as [`CompiledAudioGraph`]s, from the audio
/// thread to the control thread for deallocation.
pub struct GraphReturnQueue;

impl GraphReturnQueue {
    /// Allocates a fixed-capacity SPSC return queue.
    #[must_use]
    #[allow(clippy::new_ret_no_self)]
    pub fn new<T>(requested_capacity: usize) -> (GraphReturnProducer<T>, GraphReturnConsumer<T>) {
        let capacity = requested_capacity.max(1) + 1;
        let mut vec = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            vec.push(UnsafeCell::new(MaybeUninit::uninit()));
        }
        let inner = Arc::new(ReturnQueueInner {
            buffer: vec.into_boxed_slice(),
            capacity,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        });
        (
            GraphReturnProducer {
                inner: Arc::clone(&inner),
            },
            GraphReturnConsumer { inner },
        )
    }
}

/// Audio-thread producer half of [`GraphReturnQueue`].
pub struct GraphReturnProducer<T = Box<CompiledAudioGraph>> {
    inner: Arc<ReturnQueueInner<T>>,
}

impl<T> GraphReturnProducer<T> {
    /// Pushes a retired value without allocating, deallocating, or locking.
    pub fn push(&mut self, value: T) -> Result<(), T> {
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let next_tail = (tail + 1) % self.inner.capacity;
        let head = self.inner.head.load(Ordering::Acquire);
        if next_tail == head {
            return Err(value);
        }
        unsafe {
            (*self.inner.buffer[tail].get()).write(value);
        }
        self.inner.tail.store(next_tail, Ordering::Release);
        Ok(())
    }
}

/// Control-thread consumer half of [`GraphReturnQueue`].
pub struct GraphReturnConsumer<T = Box<CompiledAudioGraph>> {
    inner: Arc<ReturnQueueInner<T>>,
}

impl<T> GraphReturnConsumer<T> {
    /// Pops a retired value for deallocation on the control thread.
    pub fn pop(&mut self) -> Option<T> {
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        let value = unsafe { (*self.inner.buffer[head].get()).assume_init_read() };
        let next_head = (head + 1) % self.inner.capacity;
        self.inner.head.store(next_head, Ordering::Release);
        Some(value)
    }

    /// Drains and drops all retired values, returning how many were reclaimed.
    pub fn drain_drop(&mut self) -> usize {
        let mut count = 0;
        while let Some(value) = self.pop() {
            drop(value);
            count += 1;
        }
        count
    }
}

fn voice_conversion_from_voice_profile_params(
    params: &BTreeMap<String, toml::Value>,
    sample_rate_hz: u32,
) -> VoiceConversionProcessor {
    const DSP_KEYS: &[&str] = &[
        "voice_tuning_mode",
        "pitch_semitones",
        "formant_shift_st",
        "stereo_width_pct",
        "mix_pct",
        "breathiness_pct",
        "spectral_tilt_db",
        "target_f0_hz",
        "baseline_f0_hz",
    ];
    let has_dsp_params = DSP_KEYS.iter().any(|k| params.contains_key(*k));
    if !has_dsp_params
        && let Some(preset) = params
            .get("profile_id")
            .and_then(toml::Value::as_str)
            .and_then(BuiltInVoicePreset::parse)
    {
        let mut preset_params = BTreeMap::new();
        crate::edit::populate_voice_profile_node_params(
            &mut preset_params,
            &preset.to_profile_config(),
        );
        return VoiceConversionProcessor::from_params(&preset_params, sample_rate_hz);
    }
    VoiceConversionProcessor::from_params(params, sample_rate_hz)
}
