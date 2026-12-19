//! Real-time zero-allocation stereo reverb processor (ADR 0163).

use std::collections::BTreeMap;
use std::f32::consts::FRAC_1_SQRT_2;

use crate::engine::compiled_graph::{BiquadKind, BiquadState, GraphNodeParamKey, sanitize_sample};
use crate::engine::smoothing::{SmoothedParam, crossfade_wet_dry, smoothing_samples_for_rate};
use crate::mixer::StereoFrame;

/// Number of parallel lowpass-feedback comb filters per channel.
pub const NUM_REVERB_COMBS: usize = 8;
/// Number of series allpass filters per channel.
pub const NUM_REVERB_ALLPASSES: usize = 4;
/// Stereo spread offset (in samples at 48 kHz) added to the right channel delay lengths.
pub const STEREO_SPREAD_SAMPLES: usize = 25;
/// Maximum comb delay length in samples (`1760 + 25`).
pub const MAX_COMB_SAMPLES: usize = 1785;
/// Maximum allpass delay length in samples (`605 + 25`).
pub const MAX_ALLPASS_SAMPLES: usize = 630;
/// Maximum stereo pre-delay ring capacity in frames (up to 200 ms at 48 kHz).
pub const MAX_REVERB_PRE_DELAY_SAMPLES: usize = 9601;
/// Magnitude threshold below which internal reverb samples are flushed to zero.
pub const DENORMAL_THRESHOLD: f32 = 1.0e-20;

const BASE_SAMPLE_RATE_HZ: f32 = 48_000.0;
const COMB_LENGTHS_L_48K: [usize; NUM_REVERB_COMBS] =
    [1215, 1293, 1390, 1476, 1548, 1623, 1695, 1760];
const ALLPASS_LENGTHS_L_48K: [usize; NUM_REVERB_ALLPASSES] = [605, 480, 371, 245];

const FIXED_INPUT_GAIN: f32 = 0.015;
const ALLPASS_FEEDBACK: f32 = 0.5;
const ROOM_SIZE_OFFSET: f32 = 0.70;
const ROOM_SIZE_SCALE: f32 = 0.28;
const DAMPING_SCALE: f32 = 0.40;

const DEFAULT_ROOM_SIZE: f32 = 0.5;
const DEFAULT_DAMPING: f32 = 0.5;
const DEFAULT_PRE_DELAY_MS: f32 = 10.0;
const DEFAULT_LOW_CUT_HZ: f32 = 80.0;
const DEFAULT_STEREO_WIDTH: f32 = 1.0;
const DEFAULT_MIX_PCT: f32 = 25.0;

const MIN_ROOM_SIZE: f32 = 0.0;
const MAX_ROOM_SIZE: f32 = 1.0;
const MIN_DAMPING: f32 = 0.0;
const MAX_DAMPING: f32 = 1.0;
const MIN_PRE_DELAY_MS: f32 = 0.0;
const MAX_PRE_DELAY_MS: f32 = 200.0;
const MIN_LOW_CUT_HZ: f32 = 20.0;
const MAX_LOW_CUT_HZ: f32 = 500.0;
const MIN_STEREO_WIDTH: f32 = 0.0;
const MAX_STEREO_WIDTH: f32 = 1.0;
const MIN_MIX_PCT: f32 = 0.0;
const MAX_MIX_PCT: f32 = 100.0;

#[inline]
fn sanitize_reverb_sample(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < DENORMAL_THRESHOLD {
        0.0
    } else {
        x
    }
}

#[inline]
fn room_size_to_feedback(room_size: f32) -> f32 {
    ROOM_SIZE_OFFSET + room_size.clamp(MIN_ROOM_SIZE, MAX_ROOM_SIZE) * ROOM_SIZE_SCALE
}

#[inline]
fn damping_to_damp1(damping: f32) -> f32 {
    damping.clamp(MIN_DAMPING, MAX_DAMPING) * DAMPING_SCALE
}

#[inline]
fn scaled_delay_len(base_len_48k: usize, sample_rate_hz: u32, max_len: usize) -> usize {
    let scaled = ((base_len_48k as f32) * (sample_rate_hz as f32 / BASE_SAMPLE_RATE_HZ)).round();
    (scaled as usize).clamp(1, max_len)
}

