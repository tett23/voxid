//! Vertical stereo level meter and perceptual waveform scaling tests for ADR 0028.

use voxid::ui_state::{
    ChannelId, ChannelMixerState, IoDirection, TrackWaveformHistory, WaveformBucket,
};
use voxid_gui::app::{
    METER_MAX_DB, METER_MIN_DB, METER_SCALE_TICKS_DB, TrackMeterLevels, linear_to_dbfs,
    meter_db_to_ratio, shape_waveform_sample,
};

#[test]
fn adr0028_i1_meter_db_to_ratio_clamps_bounds_and_handles_non_finite() {
    assert_eq!(METER_MIN_DB, -48.0);
    assert_eq!(METER_MAX_DB, 0.0);

    assert_eq!(meter_db_to_ratio(-60.0), 0.0);
    assert_eq!(meter_db_to_ratio(-48.0), 0.0);
    assert!((meter_db_to_ratio(-24.0) - 0.5).abs() < 1e-6);
    assert_eq!(meter_db_to_ratio(0.0), 1.0);
    assert_eq!(meter_db_to_ratio(6.0), 1.0);
    assert_eq!(meter_db_to_ratio(f32::NEG_INFINITY), 0.0);
    assert_eq!(meter_db_to_ratio(f32::INFINITY), 1.0);
    assert_eq!(meter_db_to_ratio(f32::NAN), 0.0);

    for db in [-120.0_f32, -48.0, -36.0, -12.0, -3.0, 0.0, 12.0] {
        let r = meter_db_to_ratio(db);
        assert!(r.is_finite());
        assert!((0.0..=1.0).contains(&r));
    }
}

#[test]
fn adr0028_i2_i3_meter_db_to_ratio_is_monotonic_across_scale_ticks() {
    assert_eq!(
        METER_SCALE_TICKS_DB,
        [0.0, -3.0, -6.0, -12.0, -18.0, -24.0, -36.0, -48.0]
    );

    let ratios: Vec<f32> = METER_SCALE_TICKS_DB
        .iter()
        .map(|&db| meter_db_to_ratio(db))
        .collect();

    assert_eq!(ratios[0], 1.0);
    assert_eq!(*ratios.last().unwrap(), 0.0);
    for pair in ratios.windows(2) {
        assert!(pair[0] > pair[1], "expected {} > {}", pair[0], pair[1]);
    }

    // I2: monotonic non-decreasing for arbitrary finite a <= b.
    assert!(meter_db_to_ratio(-36.0) < meter_db_to_ratio(-12.0));
    assert!(meter_db_to_ratio(-72.0) <= meter_db_to_ratio(-48.0));
    assert!(meter_db_to_ratio(0.0) <= meter_db_to_ratio(6.0));
}

#[test]
fn adr0028_a1_a2_a3_gui_compile_and_meter_unit_tests() {
    // Linear to dBFS + ratio conversion check.
    assert!((linear_to_dbfs(1.0) - 0.0).abs() < 1e-5);
    assert!((meter_db_to_ratio(linear_to_dbfs(1.0)) - 1.0).abs() < 1e-5);
    assert_eq!(meter_db_to_ratio(linear_to_dbfs(0.0)), 0.0);
    assert_eq!(meter_db_to_ratio(linear_to_dbfs(f32::NAN)), 0.0);

    // Perceptual waveform shaping amplifies normal -20..-6 dBFS audio cleanly.
    let quiet_linear = 0.1_f32; // -20 dBFS
    let shaped = shape_waveform_sample(quiet_linear);
    assert!(shaped > quiet_linear * 2.0);
    assert!((shape_waveform_sample(-quiet_linear) + shaped).abs() < 1e-6);
    assert_eq!(shape_waveform_sample(0.0), 0.0);
    assert_eq!(shape_waveform_sample(1.0), 1.0);
    assert_eq!(shape_waveform_sample(-1.0), -1.0);
    assert_eq!(shape_waveform_sample(f32::NAN), 0.0);

    // TrackMeterLevels reflects In L/R, Out L/R (gain/pan), peak-hold, and clip latch.
    let cid = ChannelId(1);
    let mut ch = ChannelMixerState {
        id: cid,
        name: "Mic 1".to_string(),
        direction: IoDirection::Input,
        group_id: None,
        enabled: true,
        has_graph_node: true,
        solo: false,
        gain_db: -6.0,
        pan: 0.0,
        delay_ms: 0.0,
        phase_inverted: false,
        conversion_bypass: false,
        channel_mode: Default::default(),
        bus_sends: Vec::new(),
    };

    let mut history = TrackWaveformHistory::new(cid);
    history.push_bucket(WaveformBucket {
        channel_id: cid,
        seq: 1,
        peak_l_linear: 0.5,
        peak_r_linear: 0.25,
        rms_l_linear: 0.25,
        rms_r_linear: 0.125,
        true_peak_dbtp: -3.0,
        lufs_momentary: -14.0,
        clipped: false,
    });

    let levels = TrackMeterLevels::from_channel_and_history(&ch, Some(&history));
    assert!(levels.in_l_ratio > levels.in_r_ratio);
    assert!(levels.in_peak_l_ratio > levels.in_l_ratio);
    assert!(levels.out_l_ratio < levels.in_l_ratio);
    assert!(levels.out_peak_hold_ratio > 0.5);
    assert!(!levels.in_clipped);
    assert!(!levels.out_clipped);

    // Clip latch activates clip indicator.
    history.push_bucket(WaveformBucket {
        channel_id: cid,
        seq: 2,
        peak_l_linear: 1.05,
        peak_r_linear: 0.5,
        rms_l_linear: 0.7,
        rms_r_linear: 0.3,
        true_peak_dbtp: 0.4,
        lufs_momentary: -6.0,
        clipped: true,
    });
    let clipped_levels = TrackMeterLevels::from_channel_and_history(&ch, Some(&history));
    assert!(clipped_levels.in_clipped);
    assert!(clipped_levels.out_clipped);

    // Disabled channel mutes Out L/R while keeping In L/R visible.
    ch.enabled = false;
    let muted_levels = TrackMeterLevels::from_channel_and_history(&ch, Some(&history));
    assert!(muted_levels.in_l_ratio > 0.0);
    assert_eq!(muted_levels.out_l_ratio, 0.0);
    assert_eq!(muted_levels.out_r_ratio, 0.0);
    assert!(!muted_levels.out_clipped);
}
