//! Conditional redraw and 30 fps throttling tests for ADR 0033 (I1..I3, A1..A3).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::{load_config, save_config};
use voxid::ui_state::{ChannelId, WaveformBucket};
use voxid::web_trial::RuntimeTarget;
use voxid_gui::app::{UI_TICK_INTERVAL_MS, VoxidApp};
use voxid_gui::bridge::SAVE_DEBOUNCE;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0033-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

fn sample_bucket(channel_id: ChannelId, seq: u64) -> WaveformBucket {
    WaveformBucket {
        channel_id,
        seq,
        peak_l_linear: 0.4,
        peak_r_linear: 0.35,
        rms_l_linear: 0.25,
        rms_r_linear: 0.2,
        true_peak_dbtp: -8.0,
        lufs_momentary: -12.0,
        clipped: false,
    }
}

#[gpui::test]
fn adr0033_i2_a1_idle_and_frozen_tick_waveform_returns_false(cx: &mut gpui::TestAppContext) {
    assert_eq!(UI_TICK_INTERVAL_MS, 33);

    let dir = temp_dir("a1");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));

    app.update(cx, |this, _cx| {
        // Isolate from live AudioEngineRuntime background bucket emission for deterministic ring tests.
        this.detach_bridge_for_test();
        let _ = this.tick_waveform();
        assert!(!this.state.frozen);
        assert!(!this.tick_waveform());
        assert!(!this.tick_loading());
        assert!(!this.tick_ui());

        // When frozen, incoming waveform buckets are drained from the ring
        // without modifying displayed histories and without triggering redraw.
        let before_len = this
            .state
            .histories
            .get(&ChannelId(0))
            .map_or(0, |h| h.buckets.len());
        this.state.set_frozen(true);
        assert!(this.push_waveform_bucket_for_test(sample_bucket(ChannelId(0), 1)));
        assert!(!this.tick_waveform());
        assert!(!this.tick_ui());
        let after_len = this
            .state
            .histories
            .get(&ChannelId(0))
            .map_or(0, |h| h.buckets.len());
        assert_eq!(
            after_len, before_len,
            "frozen tick must not update waveform history"
        );

        // Unfreezing on the next idle tick must still return false because the ring was already drained.
        this.state.set_frozen(false);
        assert!(!this.tick_waveform());
    });
}

#[gpui::test]
fn adr0033_i2_a2_unfrozen_active_buckets_tick_waveform_returns_true(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a2");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));

    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        let _ = this.tick_waveform();
        assert!(!this.state.frozen);
        let before_len = this
            .state
            .histories
            .get(&ChannelId(0))
            .map_or(0, |h| h.buckets.len());
        assert!(this.push_waveform_bucket_for_test(sample_bucket(ChannelId(0), 10)));
        assert!(this.tick_waveform());
        let after_len = this
            .state
            .histories
            .get(&ChannelId(0))
            .map_or(0, |h| h.buckets.len());
        assert_eq!(after_len, before_len + 1);

        // Subsequent idle tick with no new buckets returns false.
        assert!(!this.tick_waveform());

        // BrowserDemo simulation respects frozen state.
        this.trial_banner.target = RuntimeTarget::BrowserDemo;
        assert!(this.tick_waveform());
        this.state.set_frozen(true);
        assert!(!this.tick_waveform());
    });
}

#[gpui::test]
fn adr0033_i1_a3_adr0228_i2_ipc_save_and_loading_or_recording_dirty_flag(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("a3");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir));

    app.update(cx, |this, _cx| {
        // A3 / root ADR 0228 I2: the engine IO pump flushes the debounced save even when frozen
        // (tick_waveform still returns false).
        this.state.set_frozen(true);
        let op_id = this
            .state
            .loading_tracker
            .start("Scanning assets", 0, false);
        this.apply_channel_gain_db(ChannelId(0), -6.0);
        // Wait past LOADING_THRESHOLD_MS (500 ms), then backdate past SAVE_DEBOUNCE (5 s).
        std::thread::sleep(Duration::from_millis(520));
        // The first answers of the player are drawn too.
        this.finish_loading_audio_for_test();
        this.backdate_dirty_for_test(SAVE_DEBOUNCE);
        this.pump_engine_io();
        assert!(!this.tick_waveform());
        let saved = load_config(&cfg_path).unwrap().unwrap();
        assert!((saved.inputs[0].gain_db - (-6.0)).abs() < 1e-4);

        // I1 / A3: Loading spinner visibility triggers redraw via tick_loading / tick_ui.
        assert!(this.tick_loading());
        assert!(this.tick_ui());
        this.state.loading_tracker.finish(op_id);
        assert!(!this.tick_loading());
        assert!(!this.tick_ui());

        // I1: Recording active/elapsed second transitions trigger redraw only when second changes.
        this.state.audio_status.recording_active = true;
        this.state.audio_status.recording_elapsed_ms = 500;
        assert!(this.tick_ui());

        // Still within second 0 -> no redraw.
        this.state.audio_status.recording_elapsed_ms = 900;
        assert!(!this.tick_ui());

        // Crosses into second 1 -> redraw.
        this.state.audio_status.recording_elapsed_ms = 1200;
        assert!(this.tick_ui());

        // Stopping recording -> redraw, then idle -> no redraw.
        this.state.audio_status.recording_active = false;
        assert!(this.tick_ui());
        assert!(!this.tick_ui());
    });
}
