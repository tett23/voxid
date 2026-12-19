//! Real-time zero-allocation binaural spatialization processor (ADR 0064).

use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::sync::OnceLock;

use crate::config::{
    BINAURAL_MAX_AZIMUTH_DEG, BINAURAL_MAX_DISTANCE_M, BINAURAL_MAX_ELEVATION_DEG,
    BINAURAL_MIN_AZIMUTH_DEG, BINAURAL_MIN_DISTANCE_M, BINAURAL_MIN_ELEVATION_DEG,
    BINAURAL_REF_DISTANCE_M, BinauralMode, effective_binaural_azimuth_deg, wrap_azimuth_deg,
};
use crate::engine::compiled_graph::{BiquadKind, BiquadState, GraphNodeParamKey, sanitize_sample};
use crate::engine::smoothing::{SmoothedParam, crossfade_wet_dry, smoothing_samples_for_rate};
use crate::mixer::StereoFrame;

/// Maximum ring-buffer length in samples for fractional ITD interpolation.
pub const MAX_BINAURAL_DELAY_SAMPLES: usize = 512;
/// Minimum-phase FIR tap count for the built-in HRIR table.
pub const HRIR_TAPS: usize = 64;
/// Number of azimuth grid points (`0°..=180°` in `15°` steps).
pub const HRIR_AZIMUTH_POINTS: usize = 13;
/// Number of elevation grid points (`-90°, -45°, 0°, +45°, +90°`).
pub const HRIR_ELEVATION_POINTS: usize = 5;

const HEAD_RADIUS_M: f32 = 0.0875;
const SPEED_OF_SOUND_MPS: f32 = 343.0;
const BASE_HRIR_SAMPLE_RATE_HZ: u32 = 48_000;
const DEFAULT_SMOOTH_TIME_S: f32 = 0.005;

/// Single grid entry storing minimum-phase ipsi/contra HRIR taps and pure ITD.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HrirGridPoint {
    pub ipsi_taps: [f32; HRIR_TAPS],
    pub contra_taps: [f32; HRIR_TAPS],
    pub itd_seconds: f32,
}

/// Built-in or externally loaded symmetric HRIR table (ADR 0064).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HrirTable {
    pub sample_rate_hz: u32,
    pub grid: [[HrirGridPoint; HRIR_AZIMUTH_POINTS]; HRIR_ELEVATION_POINTS],
}

impl HrirTable {
    /// Returns the built-in 48 kHz minimum-phase HRIR table.
    #[must_use]
    pub fn builtin_48khz() -> Self {
        static TABLE: OnceLock<HrirTable> = OnceLock::new();
        *TABLE.get_or_init(build_builtin_48khz_hrir_table)
    }

    /// Returns a table resampled to `sample_rate_hz` (off the audio thread).
    #[must_use]
    pub fn for_sample_rate(sample_rate_hz: u32) -> Self {
        let sr = sample_rate_hz.max(8_000);
        let base = Self::builtin_48khz();
        if sr == BASE_HRIR_SAMPLE_RATE_HZ {
            return base;
        }
        resample_hrir_table(&base, sr)
    }
}

