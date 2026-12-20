//! GUI vertical meter clip threshold tests for ADR 0049 (-0.1 dBFS / -0.1 dBTP).

use voxid::ui_state::{
    ChannelId, ChannelMixerState, IoDirection, TrackWaveformHistory, WaveformBucket,
};
use voxid_gui::app::{METER_CLIP_THRESHOLD_DB, TrackMeterLevels};

fn test_channel(id: ChannelId, enabled: bool, gain_db: f32) -> ChannelMixerState {
    ChannelMixerState {
        id,
        name: "Mic 1".to_string(),
        direction: IoDirection::Input,
        group_id: None,
        enabled,
        has_graph_node: true,
        solo: false,
        gain_db,
        pan: 0.0,
        delay_ms: 0.0,
        phase_inverted: false,
        conversion_bypass: false,
        channel_mode: Default::default(),
        bus_sends: Vec::new(),
    }
}

fn push_test_bucket(
    history: &mut TrackWaveformHistory,
    cid: ChannelId,
    seq: u64,
    peak_l_linear: f32,
    true_peak_dbtp: f32,
    clipped: bool,
) {
    history.push_bucket(WaveformBucket {
        channel_id: cid,
        seq,
        peak_l_linear,
        peak_r_linear: 0.1,
        rms_l_linear: 0.1,
        rms_r_linear: 0.05,
        true_peak_dbtp,
        lufs_momentary: -14.0,
        clipped,
    });
}

#[test]
fn adr0049_i2_a2_gui_clip_threshold_and_true_peak_hold() {
    assert_eq!(METER_CLIP_THRESHOLD_DB, -0.1);
    let cid = ChannelId(1);
    let minus_02_db_lin = 10.0_f32.powf(-0.2 / 20.0);
    let minus_01_db_lin = 10.0_f32.powf(-0.1 / 20.0);

    // -0.2 dBFS / -0.2 dBTP without latch does not clip.
    let ch_unity = test_channel(cid, true, 0.0);
    let mut history = TrackWaveformHistory::new(cid);
    push_test_bucket(&mut history, cid, 1, minus_02_db_lin, -0.2, false);
    let levels = TrackMeterLevels::from_channel_and_history(&ch_unity, Some(&history));
    assert!(!levels.in_clipped);
    assert!(!levels.out_clipped);

    // latched == false, in_peak_l_db == -0.2, true_peak_hold_dbtp == -0.1 -> in_clipped == true.
    let mut history_tp = TrackWaveformHistory::new(cid);
    push_test_bucket(&mut history_tp, cid, 2, minus_02_db_lin, -0.1, false);
    let levels_tp = TrackMeterLevels::from_channel_and_history(&ch_unity, Some(&history_tp));
    assert!(levels_tp.in_clipped);
    assert!(levels_tp.out_clipped);

    // Input is -0.2 dBFS (not clipped), +0.15 dB gain pushes output >= -0.1 dBFS -> out_clipped == true.
    let ch_boost = test_channel(cid, true, 0.15);
    let mut history_boost = TrackWaveformHistory::new(cid);
    push_test_bucket(&mut history_boost, cid, 3, minus_02_db_lin, -0.2, false);
    let levels_boost = TrackMeterLevels::from_channel_and_history(&ch_boost, Some(&history_boost));
    assert!(!levels_boost.in_clipped);
    assert!(levels_boost.out_clipped);

    // Sample peak at -0.1 dBFS (10^(-0.1/20)) triggers in_clipped and out_clipped at unity gain.
    let mut history_sample = TrackWaveformHistory::new(cid);
    push_test_bucket(&mut history_sample, cid, 4, minus_01_db_lin, -0.5, false);
    let levels_sample =
        TrackMeterLevels::from_channel_and_history(&ch_unity, Some(&history_sample));
    assert!(levels_sample.in_clipped);
    assert!(levels_sample.out_clipped);

    // Disabled channel with clip_latched == true -> in_clipped == true, out_clipped == false.
    let ch_muted = test_channel(cid, false, 0.0);
    let mut history_latched = TrackWaveformHistory::new(cid);
    push_test_bucket(&mut history_latched, cid, 5, 0.1, -20.0, true);
    let levels_muted =
        TrackMeterLevels::from_channel_and_history(&ch_muted, Some(&history_latched));
    assert!(levels_muted.in_clipped);
    assert!(!levels_muted.out_clipped);
}
