//! Sample-accurate parameter smoothing to prevent zipper noise.

/// Default smoothing time constant in milliseconds (10 ms).
pub const DEFAULT_SMOOTHING_MS: f32 = 10.0;

/// Default smoothing ramp length at 48 kHz (480 samples).
pub const DEFAULT_SMOOTHING_SAMPLES: usize = 480;

/// Startup fade-in ramp duration in milliseconds (20 ms).
pub const STARTUP_FADE_MS: f32 = 20.0;

/// Startup fade-in ramp length at 48 kHz (960 samples).
pub const DEFAULT_STARTUP_FADE_SAMPLES: usize = 960;

/// Output ring boundary underrun fade-out and recovery fade-in duration in milliseconds (3.0 ms, ADR 0188).
pub const RING_BOUNDARY_FADE_MS: f32 = 3.0;

/// Sample-by-sample linear parameter smoother to avoid zipper noise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmoothedParam {
    pub current: f32,
    pub target: f32,
    pub step_per_sample: f32,
}

impl SmoothedParam {
    /// Creates a settled smoother at `initial`.
    #[must_use]
    pub const fn new(initial: f32) -> Self {
        Self {
            current: initial,
            target: initial,
            step_per_sample: 0.0,
        }
    }

    /// Sets a new target value reached linearly over `ramp_samples`.
    pub fn set_target(&mut self, target: f32, ramp_samples: usize) {
        let target = if target.is_finite() { target } else { 0.0 };
        if ramp_samples == 0 || (target - self.current).abs() <= f32::EPSILON {
            self.current = target;
            self.target = target;
            self.step_per_sample = 0.0;
        } else {
            self.target = target;
            self.step_per_sample = (target - self.current) / (ramp_samples as f32);
        }
    }

    /// Advances by one sample and returns the smoothed value.
    pub fn next_sample(&mut self) -> f32 {
        if self.step_per_sample == 0.0 {
            self.current = self.target;
            return self.current;
        }
        let next = self.current + self.step_per_sample;
        let reached = if self.step_per_sample > 0.0 {
            next >= self.target || (self.target - next).abs() < self.step_per_sample * 0.5
        } else {
            next <= self.target || (self.target - next).abs() < (-self.step_per_sample) * 0.5
        };
        if reached {
            self.current = self.target;
            self.step_per_sample = 0.0;
        } else {
            self.current = next;
        }
        self.current
    }

    /// Returns `true` when the smoother has reached its target.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.step_per_sample == 0.0 && (self.current - self.target).abs() <= f32::EPSILON
    }
}

/// Computes the number of smoothing samples for `sample_rate_hz`.
#[must_use]
pub fn smoothing_samples_for_rate(sample_rate_hz: u32) -> usize {
    ((sample_rate_hz as f32) * DEFAULT_SMOOTHING_MS / 1000.0)
        .round()
        .max(1.0) as usize
}

/// Computes the startup fade-in ramp length in samples for `sample_rate_hz`.
#[must_use]
pub fn startup_fade_samples_for_rate(sample_rate_hz: u32) -> usize {
    ((sample_rate_hz as f32) * STARTUP_FADE_MS / 1000.0)
        .round()
        .max(1.0) as usize
}

/// Computes the output ring boundary fade length in frames for `sample_rate_hz` (ADR 0188).
#[must_use]
pub fn ring_boundary_fade_frames_for_rate(sample_rate_hz: u32) -> usize {
    ((sample_rate_hz as f32) * RING_BOUNDARY_FADE_MS / 1000.0)
        .round()
        .max(1.0) as usize
}

/// Crossfades `dry` and `wet` by `wet_mix` and scales by `enable_gain`.
#[inline]
#[must_use]
pub fn crossfade_wet_dry(dry: [f32; 2], wet: [f32; 2], wet_mix: f32, enable_gain: f32) -> [f32; 2] {
    let w = if wet_mix.is_finite() {
        wet_mix.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let g = if enable_gain.is_finite() {
        enable_gain.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dry_mix = 1.0 - w;
    [
        (dry[0] * dry_mix + wet[0] * w) * g,
        (dry[1] * dry_mix + wet[1] * w) * g,
    ]
}