/// Real-time zero-allocation binaural panner processor (`ItdIld` & `Hrtf`).
#[derive(Debug, Clone, PartialEq)]
pub struct BinauralPannerProcessor {
    sample_rate_hz: u32,
    mode: BinauralMode,
    azimuth_deg: f32,
    elevation_deg: f32,
    distance_m: f32,
    reference_yaw_deg: f32,
    hrir_table: HrirTable,
    // Smoothed current and target values
    current_delay_l: f32,
    target_delay_l: f32,
    current_delay_r: f32,
    target_delay_r: f32,
    current_gain_l: f32,
    target_gain_l: f32,
    current_gain_r: f32,
    target_gain_r: f32,
    smooth_coeff: f32,
    // Fixed-size delay ring buffers (RT zero-alloc)
    delay_ring_l: [f32; MAX_BINAURAL_DELAY_SAMPLES],
    delay_ring_r: [f32; MAX_BINAURAL_DELAY_SAMPLES],
    delay_write_pos: usize,
    // Minimum-phase HRIR FIR convolution state
    hrir_history: [f32; HRIR_TAPS],
    hrir_write_pos: usize,
    hrir_taps_l: [f32; HRIR_TAPS],
    hrir_taps_r: [f32; HRIR_TAPS],
    // Air absorption (1st-order LPF), proximity effect (low shelf), ILD shadow & rear shelf
    air_lpf_z1: [f32; 2],
    air_lpf_alpha: f32,
    proximity_shelf: BiquadState,
    ild_shadow_l: BiquadState,
    ild_shadow_r: BiquadState,
    rear_pinna_shelf: BiquadState,
    // Click-free enable/bypass transition state (ADR 0133)
    ramp_samples: usize,
    last_enabled: bool,
    last_bypass: bool,
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    needs_state_reset: bool,
}

impl BinauralPannerProcessor {
    /// Returns the maximum ITD delay in samples for latency accounting (ADR 0108).
    #[must_use]
    pub fn latency_samples(&self) -> usize {
        self.target_delay_l
            .max(self.target_delay_r)
            .round()
            .max(0.0) as usize
    }

    /// Creates a new processor from node config parameters (called during graph compilation).
    #[must_use]
    pub fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self {
        let sr = sample_rate_hz.max(8_000);
        let azimuth_deg = param_f32(params.get("azimuth_deg"))
            .map(wrap_azimuth_deg)
            .unwrap_or(0.0);
        let elevation_deg = param_f32(params.get("elevation_deg"))
            .unwrap_or(0.0)
            .clamp(BINAURAL_MIN_ELEVATION_DEG, BINAURAL_MAX_ELEVATION_DEG);
        let distance_m = param_f32(params.get("distance_m"))
            .unwrap_or(BINAURAL_REF_DISTANCE_M)
            .clamp(BINAURAL_MIN_DISTANCE_M, BINAURAL_MAX_DISTANCE_M);
        let reference_yaw_deg = param_f32(params.get("reference_yaw_deg"))
            .map(wrap_azimuth_deg)
            .unwrap_or(0.0);
        let mode = match params.get("binaural_mode") {
            Some(toml::Value::String(s)) => BinauralMode::parse(s).unwrap_or(BinauralMode::ItdIld),
            Some(val) => param_f32(Some(val))
                .map(BinauralMode::from_param_f32)
                .unwrap_or(BinauralMode::ItdIld),
            None => BinauralMode::ItdIld,
        };

        let smooth_coeff = 1.0 - (-1.0 / (DEFAULT_SMOOTH_TIME_S * sr as f32)).exp();
        let hrir_table = HrirTable::for_sample_rate(sr);

        let mut proc = Self {
            sample_rate_hz: sr,
            mode,
            azimuth_deg,
            elevation_deg,
            distance_m,
            reference_yaw_deg,
            hrir_table,
            current_delay_l: 0.0,
            target_delay_l: 0.0,
            current_delay_r: 0.0,
            target_delay_r: 0.0,
            current_gain_l: 1.0,
            target_gain_l: 1.0,
            current_gain_r: 1.0,
            target_gain_r: 1.0,
            smooth_coeff: smooth_coeff.clamp(0.0001, 1.0),
            delay_ring_l: [0.0; MAX_BINAURAL_DELAY_SAMPLES],
            delay_ring_r: [0.0; MAX_BINAURAL_DELAY_SAMPLES],
            delay_write_pos: 0,
            hrir_history: [0.0; HRIR_TAPS],
            hrir_write_pos: 0,
            hrir_taps_l: [0.0; HRIR_TAPS],
            hrir_taps_r: [0.0; HRIR_TAPS],
            air_lpf_z1: [0.0; 2],
            air_lpf_alpha: 1.0,
            proximity_shelf: BiquadState::default(),
            ild_shadow_l: BiquadState::default(),
            ild_shadow_r: BiquadState::default(),
            rear_pinna_shelf: BiquadState::default(),
            ramp_samples: smoothing_samples_for_rate(sr),
            last_enabled: true,
            last_bypass: false,
            enable_gain: SmoothedParam::new(1.0),
            wet_mix: SmoothedParam::new(1.0),
            needs_state_reset: false,
        };
        proc.recompute_targets();
        proc.snap_smoothed_to_targets();
        proc
    }

