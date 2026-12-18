//! Real-time zero-allocation howling detection and automatic protection (ADR 0021).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use crate::config::{HowlingGuardConfig, HowlingProtectionMode};
use crate::engine::smoothing::{SmoothedParam, smoothing_samples_for_rate};
use crate::metering::linear_to_dbfs;
use crate::mixer::{StereoFrame, db_to_linear};

const MIN_NARROWBAND_HZ: f32 = 60.0;
const ZCR_TOLERANCE_RATIO: f32 = 0.15;
const ATTACK_TIME_SEC: f32 = 0.002;
const RELEASE_TIME_SEC: f32 = 0.020;

/// Lock-free telemetry snapshot written by the audio thread and read by control/UI threads.
#[derive(Debug)]
pub struct HowlingGuardTelemetry {
    mode: AtomicU8,
    tripped: AtomicBool,
    current_attenuation_bits: AtomicU32,
}

impl HowlingGuardTelemetry {
    /// Creates a new telemetry instance initialized for `mode`.
    #[must_use]
    pub fn new(mode: HowlingProtectionMode) -> Self {
        Self {
            mode: AtomicU8::new(mode.to_u8()),
            tripped: AtomicBool::new(false),
            current_attenuation_bits: AtomicU32::new(0.0_f32.to_bits()),
        }
    }

    /// Returns the active [`HowlingProtectionMode`].
    #[must_use]
    pub fn mode(&self) -> HowlingProtectionMode {
        HowlingProtectionMode::from_u8(self.mode.load(Ordering::Relaxed))
    }

    /// Returns whether protection is currently tripped.
    #[must_use]
    pub fn tripped(&self) -> bool {
        self.tripped.load(Ordering::Relaxed)
    }

    /// Returns the current attenuation in dB (`0.0` when inactive).
    #[must_use]
    pub fn current_attenuation_db(&self) -> f32 {
        f32::from_bits(self.current_attenuation_bits.load(Ordering::Relaxed))
    }

    fn store(&self, mode: HowlingProtectionMode, tripped: bool, attenuation_db: f32) {
        self.mode.store(mode.to_u8(), Ordering::Relaxed);
        self.tripped.store(tripped, Ordering::Relaxed);
        self.current_attenuation_bits
            .store(attenuation_db.to_bits(), Ordering::Relaxed);
    }
}

/// Zero-allocation real-time howling detector and output/monitor protector.
#[derive(Debug)]
pub struct HowlingGuard {
    mode: HowlingProtectionMode,
    threshold_linear: f32,
    rms_threshold_linear: f32,
    sustain_samples: u64,
    attenuation_linear: f32,
    attenuation_db: f32,
    safety_ceiling_linear: f32,
    over_threshold_samples: u64,
    prev_zcr_hz: f32,
    prev_sample_mono: f32,
    tripped: bool,
    current_gain: f32,
    attack_coeff: f32,
    release_coeff: f32,
    gain_smoother: SmoothedParam,
    ramp_samples: usize,
    telemetry: Arc<HowlingGuardTelemetry>,
}

impl HowlingGuard {
    /// Builds a [`HowlingGuard`] from validated config and sample rate.
    #[must_use]
    pub fn new(config: &HowlingGuardConfig, sample_rate_hz: u32) -> Self {
        let sr = sample_rate_hz.max(1) as f32;
        let sustain_samples =
            ((u64::from(config.sustain_ms) * u64::from(sample_rate_hz.max(1))) / 1000).max(1);
        let attack_coeff = (1.0 - (-1.0 / (ATTACK_TIME_SEC * sr)).exp()).clamp(0.0, 1.0);
        let release_coeff = (1.0 - (-1.0 / (RELEASE_TIME_SEC * sr)).exp()).clamp(0.0, 1.0);

        Self {
            mode: config.mode,
            threshold_linear: db_to_linear(config.threshold_dbfs),
            rms_threshold_linear: db_to_linear(config.threshold_dbfs - 3.0),
            sustain_samples,
            attenuation_linear: db_to_linear(config.attenuation_db),
            attenuation_db: config.attenuation_db,
            safety_ceiling_linear: db_to_linear(config.safety_ceiling_dbfs),
            over_threshold_samples: 0,
            prev_zcr_hz: 0.0,
            prev_sample_mono: 0.0,
            tripped: false,
            current_gain: 1.0,
            attack_coeff,
            release_coeff,
            gain_smoother: SmoothedParam::new(1.0),
            ramp_samples: smoothing_samples_for_rate(sample_rate_hz.max(1)),
            telemetry: Arc::new(HowlingGuardTelemetry::new(config.mode)),
        }
    }