#[inline]
fn compute_pre_delay_samples(pre_delay_ms: f32, sample_rate_hz: u32) -> usize {
    let raw =
        (pre_delay_ms.clamp(MIN_PRE_DELAY_MS, MAX_PRE_DELAY_MS) * 0.001) * (sample_rate_hz as f32);
    (raw.round().max(0.0) as usize).min(MAX_REVERB_PRE_DELAY_SAMPLES - 1)
}

fn param_f32(val: Option<&toml::Value>) -> Option<f32> {
    match val {
        Some(toml::Value::Float(f)) if f.is_finite() => Some(*f as f32),
        Some(toml::Value::Integer(i)) => Some(*i as f32),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct CombFilter {
    buffer: Box<[f32]>,
    len: usize,
    pos: usize,
    filter_store: f32,
}

impl CombFilter {
    fn new(len: usize) -> Self {
        Self {
            buffer: vec![0.0; MAX_COMB_SAMPLES].into_boxed_slice(),
            len: len.clamp(1, MAX_COMB_SAMPLES),
            pos: 0,
            filter_store: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let out = self.buffer[self.pos];
        self.filter_store = sanitize_reverb_sample(out * damp2 + self.filter_store * damp1);
        self.buffer[self.pos] = sanitize_reverb_sample(input + self.filter_store * feedback);
        self.pos += 1;
        if self.pos >= self.len {
            self.pos = 0;
        }
        out
    }

    fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.pos = 0;
        self.filter_store = 0.0;
    }
}

#[derive(Debug, Clone, PartialEq)]
struct AllpassFilter {
    buffer: Box<[f32]>,
    len: usize,
    pos: usize,
}

impl AllpassFilter {
    fn new(len: usize) -> Self {
        Self {
            buffer: vec![0.0; MAX_ALLPASS_SAMPLES].into_boxed_slice(),
            len: len.clamp(1, MAX_ALLPASS_SAMPLES),
            pos: 0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buffer[self.pos];
        let out = buf_out - input;
        self.buffer[self.pos] = sanitize_reverb_sample(input + buf_out * ALLPASS_FEEDBACK);
        self.pos += 1;
        if self.pos >= self.len {
            self.pos = 0;
        }
        out
    }

    fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.pos = 0;
    }
}

/// Real-time zero-allocation Freeverb/Schroeder stereo reverb processor (ADR 0163).
#[derive(Debug, Clone, PartialEq)]
pub struct ReverbProcessor {
    sample_rate_hz: u32,
    room_size: f32,
    damping: f32,
    pre_delay_ms: f32,
    pre_delay_samples: usize,
    low_cut_hz: f32,
    stereo_width: f32,
    mix_pct: f32,
    feedback_smoother: SmoothedParam,
    damping_smoother: SmoothedParam,
    width_smoother: SmoothedParam,
    mix_smoother: SmoothedParam,
    last_enabled: bool,
    last_bypass: bool,
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    ramp_samples: usize,
    needs_state_reset: bool,
    low_cut_hpf: BiquadState,
    pre_delay_ring: Box<[[f32; 2]]>,
    pre_delay_write_pos: usize,
    combs_l: [CombFilter; NUM_REVERB_COMBS],
    combs_r: [CombFilter; NUM_REVERB_COMBS],
    allpasses_l: [AllpassFilter; NUM_REVERB_ALLPASSES],
    allpasses_r: [AllpassFilter; NUM_REVERB_ALLPASSES],
}

impl ReverbProcessor {
    /// Creates a new stereo reverb processor from TOML node parameters (called off the audio thread).
    #[must_use]
    pub fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self {
        let sr = sample_rate_hz.max(8_000);
        let room_size = param_f32(params.get("room_size"))
            .unwrap_or(DEFAULT_ROOM_SIZE)
            .clamp(MIN_ROOM_SIZE, MAX_ROOM_SIZE);
        let damping = param_f32(params.get("damping"))
            .unwrap_or(DEFAULT_DAMPING)
            .clamp(MIN_DAMPING, MAX_DAMPING);
        let pre_delay_ms = param_f32(params.get("pre_delay_ms"))
            .unwrap_or(DEFAULT_PRE_DELAY_MS)
            .clamp(MIN_PRE_DELAY_MS, MAX_PRE_DELAY_MS);
        let low_cut_hz = param_f32(params.get("low_cut_hz"))
            .unwrap_or(DEFAULT_LOW_CUT_HZ)
            .clamp(MIN_LOW_CUT_HZ, MAX_LOW_CUT_HZ);
        let stereo_width = param_f32(params.get("stereo_width"))
            .unwrap_or(DEFAULT_STEREO_WIDTH)
            .clamp(MIN_STEREO_WIDTH, MAX_STEREO_WIDTH);
        let mix_pct = param_f32(params.get("mix_pct"))
            .unwrap_or(DEFAULT_MIX_PCT)
            .clamp(MIN_MIX_PCT, MAX_MIX_PCT);

        let mut low_cut_hpf = BiquadState::default();
        low_cut_hpf.set_coefficients(
            BiquadKind::HighPass,
            low_cut_hz,
            FRAC_1_SQRT_2,
            0.0,
            sr as f32,
        );

        let combs_l = COMB_LENGTHS_L_48K
            .map(|len| CombFilter::new(scaled_delay_len(len, sr, MAX_COMB_SAMPLES)));
        let combs_r = COMB_LENGTHS_L_48K.map(|len| {
            CombFilter::new(scaled_delay_len(
                len + STEREO_SPREAD_SAMPLES,
                sr,
                MAX_COMB_SAMPLES,
            ))
        });
        let allpasses_l = ALLPASS_LENGTHS_L_48K
            .map(|len| AllpassFilter::new(scaled_delay_len(len, sr, MAX_ALLPASS_SAMPLES)));
        let allpasses_r = ALLPASS_LENGTHS_L_48K.map(|len| {
            AllpassFilter::new(scaled_delay_len(
                len + STEREO_SPREAD_SAMPLES,
                sr,
                MAX_ALLPASS_SAMPLES,
            ))
        });

        Self {
            sample_rate_hz: sr,
            room_size,
            damping,
            pre_delay_ms,
            pre_delay_samples: compute_pre_delay_samples(pre_delay_ms, sr),
            low_cut_hz,
            stereo_width,
            mix_pct,
            feedback_smoother: SmoothedParam::new(room_size_to_feedback(room_size)),
            damping_smoother: SmoothedParam::new(damping_to_damp1(damping)),
            width_smoother: SmoothedParam::new(stereo_width),
            mix_smoother: SmoothedParam::new(mix_pct * 0.01),
            last_enabled: true,
            last_bypass: false,
            enable_gain: SmoothedParam::new(1.0),
            wet_mix: SmoothedParam::new(1.0),
            ramp_samples: smoothing_samples_for_rate(sr),
            needs_state_reset: false,
            low_cut_hpf,
            pre_delay_ring: vec![[0.0; 2]; MAX_REVERB_PRE_DELAY_SAMPLES].into_boxed_slice(),
            pre_delay_write_pos: 0,
            combs_l,
            combs_r,
            allpasses_l,
            allpasses_r,
        }
    }

    /// Applies a live parameter update without heap allocation.
    pub fn set_param(&mut self, key: GraphNodeParamKey, value: f32) {
        if !value.is_finite() {
            return;
        }
        match key {
            GraphNodeParamKey::RoomSize => {
                self.room_size = value.clamp(MIN_ROOM_SIZE, MAX_ROOM_SIZE);
                self.feedback_smoother
                    .set_target(room_size_to_feedback(self.room_size), self.ramp_samples);
            }
            GraphNodeParamKey::Damping => {
                self.damping = value.clamp(MIN_DAMPING, MAX_DAMPING);
                self.damping_smoother
                    .set_target(damping_to_damp1(self.damping), self.ramp_samples);
            }
            GraphNodeParamKey::PreDelayMs => {
                self.pre_delay_ms = value.clamp(MIN_PRE_DELAY_MS, MAX_PRE_DELAY_MS);
                self.pre_delay_samples =
                    compute_pre_delay_samples(self.pre_delay_ms, self.sample_rate_hz);
            }
            GraphNodeParamKey::LowCutHz => {
                self.low_cut_hz = value.clamp(MIN_LOW_CUT_HZ, MAX_LOW_CUT_HZ);
                self.low_cut_hpf.set_coefficients(
                    BiquadKind::HighPass,
                    self.low_cut_hz,
                    FRAC_1_SQRT_2,
                    0.0,
                    self.sample_rate_hz as f32,
                );
            }
            GraphNodeParamKey::StereoWidth => {
                self.stereo_width = value.clamp(MIN_STEREO_WIDTH, MAX_STEREO_WIDTH);
                self.width_smoother
                    .set_target(self.stereo_width, self.ramp_samples);
            }
            GraphNodeParamKey::MixPct => {
                self.mix_pct = value.clamp(MIN_MIX_PCT, MAX_MIX_PCT);
                self.mix_smoother
                    .set_target(self.mix_pct * 0.01, self.ramp_samples);
            }
            _ => {}
        }
    }

    /// Synchronizes initial enable/bypass smoothing state without a ramp (for graph compilation).
    pub fn sync_enable_bypass_state(&mut self, enabled: bool, bypass: bool) {
        self.last_enabled = enabled;
        self.last_bypass = bypass;
        self.enable_gain = SmoothedParam::new(if enabled { 1.0 } else { 0.0 });
        self.wet_mix = SmoothedParam::new(if bypass { 0.0 } else { 1.0 });
        self.needs_state_reset = false;
    }

    /// Resets all delay lines, filter stores, pre-delay ring, and HPF state to zero.
    pub fn reset_dsp_state(&mut self) {
        self.low_cut_hpf.reset_state();
        self.pre_delay_ring.fill([0.0, 0.0]);
        self.pre_delay_write_pos = 0;
        for comb in &mut self.combs_l {
            comb.reset();
        }
        for comb in &mut self.combs_r {
            comb.reset();
        }
        for allpass in &mut self.allpasses_l {
            allpass.reset();
        }
        for allpass in &mut self.allpasses_r {
            allpass.reset();
        }
    }

    /// Processes a block of stereo frames in real time without heap allocation.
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
            self.enable_gain
                .set_target(if enabled { 1.0 } else { 0.0 }, self.ramp_samples);
            if !enabled {
                self.needs_state_reset = true;
            }
        }
        if bypass != self.last_bypass {
            self.last_bypass = bypass;
            self.wet_mix
                .set_target(if bypass { 0.0 } else { 1.0 }, self.ramp_samples);
            if bypass {
                self.needs_state_reset = true;
            }
        }
        if enabled && !bypass {
            self.needs_state_reset = false;
        }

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

        for i in 0..n {
            let dry = [sanitize_sample(input[i][0]), sanitize_sample(input[i][1])];

            let pre_in = [
                sanitize_reverb_sample(dry[0]),
                sanitize_reverb_sample(dry[1]),
            ];
            let pre_delayed = if self.pre_delay_samples == 0 {
                self.pre_delay_ring[self.pre_delay_write_pos] = pre_in;
                self.pre_delay_write_pos += 1;
                if self.pre_delay_write_pos >= MAX_REVERB_PRE_DELAY_SAMPLES {
                    self.pre_delay_write_pos = 0;
                }
                pre_in
            } else {
                let write_pos = self.pre_delay_write_pos;
                self.pre_delay_ring[write_pos] = pre_in;
                let read_pos = (write_pos + MAX_REVERB_PRE_DELAY_SAMPLES - self.pre_delay_samples)
                    % MAX_REVERB_PRE_DELAY_SAMPLES;
                self.pre_delay_write_pos = write_pos + 1;
                if self.pre_delay_write_pos >= MAX_REVERB_PRE_DELAY_SAMPLES {
                    self.pre_delay_write_pos = 0;
                }
                self.pre_delay_ring[read_pos]
            };

            let hp_raw = self.low_cut_hpf.process_frame(pre_delayed);
            let hp = [
                sanitize_reverb_sample(hp_raw[0]),
                sanitize_reverb_sample(hp_raw[1]),
            ];
            let tank_in = sanitize_reverb_sample((hp[0] + hp[1]) * 0.5 * FIXED_INPUT_GAIN);

            let fb = self.feedback_smoother.next_sample();
            let damp1 = self.damping_smoother.next_sample();
            let damp2 = 1.0 - damp1;
            let width = self.width_smoother.next_sample();
            let mix = self.mix_smoother.next_sample();

            let mut out_l = 0.0_f32;
            let mut out_r = 0.0_f32;
            for comb in &mut self.combs_l {
                out_l += comb.process(tank_in, fb, damp1, damp2);
            }
            for comb in &mut self.combs_r {
                out_r += comb.process(tank_in, fb, damp1, damp2);
            }

            for allpass in &mut self.allpasses_l {
                out_l = allpass.process(out_l);
            }
            for allpass in &mut self.allpasses_r {
                out_r = allpass.process(out_r);
            }

            let wet1 = 0.5 * (1.0 + width);
            let wet2 = 0.5 * (1.0 - width);
            let wet = [
                sanitize_reverb_sample(out_l * wet1 + out_r * wet2),
                sanitize_reverb_sample(out_r * wet1 + out_l * wet2),
            ];

            let mixed = if mix <= 0.0 && self.mix_smoother.is_settled() {
                dry
            } else {
                [
                    dry[0] * (1.0 - mix) + wet[0] * mix,
                    dry[1] * (1.0 - mix) + wet[1] * mix,
                ]
            };

            let g = self.enable_gain.next_sample();
            let w = self.wet_mix.next_sample();
            let out = if w >= 1.0 && g >= 1.0 {
                mixed
            } else {
                crossfade_wet_dry(dry, mixed, w, g)
            };
            output[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
        }

        self.low_cut_hpf.flush_denormals(DENORMAL_THRESHOLD);

        if self.needs_state_reset
            && ((!enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0)
                || (bypass && self.wet_mix.is_settled() && self.wet_mix.current <= 0.0))
        {
            self.reset_dsp_state();
            self.needs_state_reset = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_clean_state(rev: &ReverbProcessor) {
        let is_clean = |x: f32| x.is_finite() && (x == 0.0 || x.abs() >= DENORMAL_THRESHOLD);
        assert!(
            rev.pre_delay_ring
                .iter()
                .all(|f| is_clean(f[0]) && is_clean(f[1]))
        );
        for comb in rev.combs_l.iter().chain(rev.combs_r.iter()) {
            assert!(
                is_clean(comb.filter_store),
                "dirty filter_store: {}",
                comb.filter_store
            );
            assert!(
                comb.buffer.iter().all(|&x| is_clean(x)),
                "dirty comb buffer"
            );
        }
        for ap in rev.allpasses_l.iter().chain(rev.allpasses_r.iter()) {
            assert!(
                ap.buffer.iter().all(|&x| is_clean(x)),
                "dirty allpass buffer"
            );
        }
        assert!(rev.low_cut_hpf.is_clean_state(DENORMAL_THRESHOLD));
    }

    #[test]
    fn internal_state_never_retains_non_finite_or_denormals() {
        let mut params = BTreeMap::new();
        params.insert("room_size".to_string(), toml::Value::Float(0.95));
        params.insert("damping".to_string(), toml::Value::Float(0.2));
        params.insert("mix_pct".to_string(), toml::Value::Float(100.0));
        let mut rev = ReverbProcessor::from_params(&params, 48_000);

        let poison = [
            [f32::NAN, f32::INFINITY],
            [f32::NEG_INFINITY, 1.0e-30],
            [1.0e-22, -1.0e-28],
            [1.0, 1.0],
        ];
        let mut out = [[0.0_f32; 2]; 4];
        rev.process_block(&poison, &mut out, true, false);
        assert_clean_state(&rev);

        let silence = [[0.0_f32; 2]; 256];
        let mut buf = [[0.0_f32; 2]; 256];
        for _ in 0..20 {
            rev.process_block(&silence, &mut buf, true, false);
            assert_clean_state(&rev);
        }

        rev.reset_dsp_state();
        assert_eq!(rev.pre_delay_write_pos, 0);
        assert!(rev.pre_delay_ring.iter().all(|f| *f == [0.0, 0.0]));
        assert!(
            rev.combs_l
                .iter()
                .all(|c| c.pos == 0 && c.filter_store == 0.0)
        );
        assert!(
            rev.combs_r
                .iter()
                .all(|c| c.pos == 0 && c.filter_store == 0.0)
        );
        assert!(rev.allpasses_l.iter().all(|a| a.pos == 0));
        assert!(rev.allpasses_r.iter().all(|a| a.pos == 0));
    }
}