    /// Applies a live parameter update without heap allocation.
    pub fn set_param(&mut self, key: GraphNodeParamKey, value: f32) {
        match key {
            GraphNodeParamKey::AzimuthDeg => {
                if value.is_finite() {
                    self.azimuth_deg = wrap_azimuth_deg(
                        value.clamp(BINAURAL_MIN_AZIMUTH_DEG, BINAURAL_MAX_AZIMUTH_DEG),
                    );
                }
            }
            GraphNodeParamKey::ElevationDeg => {
                if value.is_finite() {
                    self.elevation_deg =
                        value.clamp(BINAURAL_MIN_ELEVATION_DEG, BINAURAL_MAX_ELEVATION_DEG);
                }
            }
            GraphNodeParamKey::DistanceM => {
                if value.is_finite() {
                    self.distance_m = value.clamp(BINAURAL_MIN_DISTANCE_M, BINAURAL_MAX_DISTANCE_M);
                }
            }
            GraphNodeParamKey::ReferenceYawDeg => {
                if value.is_finite() {
                    self.reference_yaw_deg = wrap_azimuth_deg(
                        value.clamp(BINAURAL_MIN_AZIMUTH_DEG, BINAURAL_MAX_AZIMUTH_DEG),
                    );
                }
            }
            GraphNodeParamKey::BinauralMode => {
                if value.is_finite() {
                    self.mode = BinauralMode::from_param_f32(value);
                }
            }
            _ => return,
        }
        self.recompute_targets();
    }

    /// Synchronizes initial enable/bypass smoothing state without a ramp (for graph compilation).
    pub fn sync_enable_bypass_state(&mut self, enabled: bool, bypass: bool) {
        self.last_enabled = enabled;
        self.last_bypass = bypass;
        self.enable_gain = SmoothedParam::new(if enabled { 1.0 } else { 0.0 });
        self.wet_mix = SmoothedParam::new(if bypass { 0.0 } else { 1.0 });
        self.needs_state_reset = false;
    }