    /// Returns a shared handle to the lock-free telemetry.
    #[must_use]
    pub fn telemetry(&self) -> Arc<HowlingGuardTelemetry> {
        Arc::clone(&self.telemetry)
    }

    /// Updates the protection mode immediately on the audio thread.
    pub fn set_mode(&mut self, mode: HowlingProtectionMode) {
        self.mode = mode;
        if mode == HowlingProtectionMode::Off {
            self.tripped = false;
            self.over_threshold_samples = 0;
            self.gain_smoother.set_target(1.0, self.ramp_samples);
        } else if mode == HowlingProtectionMode::AutoAttenuate && self.tripped {
            self.gain_smoother
                .set_target(self.attenuation_linear, self.ramp_samples);
        } else if mode == HowlingProtectionMode::AutoDisable && self.tripped {
            self.gain_smoother.set_target(0.0, self.ramp_samples);
        }
        self.publish_telemetry();
    }

    /// Clears a latched trip state on the audio thread.
    pub fn reset(&mut self) {
        self.tripped = false;
        self.over_threshold_samples = 0;
        self.gain_smoother.set_target(1.0, self.ramp_samples);
        self.publish_telemetry();
    }

    /// Processes final output buses and monitor buffer in-place without allocating.
    pub fn process(
        &mut self,
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
        sample_rate_hz: u32,
    ) {
        let n = frames.min(monitor.len());
        if n == 0 {
            self.publish_telemetry();
            return;
        }

        sanitize_buffers(outputs, monitor, n);

        if self.mode == HowlingProtectionMode::Off {
            self.tripped = false;
            self.over_threshold_samples = 0;
            self.apply_release_if_needed(outputs, monitor, n);
            self.publish_telemetry();
            return;
        }

        if !self.tripped {
            self.update_detection(outputs, monitor, n, sample_rate_hz);
            if self.tripped {
                let target = match self.mode {
                    HowlingProtectionMode::AutoDisable => 0.0,
                    HowlingProtectionMode::AutoAttenuate => self.attenuation_linear,
                    HowlingProtectionMode::Off => 1.0,
                };
                self.gain_smoother.set_target(target, self.ramp_samples);
            }
        }

        if self.tripped {
            match self.mode {
                HowlingProtectionMode::AutoDisable => {
                    if self.gain_smoother.is_settled() && self.gain_smoother.current <= 0.0 {
                        for out in outputs.iter_mut() {
                            let len = n.min(out.len());
                            out[..len].fill([0.0, 0.0]);
                        }
                        monitor[..n].fill([0.0, 0.0]);
                        self.current_gain = 0.0;
                    } else {
                        for f in 0..n {
                            let g = self.gain_smoother.next_sample().clamp(0.0, 1.0);
                            self.current_gain = g;
                            for out in outputs.iter_mut() {
                                if f < out.len() {
                                    out[f][0] *= g;
                                    out[f][1] *= g;
                                }
                            }
                            monitor[f][0] *= g;
                            monitor[f][1] *= g;
                        }
                    }
                }
                HowlingProtectionMode::AutoAttenuate => {
                    let ceiling = self.safety_ceiling_linear;
                    for f in 0..n {
                        let g = if !self.gain_smoother.is_settled() {
                            self.gain_smoother.next_sample().clamp(0.0, 1.0)
                        } else {
                            let next = self.current_gain
                                + (self.attenuation_linear - self.current_gain) * self.attack_coeff;
                            self.gain_smoother = SmoothedParam::new(next);
                            next
                        };
                        self.current_gain = g;
                        for out in outputs.iter_mut() {
                            if f < out.len() {
                                out[f][0] = (out[f][0] * g).clamp(-ceiling, ceiling);
                                out[f][1] = (out[f][1] * g).clamp(-ceiling, ceiling);
                            }
                        }
                        monitor[f][0] = (monitor[f][0] * g).clamp(-ceiling, ceiling);
                        monitor[f][1] = (monitor[f][1] * g).clamp(-ceiling, ceiling);
                    }
                }
                HowlingProtectionMode::Off => {}
            }
        } else {
            self.apply_release_if_needed(outputs, monitor, n);
        }

        self.publish_telemetry();
    }

