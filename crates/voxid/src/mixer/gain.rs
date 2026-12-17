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

/// Returns `(left_gain, right_gain)` of the equal-power pan law.
///
/// `pan` is clamped to `[-100.0, 100.0]`, where `-100.0` is hard left,
/// `0.0` is center, and `+100.0` is hard right.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let clamped = if pan.is_nan() {
        0.0
    } else {
        pan.clamp(-100.0, 100.0)
    };
    let p = (clamped + 100.0) / 200.0;
    let theta = p * std::f32::consts::FRAC_PI_2;
    (theta.cos(), theta.sin())
}