    /// Resets delay lines, HRIR history, and filter states to zero.
    pub fn reset_dsp_state(&mut self) {
        self.delay_ring_l.fill(0.0);
        self.delay_ring_r.fill(0.0);
        self.delay_write_pos = 0;
        self.hrir_history.fill(0.0);
        self.hrir_write_pos = 0;
        self.air_lpf_z1 = [0.0; 2];
        self.proximity_shelf.reset_state();
        self.ild_shadow_l.reset_state();
        self.ild_shadow_r.reset_state();
        self.rear_pinna_shelf.reset_state();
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

        let coeff = self.smooth_coeff;
        let air_alpha = self.air_lpf_alpha;

        for i in 0..n {
            let in_l = sanitize_sample(input[i][0]);
            let in_r = sanitize_sample(input[i][1]);
            let mono = 0.5 * (in_l + in_r);

            self.current_delay_l += coeff * (self.target_delay_l - self.current_delay_l);
            self.current_delay_r += coeff * (self.target_delay_r - self.current_delay_r);
            self.current_gain_l += coeff * (self.target_gain_l - self.current_gain_l);
            self.current_gain_r += coeff * (self.target_gain_r - self.current_gain_r);

            let (pre_delay_l, pre_delay_r) = match self.mode {
                BinauralMode::ItdIld => {
                    let rear = self.rear_pinna_shelf.process_sample(0, mono);
                    let l = self.ild_shadow_l.process_sample(0, rear);
                    let r = self.ild_shadow_r.process_sample(0, rear);
                    (l, r)
                }
                BinauralMode::Hrtf => {
                    self.hrir_history[self.hrir_write_pos] = mono;
                    let mut acc_l = 0.0_f32;
                    let mut acc_r = 0.0_f32;
                    let mut idx = self.hrir_write_pos;
                    for tap in 0..HRIR_TAPS {
                        let sample = self.hrir_history[idx];
                        acc_l += self.hrir_taps_l[tap] * sample;
                        acc_r += self.hrir_taps_r[tap] * sample;
                        idx = if idx == 0 { HRIR_TAPS - 1 } else { idx - 1 };
                    }
                    self.hrir_write_pos = (self.hrir_write_pos + 1) % HRIR_TAPS;
                    (acc_l, acc_r)
                }
            };

            self.delay_ring_l[self.delay_write_pos] = sanitize_sample(pre_delay_l);
            self.delay_ring_r[self.delay_write_pos] = sanitize_sample(pre_delay_r);

            let delayed_l = read_lagrange_4pt(
                &self.delay_ring_l,
                self.delay_write_pos,
                1.0 + self.current_delay_l,
            );
            let delayed_r = read_lagrange_4pt(
                &self.delay_ring_r,
                self.delay_write_pos,
                1.0 + self.current_delay_r,
            );
            self.delay_write_pos = (self.delay_write_pos + 1) % MAX_BINAURAL_DELAY_SAMPLES;

            let gained_l = delayed_l * self.current_gain_l;
            let gained_r = delayed_r * self.current_gain_r;

            let prox = self.proximity_shelf.process_frame([gained_l, gained_r]);

            self.air_lpf_z1[0] =
                sanitize_sample(self.air_lpf_z1[0] + air_alpha * (prox[0] - self.air_lpf_z1[0]));
            self.air_lpf_z1[1] =
                sanitize_sample(self.air_lpf_z1[1] + air_alpha * (prox[1] - self.air_lpf_z1[1]));

            let wet = [
                sanitize_sample(self.air_lpf_z1[0]),
                sanitize_sample(self.air_lpf_z1[1]),
            ];
            let g = self.enable_gain.next_sample();
            let w = self.wet_mix.next_sample();
            let out = crossfade_wet_dry([in_l, in_r], wet, w, g);
            output[i] = [sanitize_sample(out[0]), sanitize_sample(out[1])];
        }

        if self.needs_state_reset
            && ((!enabled && self.enable_gain.is_settled() && self.enable_gain.current <= 0.0)
                || (bypass && self.wet_mix.is_settled() && self.wet_mix.current <= 0.0))
        {
            self.reset_dsp_state();
            self.needs_state_reset = false;
        }
    }

    fn snap_smoothed_to_targets(&mut self) {
        self.current_delay_l = self.target_delay_l;
        self.current_delay_r = self.target_delay_r;
        self.current_gain_l = self.target_gain_l;
        self.current_gain_r = self.target_gain_r;
    }

