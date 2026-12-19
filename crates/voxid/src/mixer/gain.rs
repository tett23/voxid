//! Gain and pan law helpers.

/// Converts decibels to a linear amplitude factor.
///
/// Negative infinity maps to `0.0`.
pub fn db_to_linear(db: f32) -> f32 {
    if db == f32::NEG_INFINITY {
        0.0
    } else {
        10.0_f32.powf(db / 20.0)
    }
}

/// Returns `(left_gain, right_gain)` of the unity-gain-center linear stereo balance law.
///
/// `pan` is clamped to `[-100.0, 100.0]`, where `-100.0` is hard left `(1.0, 0.0)`,
/// `0.0` is center `(1.0, 1.0)` (0 dB unity gain), and `+100.0` is hard right `(0.0, 1.0)`.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let clamped = if pan.is_nan() {
        0.0
    } else {
        pan.clamp(-100.0, 100.0)
    };
    let p = (clamped + 100.0) / 200.0;
    if p <= 0.5 {
        (1.0, p * 2.0)
    } else {
        ((1.0 - p) * 2.0, 1.0)
    }
}
