//! Waveform column decimation and non-waveform tab redraw skip tests for ADR 0035
//! (I1, I2, A1, A2) (docs/adr/0035-waveform-column-decimation-and-true-peak-threshold.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, ChannelId, WaveformBucket};
use voxid_gui::app::{
    VoxidApp, WAVEFORM_COLUMN_STEP_PX, decimate_waveform_buckets, waveform_max_columns,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0035-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_bucket(seq: u64, peak_l: f32, peak_r: f32, rms_l: f32, rms_r: f32) -> WaveformBucket {
    WaveformBucket {
        channel_id: ChannelId(0),
        seq,
        peak_l_linear: peak_l,
        peak_r_linear: peak_r,
        rms_l_linear: rms_l,
        rms_r_linear: rms_r,
        true_peak_dbtp: -6.0,
        lufs_momentary: -14.0,
        clipped: false,
    }
}

#[test]
fn adr0035_i1_a1_column_decimation_bounds_and_peak_preservation() {
    // Structural check: paint_waveform_canvas must use decimate_waveform_buckets.
    let app_rs = include_str!("../src/app/views/waveform.rs");
    assert!(
        app_rs.contains("decimate_waveform_buckets("),
        "paint_waveform_canvas must call decimate_waveform_buckets"
    );

    // 1. Empty buckets or width <= 1.0 yields 0 columns without panicking.
    assert_eq!(waveform_max_columns(0.0, WAVEFORM_COLUMN_STEP_PX), 0);
    assert_eq!(waveform_max_columns(1.0, WAVEFORM_COLUMN_STEP_PX), 0);
    assert!(decimate_waveform_buckets(&[], 300).is_empty());
    let single = [make_bucket(1, 0.42, 0.31, 0.21, 0.15)];
    assert!(decimate_waveform_buckets(&single, 0).is_empty());

    // 2. Single bucket on valid width yields 1 column matching the input bucket.
    let max_cols = waveform_max_columns(750.0, WAVEFORM_COLUMN_STEP_PX);
    assert_eq!(WAVEFORM_COLUMN_STEP_PX, 2.0);
    assert_eq!(max_cols, 375);
    let cols_single = decimate_waveform_buckets(&single, max_cols);
    assert_eq!(cols_single.len(), 1);
    assert!((cols_single[0].peak_l_linear - 0.42).abs() < f32::EPSILON);
    assert!((cols_single[0].peak_r_linear - 0.31).abs() < f32::EPSILON);
    assert!((cols_single[0].rms_l_linear - 0.21).abs() < f32::EPSILON);
    assert!((cols_single[0].rms_r_linear - 0.15).abs() < f32::EPSILON);

    // 3. Dense 3000-bucket input on width 750.0 caps at 375 columns (step_px = 2.0, ADR 0165)
    //    and preserves the global maximum peak_l_linear and peak_r_linear.
    let mut dense: Vec<WaveformBucket> = (0..3000)
        .map(|i| make_bucket(i as u64, 0.1, 0.08, 0.05, 0.04))
        .collect();
    dense[1234].peak_l_linear = 0.93;
    dense[2345].peak_r_linear = 0.87;

    let cols_dense = decimate_waveform_buckets(&dense, max_cols);
    assert!(
        cols_dense.len() <= max_cols,
        "column count {} exceeded max_cols {max_cols}",
        cols_dense.len()
    );
    assert_eq!(cols_dense.len(), 375);

    let max_l = cols_dense
        .iter()
        .map(|c| c.peak_l_linear)
        .fold(0.0_f32, f32::max);
    let max_r = cols_dense
        .iter()
        .map(|c| c.peak_r_linear)
        .fold(0.0_f32, f32::max);
    assert!((max_l - 0.93).abs() < f32::EPSILON);
    assert!((max_r - 0.87).abs() < f32::EPSILON);
}

#[gpui::test]
fn adr0035_i2_a2_non_waveform_tab_drains_without_notify(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a2");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        let _ = this.tick_ui();

        // Switch to NodeEditor (non-waveform tab).
        this.state.center_pane_mode = CenterPaneMode::NodeEditor;
        let before_len = this
            .state
            .histories
            .get(&ChannelId(0))
            .map_or(0, |h| h.buckets.len());

        assert!(this.push_waveform_bucket_for_test(make_bucket(101, 0.5, 0.4, 0.2, 0.15)));
        assert!(
            !this.tick_ui(),
            "tick_ui must return false when center_pane_mode is NodeEditor and only waveform buckets arrived"
        );

        let after_len = this
            .state
            .histories
            .get(&ChannelId(0))
            .map_or(0, |h| h.buckets.len());
        assert_eq!(
            after_len,
            before_len + 1,
            "waveform history must still be drained and accumulated while on NodeEditor"
        );

        // Waveform2D and Split still notify when buckets arrive.
        this.state.center_pane_mode = CenterPaneMode::Waveform2D;
        assert!(this.push_waveform_bucket_for_test(make_bucket(102, 0.6, 0.5, 0.25, 0.2)));
        assert!(this.tick_ui());

        this.state.center_pane_mode = CenterPaneMode::Split;
        assert!(this.push_waveform_bucket_for_test(make_bucket(103, 0.7, 0.6, 0.3, 0.25)));
        assert!(this.tick_ui());
    });
}