    fn recompute_targets(&mut self) {
        let sr = self.sample_rate_hz as f32;
        let eff_az = effective_binaural_azimuth_deg(self.azimuth_deg, self.reference_yaw_deg);
        let az_rad = eff_az * (PI / 180.0);
        let elev_rad = self.elevation_deg * (PI / 180.0);

        let sin_az = az_rad.sin();
        let cos_az = az_rad.cos();
        let cos_elev = elev_rad.cos().max(0.0);

        // Lateral incidence angle theta in [0, pi/2]
        let lateral_proj = (sin_az.abs() * cos_elev).clamp(0.0, 1.0);
        let theta = lateral_proj.asin();
        let u = lateral_proj; // sin(theta) in [0, 1]
        let rear_factor = (-cos_az).max(0.0) * cos_elev;

        // Common distance model
        let dist = self
            .distance_m
            .clamp(BINAURAL_MIN_DISTANCE_M, BINAURAL_MAX_DISTANCE_M);
        let dist_gain = (BINAURAL_REF_DISTANCE_M / dist).min(2.0);
        let proximity_p = ((1.0 - dist) / (1.0 - BINAURAL_MIN_DISTANCE_M)).clamp(0.0, 1.0);
        self.proximity_shelf.set_coefficients(
            BiquadKind::LowShelf,
            150.0,
            0.707,
            4.0 * proximity_p,
            sr,
        );

        self.air_lpf_alpha = if dist <= BINAURAL_REF_DISTANCE_M {
            1.0
        } else {
            let fc = (20_000.0 / (1.0 + 0.15 * (dist - 1.0))).clamp(2_500.0, 20_000.0);
            (1.0 - (-2.0 * PI * fc / sr).exp()).clamp(0.001, 1.0)
        };

        // Rear pinna shelf (used in ItdIld mode)
        self.rear_pinna_shelf.set_coefficients(
            BiquadKind::HighShelf,
            4_500.0,
            0.707,
            -3.0 * rear_factor,
            sr,
        );

        let max_delay_samples = (MAX_BINAURAL_DELAY_SAMPLES - 4) as f32;

        match self.mode {
            BinauralMode::ItdIld => {
                let itd_sec = (HEAD_RADIUS_M / SPEED_OF_SOUND_MPS) * (theta + theta.sin());
                let itd_samples = (itd_sec * sr).clamp(0.0, max_delay_samples);

                let (delay_l, delay_r, shelf_l_db, shelf_r_db, broad_l_db, broad_r_db) =
                    if sin_az > 1e-6 {
                        // Source on the right -> left ear is contralateral
                        (itd_samples, 0.0, -12.0 * u, 0.0, -4.0 * u, 1.5 * u)
                    } else if sin_az < -1e-6 {
                        // Source on the left -> right ear is contralateral
                        (0.0, itd_samples, 0.0, -12.0 * u, 1.5 * u, -4.0 * u)
                    } else {
                        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
                    };

                self.target_delay_l = delay_l;
                self.target_delay_r = delay_r;
                self.ild_shadow_l.set_coefficients(
                    BiquadKind::HighShelf,
                    1_800.0,
                    0.707,
                    shelf_l_db,
                    sr,
                );
                self.ild_shadow_r.set_coefficients(
                    BiquadKind::HighShelf,
                    1_800.0,
                    0.707,
                    shelf_r_db,
                    sr,
                );
                self.target_gain_l = db_to_linear(broad_l_db) * dist_gain;
                self.target_gain_r = db_to_linear(broad_r_db) * dist_gain;
            }
            BinauralMode::Hrtf => {
                let (ipsi_taps, contra_taps, itd_sec) =
                    interpolate_hrir_grid(&self.hrir_table, eff_az.abs(), self.elevation_deg);
                let itd_samples = (itd_sec * sr).clamp(0.0, max_delay_samples);

                if sin_az > 1e-6 {
                    // Source on the right -> right is ipsi, left is contra
                    self.hrir_taps_l = contra_taps;
                    self.hrir_taps_r = ipsi_taps;
                    self.target_delay_l = itd_samples;
                    self.target_delay_r = 0.0;
                } else if sin_az < -1e-6 {
                    // Source on the left -> left is ipsi, right is contra
                    self.hrir_taps_l = ipsi_taps;
                    self.hrir_taps_r = contra_taps;
                    self.target_delay_l = 0.0;
                    self.target_delay_r = itd_samples;
                } else {
                    // Median plane (front, back, zenith, nadir): strictly symmetric
                    self.hrir_taps_l = ipsi_taps;
                    self.hrir_taps_r = ipsi_taps;
                    self.target_delay_l = 0.0;
                    self.target_delay_r = 0.0;
                }

                self.target_gain_l = dist_gain;
                self.target_gain_r = dist_gain;
            }
        }
    }
}

#[inline]
fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

