//! Parametric EQ steep HPF/LPF slope cascade tests for ADR 0057 (I1, A1, A2)
//! (docs/adr/0057-eq-steep-hpf-lpf-slope-and-direct-controls.md).

use std::f32::consts::TAU;

use voxid::config::{EQ_DEFAULT_SLOPE_DB_OCT, EqBandConfig, EqFilterType, ParametricEqConfig};
use voxid::engine::compiled_graph::{ParametricEqProcessor, ParametricEqSnapshot, eq_magnitude_db};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

fn measure_steady_state_gain_db(band: EqBandConfig, freq_hz: f32, sample_rate_hz: u32) -> f32 {
    let cfg = ParametricEqConfig {
        bypass: false,
        bands: vec![band],
    };
    let mut proc = ParametricEqProcessor::new(&cfg, sample_rate_hz);
    let total_samples = (sample_rate_hz as usize) * 2;
    let settle_samples = sample_rate_hz as usize;
    let mut frames: Vec<StereoFrame> = (0..total_samples)
        .map(|n| {
            let s = (TAU * freq_hz * (n as f32) / (sample_rate_hz as f32)).sin();
            [s, s]
        })
        .collect();
    proc.process_block(&mut frames);
    let tail = &frames[settle_samples..];
    let rms_out =
        (tail.iter().map(|[l, r]| 0.5 * (l * l + r * r)).sum::<f32>() / tail.len() as f32).sqrt();
    let rms_in = std::f32::consts::FRAC_1_SQRT_2;
    20.0 * (rms_out / rms_in).max(1e-12).log10()
}

#[test]
fn adr0057_i1_a1_backward_compat_deserialization_and_slope_clamping() {
    // Old TOML omitting `slope_db_oct` must deserialize with default 12 dB/oct.
    let legacy_toml = r#"
        enabled = true
        filter_type = "high_pass"
        freq_hz = 200.0
        gain_db = 0.0
        q = 0.707
    "#;
    let parsed_toml: EqBandConfig = toml::from_str(legacy_toml).expect("legacy TOML must parse");
    assert_eq!(parsed_toml.slope_db_oct, EQ_DEFAULT_SLOPE_DB_OCT);
    assert_eq!(parsed_toml.slope_db_oct, 12);

    // Arbitrary / invalid slope values normalize into {12, 24, 48} without panicking.
    for (raw, expected) in [
        (0_u8, 12_u8),
        (6, 12),
        (12, 12),
        (18, 12),
        (19, 24),
        (24, 24),
        (36, 24),
        (37, 48),
        (48, 48),
        (96, 48),
        (u8::MAX, 48),
    ] {
        let clamped = EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::HighPass,
            freq_hz: 200.0,
            gain_db: 0.0,
            q: 0.707,
            slope_db_oct: raw,
        }
        .clamped();
        assert_eq!(clamped.slope_db_oct, expected, "raw={raw}");
        assert!(matches!(clamped.slope_db_oct, 12 | 24 | 48));
    }

    // Non-HPF/LPF bands preserve their slope_db_oct setting when normalized.
    let peaking_with_48 = EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::Peaking,
        freq_hz: 1000.0,
        gain_db: 6.0,
        q: 1.0,
        slope_db_oct: 48,
    }
    .clamped();
    assert_eq!(peaking_with_48.slope_db_oct, 48);
}