    fn apply_release_if_needed(
        &mut self,
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        n: usize,
    ) {
        if self.gain_smoother.is_settled() && self.current_gain >= 0.9999 {
            self.current_gain = 1.0;
            self.gain_smoother = SmoothedParam::new(1.0);
            return;
        }
        for f in 0..n {
            let g = if !self.gain_smoother.is_settled() {
                self.gain_smoother.next_sample().clamp(0.0, 1.0)
            } else {
                let next = self.current_gain + (1.0 - self.current_gain) * self.release_coeff;
                self.gain_smoother = SmoothedParam::new(next);
                next
            };
            self.current_gain = g;
            for out in outputs.iter_mut() {
                if f < out.len() {
                    out[f][0] *= g;
                    out[f][1] *= g;
                }
            }
            monitor[f][0] *= g;
            monitor[f][1] *= g;
        }
    }

    fn update_detection(
        &mut self,
        outputs: &[&mut [StereoFrame]],
        monitor: &[StereoFrame],
        n: usize,
        sample_rate_hz: u32,
    ) {
        let mut peak = 0.0_f32;
        let mut sum_sq = 0.0_f32;
        let mut zero_crossings = 0_u32;

        for (f, mon_frame) in monitor.iter().enumerate().take(n) {
            let mut mono = 0.0_f32;
            let mut bus_count = 0_u32;
            for out in outputs.iter() {
                if f < out.len() {
                    let l = out[f][0];
                    let r = out[f][1];
                    peak = peak.max(l.abs()).max(r.abs());
                    mono += 0.5 * (l + r);
                    bus_count += 1;
                }
            }
            peak = peak.max(mon_frame[0].abs()).max(mon_frame[1].abs());
            if bus_count == 0 {
                mono = 0.5 * (mon_frame[0] + mon_frame[1]);
            }

            sum_sq += mono * mono;
            if (self.prev_sample_mono >= 0.0 && mono < 0.0)
                || (self.prev_sample_mono < 0.0 && mono >= 0.0)
            {
                zero_crossings = zero_crossings.saturating_add(1);
            }
            self.prev_sample_mono = mono;
        }

        let rms = (sum_sq / (n as f32)).sqrt();
        let sr = sample_rate_hz.max(1) as f32;
        let zcr_hz = (zero_crossings as f32 * sr) / (2.0 * n as f32);

        let narrowband = zcr_hz >= MIN_NARROWBAND_HZ
            && (self.prev_zcr_hz <= 0.0
                || (zcr_hz - self.prev_zcr_hz).abs() <= self.prev_zcr_hz * ZCR_TOLERANCE_RATIO);
        self.prev_zcr_hz = if self.prev_zcr_hz <= 0.0 {
            zcr_hz
        } else {
            self.prev_zcr_hz * 0.7 + zcr_hz * 0.3
        };

        let high_rms = rms >= self.rms_threshold_linear;
        if peak >= self.threshold_linear && (narrowband || high_rms) {
            self.over_threshold_samples = self.over_threshold_samples.saturating_add(n as u64);
            if self.over_threshold_samples >= self.sustain_samples {
                self.tripped = true;
            }
        } else {
            self.over_threshold_samples = self.over_threshold_samples.saturating_sub(n as u64);
        }
    }

    fn publish_telemetry(&self) {
        let atten_db = match self.mode {
            HowlingProtectionMode::Off => 0.0,
            HowlingProtectionMode::AutoDisable if self.tripped => -120.0,
            HowlingProtectionMode::AutoAttenuate if self.tripped => {
                if self.current_gain <= self.attenuation_linear * 1.002 {
                    self.attenuation_db
                } else {
                    linear_to_dbfs(self.current_gain).max(-120.0)
                }
            }
            _ => {
                if self.current_gain >= 0.9999 {
                    0.0
                } else {
                    linear_to_dbfs(self.current_gain).max(-120.0)
                }
            }
        };
        self.telemetry.store(self.mode, self.tripped, atten_db);
    }
}

fn sanitize_buffers(outputs: &mut [&mut [StereoFrame]], monitor: &mut [StereoFrame], n: usize) {
    for out in outputs.iter_mut() {
        let len = n.min(out.len());
        for frame in out[..len].iter_mut() {
            if !frame[0].is_finite() {
                frame[0] = 0.0;
            }
            if !frame[1].is_finite() {
                frame[1] = 0.0;
            }
        }
    }
    for frame in monitor[..n].iter_mut() {
        if !frame[0].is_finite() {
            frame[0] = 0.0;
        }
        if !frame[1].is_finite() {
            frame[1] = 0.0;
        }
    }
}