#[inline]
fn read_lagrange_4pt(
    ring: &[f32; MAX_BINAURAL_DELAY_SAMPLES],
    write_pos: usize,
    delay: f32,
) -> f32 {
    let max_d = (MAX_BINAURAL_DELAY_SAMPLES - 3) as f32;
    let d = delay.clamp(1.0, max_d);
    let n = d.floor() as usize;
    let mu = d - n as f32;

    let idx = |offset: isize| -> usize {
        ((write_pos as isize - offset).rem_euclid(MAX_BINAURAL_DELAY_SAMPLES as isize)) as usize
    };

    let x_m1 = ring[idx(n as isize - 1)];
    let x_0 = ring[idx(n as isize)];
    let x_1 = ring[idx(n as isize + 1)];
    let x_2 = ring[idx(n as isize + 2)];

    let w_m1 = -mu * (mu - 1.0) * (mu - 2.0) / 6.0;
    let w_0 = (mu + 1.0) * (mu - 1.0) * (mu - 2.0) / 2.0;
    let w_1 = -(mu + 1.0) * mu * (mu - 2.0) / 2.0;
    let w_2 = (mu + 1.0) * mu * (mu - 1.0) / 6.0;

    w_m1 * x_m1 + w_0 * x_0 + w_1 * x_1 + w_2 * x_2
}

fn interpolate_hrir_grid(
    table: &HrirTable,
    abs_az_deg: f32,
    elev_deg: f32,
) -> ([f32; HRIR_TAPS], [f32; HRIR_TAPS], f32) {
    let az = abs_az_deg.clamp(0.0, 180.0);
    let elev = elev_deg.clamp(BINAURAL_MIN_ELEVATION_DEG, BINAURAL_MAX_ELEVATION_DEG);

    let az_pos = az / 15.0;
    let az_i0 = (az_pos.floor() as usize).min(HRIR_AZIMUTH_POINTS - 2);
    let az_i1 = az_i0 + 1;
    let az_t = (az_pos - az_i0 as f32).clamp(0.0, 1.0);

    let elev_pos = (elev + 90.0) / 45.0;
    let el_i0 = (elev_pos.floor() as usize).min(HRIR_ELEVATION_POINTS - 2);
    let el_i1 = el_i0 + 1;
    let el_t = (elev_pos - el_i0 as f32).clamp(0.0, 1.0);

    let p00 = &table.grid[el_i0][az_i0];
    let p01 = &table.grid[el_i0][az_i1];
    let p10 = &table.grid[el_i1][az_i0];
    let p11 = &table.grid[el_i1][az_i1];

    let w00 = (1.0 - el_t) * (1.0 - az_t);
    let w01 = (1.0 - el_t) * az_t;
    let w10 = el_t * (1.0 - az_t);
    let w11 = el_t * az_t;

    let mut ipsi = [0.0_f32; HRIR_TAPS];
    let mut contra = [0.0_f32; HRIR_TAPS];
    for k in 0..HRIR_TAPS {
        ipsi[k] = w00 * p00.ipsi_taps[k]
            + w01 * p01.ipsi_taps[k]
            + w10 * p10.ipsi_taps[k]
            + w11 * p11.ipsi_taps[k];
        contra[k] = w00 * p00.contra_taps[k]
            + w01 * p01.contra_taps[k]
            + w10 * p10.contra_taps[k]
            + w11 * p11.contra_taps[k];
    }
    let itd = w00 * p00.itd_seconds
        + w01 * p01.itd_seconds
        + w10 * p10.itd_seconds
        + w11 * p11.itd_seconds;

    (ipsi, contra, itd)
}