#[test]
fn adr0057_i1_a2_hpf_lpf_steep_slope_cascade_and_zero_alloc() {
    let sr = 48_000_u32;
    let sr_f = sr as f32;

    let hpf_band = |slope: u8| EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::HighPass,
        freq_hz: 200.0,
        gain_db: 0.0,
        q: std::f32::consts::FRAC_1_SQRT_2,
        slope_db_oct: slope,
    };

    // 1. Magnitude response ordering at stopband (50 Hz & 100 Hz) for 12 / 24 / 48 dB/oct HPF.
    let mag_12_50 = eq_magnitude_db(&[hpf_band(12)], false, 50.0, sr_f);
    let mag_24_50 = eq_magnitude_db(&[hpf_band(24)], false, 50.0, sr_f);
    let mag_48_50 = eq_magnitude_db(&[hpf_band(48)], false, 50.0, sr_f);
    assert!(
        mag_48_50 < mag_24_50 && mag_24_50 < mag_12_50,
        "expected 48dB < 24dB < 12dB at 50Hz: 12={mag_12_50}, 24={mag_24_50}, 48={mag_48_50}"
    );
    // 50 Hz is 2 octaves below 200 Hz -> ~ -24 / -48 / -96 dB
    assert!(
        mag_12_50 < -20.0 && mag_12_50 > -30.0,
        "mag_12_50={mag_12_50}"
    );
    assert!(
        mag_24_50 < -44.0 && mag_24_50 > -54.0,
        "mag_24_50={mag_24_50}"
    );
    assert!(mag_48_50 < -85.0, "mag_48_50={mag_48_50}");

    // Passband (2000 Hz) remains flat near 0 dB across all slopes.
    for slope in [12_u8, 24, 48] {
        let pass = eq_magnitude_db(&[hpf_band(slope)], false, 2000.0, sr_f);
        assert!(pass.abs() < 0.25, "slope={slope} pass={pass}");
    }

    // 2. LowPass at 1000 Hz: stopband (4000 Hz) steepens across 12 / 24 / 48 dB/oct.
    let lpf_band = |slope: u8| EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::LowPass,
        freq_hz: 1000.0,
        gain_db: 0.0,
        q: std::f32::consts::FRAC_1_SQRT_2,
        slope_db_oct: slope,
    };
    let lpf_12 = eq_magnitude_db(&[lpf_band(12)], false, 4000.0, sr_f);
    let lpf_24 = eq_magnitude_db(&[lpf_band(24)], false, 4000.0, sr_f);
    let lpf_48 = eq_magnitude_db(&[lpf_band(48)], false, 4000.0, sr_f);
    assert!(
        lpf_48 < lpf_24 && lpf_24 < lpf_12,
        "expected LPF 48dB < 24dB < 12dB at 4kHz: 12={lpf_12}, 24={lpf_24}, 48={lpf_48}"
    );

    // 3. Non-HPF/LPF filters always process 1 stage regardless of slope_db_oct.
    for ft in [
        EqFilterType::Peaking,
        EqFilterType::LowShelf,
        EqFilterType::HighShelf,
    ] {
        let b12 = EqBandConfig {
            enabled: true,
            filter_type: ft,
            freq_hz: 1000.0,
            gain_db: 6.0,
            q: 1.0,
            slope_db_oct: 12,
        };
        let b48 = EqBandConfig {
            slope_db_oct: 48,
            ..b12
        };
        for f in [100.0_f32, 1000.0, 8000.0] {
            let m12 = eq_magnitude_db(&[b12], false, f, sr_f);
            let m48 = eq_magnitude_db(&[b48], false, f, sr_f);
            assert!(
                (m12 - m48).abs() < 1e-5,
                "ft={ft:?} f={f}: m12={m12} != m48={m48}"
            );
        }
    }

    // 4. ParametricEqProcessor sine-wave measurement matches eq_magnitude_db.
    for slope in [12_u8, 24, 48] {
        let b = hpf_band(slope);
        for test_freq in [100.0_f32, 200.0, 2000.0] {
            let expected_db = eq_magnitude_db(&[b], false, test_freq, sr_f);
            let measured_db = measure_steady_state_gain_db(b, test_freq, sr);
            assert!(
                (expected_db - measured_db).abs() < 0.5,
                "slope={slope} freq={test_freq}: expected={expected_db}, measured={measured_db}"
            );
        }
    }

    // 5. Zero heap allocation on snapshot update and process_block.
    let cfg = ParametricEqConfig {
        bypass: false,
        bands: vec![hpf_band(48), lpf_band(48)],
    };
    let snap = ParametricEqSnapshot::from_config(&cfg);
    let mut proc = ParametricEqProcessor::new(&cfg, sr);
    let mut buf = vec![[0.25_f32, -0.25_f32]; 256];

    reset_thread_counters();
    set_thread_counting(true);
    proc.update_from_snapshot(&snap, sr);
    proc.process_block(&mut buf);
    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);
    assert!(buf.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
}