fn build_builtin_48khz_hrir_table() -> HrirTable {
    let empty_point = HrirGridPoint {
        ipsi_taps: [0.0; HRIR_TAPS],
        contra_taps: [0.0; HRIR_TAPS],
        itd_seconds: 0.0,
    };
    let mut grid = [[empty_point; HRIR_AZIMUTH_POINTS]; HRIR_ELEVATION_POINTS];

    for (el_idx, row) in grid.iter_mut().enumerate() {
        let elev_deg = -90.0 + (el_idx as f32) * 45.0;
        let elev_rad = elev_deg * (PI / 180.0);
        let cos_elev = elev_rad.cos().max(0.0);
        let sin_elev = elev_rad.sin();

        for (az_idx, cell) in row.iter_mut().enumerate() {
            let az_deg = (az_idx as f32) * 15.0;
            let az_rad = az_deg * (PI / 180.0);
            let sin_az = az_rad.sin().abs();
            let cos_az = az_rad.cos();

            let lateral = (sin_az * cos_elev).clamp(0.0, 1.0);
            let theta = lateral.asin();
            let itd_seconds = (HEAD_RADIUS_M / SPEED_OF_SOUND_MPS) * (theta + theta.sin());
            let rear_factor = (-cos_az).max(0.0) * cos_elev;

            let ipsi_taps = synthesize_min_phase_hrir(lateral, rear_factor, sin_elev, false);
            let contra_taps = if lateral < 1e-6 {
                ipsi_taps
            } else {
                synthesize_min_phase_hrir(lateral, rear_factor, sin_elev, true)
            };

            *cell = HrirGridPoint {
                ipsi_taps,
                contra_taps,
                itd_seconds,
            };
        }
    }

    HrirTable {
        sample_rate_hz: BASE_HRIR_SAMPLE_RATE_HZ,
        grid,
    }
}

/// Synthesizes a 64-tap minimum-phase FIR impulse response from a perceptual magnitude spectrum.
fn synthesize_min_phase_hrir(
    lateral: f32,
    rear_factor: f32,
    sin_elev: f32,
    is_contra: bool,
) -> [f32; HRIR_TAPS] {
    const N: usize = HRIR_TAPS;
    let sr = BASE_HRIR_SAMPLE_RATE_HZ as f64;
    let mut mag = [1.0_f64; N];

    for (k, m) in mag.iter_mut().enumerate() {
        let bin = if k <= N / 2 { k } else { N - k };
        let freq = (bin as f64 / N as f64) * sr;

        // Pinna elevation cue: overhead is slightly brighter, below is slightly darker
        let elev_db = (sin_elev as f64) * 2.0 * smoothstep(2_000.0, 9_000.0, freq);
        // Rear pinna attenuation above ~4.5 kHz
        let rear_db = -(rear_factor as f64) * 3.0 * smoothstep(3_000.0, 8_000.0, freq);
        // Mild pinna notch around 8 kHz that deepens slightly in front/low elevations
        let notch_center = 7_500.0 + 1_200.0 * (sin_elev as f64);
        let notch_depth = -2.5 * (1.0 - 0.5 * (sin_elev as f64).max(0.0));
        let notch_db =
            notch_depth * (-(freq - notch_center).powi(2) / (2.0 * 1_200.0_f64.powi(2))).exp();

        let side_db = if is_contra {
            // Contralateral head shadow: broadband diffraction loss + high-frequency rolloff
            let hf_shadow = -12.0 * (lateral as f64) * smoothstep(1_200.0, 6_000.0, freq);
            let broadband = -3.5 * (lateral as f64);
            hf_shadow + broadband
        } else {
            // Ipsilateral slight pinna reflection boost
            1.2 * (lateral as f64) * smoothstep(1_500.0, 5_000.0, freq)
        };

        let total_db = elev_db + rear_db + notch_db + side_db;
        *m = 10.0_f64.powf(total_db / 20.0).max(1e-4);
    }

    // Real cepstrum method for minimum-phase reconstruction
    let log_mag = mag.map(f64::ln);

    // IDFT of log_mag -> real cepstrum
    let mut cepstrum = [0.0_f64; N];
    for (n, cep) in cepstrum.iter_mut().enumerate() {
        let mut sum = 0.0_f64;
        for (k, &lm) in log_mag.iter().enumerate() {
            let angle = 2.0 * std::f64::consts::PI * (k as f64) * (n as f64) / (N as f64);
            sum += lm * angle.cos();
        }
        *cep = sum / (N as f64);
    }

    // Fold causal cepstrum window: l[0]=1, l[1..N/2]=2, l[N/2]=1, l[N/2+1..]=0
    let mut causal_cep = [0.0_f64; N];
    causal_cep[0] = cepstrum[0];
    for (dst, &src) in causal_cep[1..(N / 2)].iter_mut().zip(&cepstrum[1..(N / 2)]) {
        *dst = 2.0 * src;
    }
    causal_cep[N / 2] = cepstrum[N / 2];

    // DFT of causal_cep -> complex log spectrum -> exp -> IDFT -> min-phase impulse
    let mut spec_re = [0.0_f64; N];
    let mut spec_im = [0.0_f64; N];
    for k in 0..N {
        let mut re = 0.0_f64;
        let mut im = 0.0_f64;
        for (n, &cc) in causal_cep.iter().enumerate() {
            let angle = 2.0 * std::f64::consts::PI * (k as f64) * (n as f64) / (N as f64);
            re += cc * angle.cos();
            im -= cc * angle.sin();
        }
        let exp_re = re.exp();
        spec_re[k] = exp_re * im.cos();
        spec_im[k] = exp_re * im.sin();
    }

    let mut taps = [0.0_f32; HRIR_TAPS];
    for (n, tap) in taps.iter_mut().enumerate() {
        let mut sum = 0.0_f64;
        for k in 0..N {
            let angle = 2.0 * std::f64::consts::PI * (k as f64) * (n as f64) / (N as f64);
            sum += spec_re[k] * angle.cos() - spec_im[k] * angle.sin();
        }
        // Smooth cosine taper on the last 8 taps
        let taper = if n >= N - 8 {
            let t = (N - 1 - n) as f64 / 8.0;
            0.5 * (1.0 - (std::f64::consts::PI * t).cos())
        } else {
            1.0
        };
        *tap = ((sum / (N as f64)) * taper) as f32;
    }

    taps
}

#[inline]
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn resample_hrir_table(base: &HrirTable, target_sr: u32) -> HrirTable {
    let ratio = (BASE_HRIR_SAMPLE_RATE_HZ as f32) / (target_sr as f32);
    let empty_point = HrirGridPoint {
        ipsi_taps: [0.0; HRIR_TAPS],
        contra_taps: [0.0; HRIR_TAPS],
        itd_seconds: 0.0,
    };
    let mut grid = [[empty_point; HRIR_AZIMUTH_POINTS]; HRIR_ELEVATION_POINTS];

    for el in 0..HRIR_ELEVATION_POINTS {
        for az in 0..HRIR_AZIMUTH_POINTS {
            let src = &base.grid[el][az];
            let mut ipsi = [0.0_f32; HRIR_TAPS];
            let mut contra = [0.0_f32; HRIR_TAPS];
            for k in 0..HRIR_TAPS {
                let src_pos = (k as f32) * ratio;
                ipsi[k] = sample_linear(&src.ipsi_taps, src_pos) * ratio;
                contra[k] = sample_linear(&src.contra_taps, src_pos) * ratio;
            }
            grid[el][az] = HrirGridPoint {
                ipsi_taps: ipsi,
                contra_taps: contra,
                itd_seconds: src.itd_seconds,
            };
        }
    }

    HrirTable {
        sample_rate_hz: target_sr,
        grid,
    }
}

#[inline]
fn sample_linear(taps: &[f32; HRIR_TAPS], pos: f32) -> f32 {
    if pos < 0.0 || pos >= (HRIR_TAPS - 1) as f32 {
        return 0.0;
    }
    let i0 = pos.floor() as usize;
    let frac = pos - i0 as f32;
    taps[i0] * (1.0 - frac) + taps[i0 + 1] * frac
}

fn param_f32(val: Option<&toml::Value>) -> Option<f32> {
    match val {
        Some(toml::Value::Float(f)) if f.is_finite() => Some(*f as f32),
        Some(toml::Value::Integer(i)) => Some(*i as f32),
        _ => None,
    }
}
