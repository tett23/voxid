//! GUI tests for root ADR 0237: the waveform row of the running recording
//! (docs/adr/0237-live-recording-waveform-row.md).
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size,
};
use voxid::config::{InputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::telemetry::{ChannelId, RECORDING_CHANNEL_ID, WaveformBucket};
use voxid::ui_state::{CenterPaneMode, Timebase, WaveformEmptyState, WaveformScope};
use voxid_gui::app::{
    VoxidApp, WAVEFORM_FRAME_QUAD_BUDGET, effective_waveform_bucket_count,
    plan_waveform_render_budget, recording_row_title,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx237-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn config_with_inputs(dir: &Path, inputs: usize) -> VoxidConfig {
    let mut config = VoxidConfig::default();
    for i in 0..inputs {
        config
            .inputs
            .push(InputDevice::new(format!("in-{i}"), format!("Mic {i}")));
    }
    config.recording.output_dir = Some(dir.join("recorded").display().to_string());
    config
}

fn saved_config(dir: &Path, inputs: usize) -> PathBuf {
    let path = dir.join("config.toml");
    save_config(&path, &config_with_inputs(dir, inputs)).unwrap();
    path
}

/// App without a daemon, so that only the test changes the recording status.
fn detached_app(cx: &mut TestAppContext, dir: &Path, inputs: usize) -> Entity<VoxidApp> {
    let config_path = saved_config(dir, inputs);
    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, dir.join("run"))
    });
    app.update(cx, |this, _| {
        this.detach_bridge_for_test();
        this.state.center_pane_mode = CenterPaneMode::Waveform2D;
        let _ = this.tick_waveform();
    });
    app
}

fn set_recording(app: &mut VoxidApp, path: Option<&str>) {
    app.state.audio_status.recording_active = path.is_some();
    if let Some(path) = path {
        app.state.audio_status.recording_output_path = Some(path.to_string());
    }
}

fn bucket(channel_id: ChannelId, peak: f32) -> WaveformBucket {
    WaveformBucket {
        channel_id,
        seq: 0,
        peak_l_linear: peak,
        peak_r_linear: peak,
        rms_l_linear: peak * 0.5,
        rms_r_linear: peak * 0.5,
        true_peak_dbtp: -8.0,
        lufs_momentary: -12.0,
        clipped: false,
    }
}

fn recorded_peaks(app: &VoxidApp) -> Vec<f32> {
    app.state
        .histories
        .get(&RECORDING_CHANNEL_ID)
        .map_or_else(Vec::new, |h| {
            h.buckets.iter().map(|b| b.peak_l_linear).collect()
        })
}

fn canvas_bounds(vcx: &mut VisualTestContext, id: ChannelId) -> Option<Bounds<Pixels>> {
    vcx.debug_bounds(Box::leak(
        format!("waveform-canvas-{}", id.0).into_boxed_str(),
    ))
}

#[gpui::test]
fn root_adr0237_i4_recording_row_ignores_scope(cx: &mut TestAppContext) {
    for inputs in [0, 2] {
        let dir = temp_dir("i4");
        let config_path = saved_config(&dir, inputs);
        let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, dir.join("run"))
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        let app = window.root(&mut vcx).unwrap();
        app.update(&mut vcx, |this, _| this.detach_bridge_for_test());

        for recording in [true, false] {
            for mode in [
                CenterPaneMode::Waveform2D,
                CenterPaneMode::Split,
                CenterPaneMode::NodeEditor,
            ] {
                for scope in [
                    WaveformScope::All,
                    WaveformScope::EnabledOnly,
                    WaveformScope::SelectedOnly,
                ] {
                    let label = format!("{inputs} inputs, {recording}, {mode:?}, {scope:?}");
                    let empty_state = app.update(&mut vcx, |this, cx| {
                        set_recording(this, recording.then_some("/rec/take.wav"));
                        this.state.center_pane_mode = mode;
                        this.state.waveform_scope = scope;
                        this.state.selected_target = None;
                        cx.notify();
                        this.state.waveform_empty_state()
                    });
                    vcx.run_until_parked();

                    let visible = mode.is_waveform_visible();
                    let row = canvas_bounds(&mut vcx, RECORDING_CHANNEL_ID);
                    assert_eq!(row.is_some(), recording && visible, "{label}");
                    // The guidance card shows under the same condition as without a recording.
                    let card = vcx.debug_bounds("waveform-empty-card");
                    let expects_card = visible && empty_state != WaveformEmptyState::None;
                    assert_eq!(card.is_some(), expects_card, "{label}");
                    if let (Some(row), Some(card)) = (row, card) {
                        assert!(row.bottom() < card.top(), "{label}: row above the card");
                    }
                    let first = canvas_bounds(&mut vcx, ChannelId(0));
                    if let (Some(row), Some(first)) = (row, first) {
                        assert!(row.bottom() < first.top(), "{label}: row comes first");
                        assert_eq!(row.left(), first.left(), "{label}");
                        assert_eq!(row.right(), first.right(), "{label}: same time axis");
                    }
                    let meter = vcx.debug_bounds("meter-box-4294967295");
                    assert!(meter.is_none(), "{label}: no meter in the recording row");
                }
            }
        }
        if inputs > 0 {
            // `CLIP` of the recording row resets only that row.
            app.update(&mut vcx, |this, cx| {
                set_recording(this, Some("/rec/take.wav"));
                this.state.center_pane_mode = CenterPaneMode::Waveform2D;
                this.state.waveform_scope = WaveformScope::All;
                let _ = this.tick_waveform();
                for id in [RECORDING_CHANNEL_ID, ChannelId(0)] {
                    let clipped = WaveformBucket {
                        clipped: true,
                        ..bucket(id, 1.0)
                    };
                    assert!(this.push_waveform_bucket_for_test(clipped));
                }
                let _ = this.tick_waveform();
                cx.notify();
            });
            vcx.run_until_parked();
            let clip = vcx.debug_bounds("clip-4294967295").unwrap().center();
            vcx.simulate_click(clip, Modifiers::default());
            app.update(&mut vcx, |this, _| {
                assert!(!this.state.histories[&RECORDING_CHANNEL_ID].clip_latched);
                assert!(this.state.histories[&ChannelId(0)].clip_latched);
            });
        }
        let _ = fs::remove_dir_all(&dir);
    }

    let path = Path::new("recorded").join("voxid-rec-1.wav");
    assert_eq!(
        recording_row_title(path.to_str()),
        "Recording: voxid-rec-1.wav"
    );
    assert_eq!(recording_row_title(None), "Recording");
    assert_eq!(recording_row_title(Some("")), "Recording");
}

#[gpui::test]
fn root_adr0237_i5_history_belongs_to_current_recording(cx: &mut TestAppContext) {
    let dir = temp_dir("i5");
    let app = detached_app(cx, &dir, 1);
    app.update(cx, |this, _| {
        let mic = ChannelId(0);
        let push = |this: &mut VoxidApp, peaks: &[f32]| {
            for peak in peaks {
                assert!(this.push_waveform_bucket_for_test(bucket(RECORDING_CHANNEL_ID, *peak)));
            }
            this.tick_waveform()
        };

        // Not recording: buckets are discarded and need no redraw.
        assert!(!push(this, &[0.1]));
        assert!(!this.state.histories.contains_key(&RECORDING_CHANNEL_ID));

        // Start.
        set_recording(this, Some("/rec/a.wav"));
        assert!(push(this, &[0.2, 0.3]));
        assert!(push(this, &[0.4]));
        assert_eq!(recorded_peaks(this), [0.2, 0.3, 0.4]);

        // Stop, then late buckets. Other rows keep their history.
        assert!(this.push_waveform_bucket_for_test(bucket(mic, 0.9)));
        set_recording(this, None);
        push(this, &[0.5]);
        push(this, &[0.6]);
        assert!(recorded_peaks(this).is_empty());
        assert_eq!(this.state.histories[&mic].buckets.len(), 1);

        // Stop and start between two status reads: only the path changes.
        set_recording(this, Some("/rec/b.wav"));
        push(this, &[0.7]);
        set_recording(this, Some("/rec/c.wav"));
        push(this, &[0.8]);
        assert_eq!(recorded_peaks(this), [0.8]);

        // Restart while frozen: the old waveform goes away and the row stays empty.
        this.state.set_frozen(true);
        assert!(!push(this, &[0.81]));
        assert_eq!(recorded_peaks(this), [0.8]);
        set_recording(this, None);
        push(this, &[]);
        assert!(recorded_peaks(this).is_empty());
        set_recording(this, Some("/rec/d.wav"));
        push(this, &[0.82]);
        assert!(recorded_peaks(this).is_empty());
        this.state.set_frozen(false);
        push(this, &[0.83]);
        assert_eq!(recorded_peaks(this), [0.83]);

        // Only the path changes while frozen: the cleared row must be redrawn.
        this.state.set_frozen(true);
        set_recording(this, Some("/rec/e.wav"));
        assert!(push(this, &[]));
        assert!(recorded_peaks(this).is_empty());

        // Buckets keep accumulating while the waveform view is hidden.
        this.state.set_frozen(false);
        this.state.center_pane_mode = CenterPaneMode::NodeEditor;
        assert!(!push(this, &[0.84]));
        assert_eq!(recorded_peaks(this), [0.84]);
    });
    let _ = fs::remove_dir_all(&dir);
}

/// Ticks until the recording row has received buckets with samples of the running recording.
fn wait_for_recording_history(cx: &mut TestAppContext, app: &Entity<VoxidApp>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let received = app.update(cx, |this, _| {
            let _ = this.tick_ui_outcome();
            recorded_peaks(this).len()
        });
        if received >= 10 {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no recording buckets reached the GUI");
}

fn attached_recording_app(cx: &mut TestAppContext, dir: &Path) -> Entity<VoxidApp> {
    let config_path = saved_config(dir, 1);
    let app = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, dir.join("run"))
    });
    app.update(cx, |this, _| {
        this.toggle_recording();
        assert!(
            this.state.audio_status.recording_active,
            "{:?}",
            this.recording_status_notice
        );
    });
    app
}

fn stop_and_shut_down(cx: &mut TestAppContext, app: &Entity<VoxidApp>) {
    app.update(cx, |this, _| {
        this.toggle_recording();
        assert!(!this.state.audio_status.recording_active);
        let _ = this.tick_waveform();
        assert!(recorded_peaks(this).is_empty());
        this.bridge_mut().unwrap().shutdown().unwrap();
    });
}

#[gpui::test]
fn root_adr0237_i6_config_reload_keeps_recording_history(cx: &mut TestAppContext) {
    let dir = temp_dir("i6");
    let app = attached_recording_app(cx, &dir);
    wait_for_recording_history(cx, &app);
    app.update(cx, |this, _| {
        // Freeze so that the running recording adds nothing during the comparison.
        this.state.set_frozen(true);
        let before = this.state.histories[&RECORDING_CHANNEL_ID].buckets.clone();
        let reloaded = config_with_inputs(&dir, 3);
        let reloaded = reloaded.to_toml_string().unwrap();
        // The GUI takes over what the daemon read from the file (root ADR 0241).
        fs::write(dir.join("config.toml"), &reloaded).unwrap();
        let _ = this.apply_external_config_str_for_test(&reloaded);
        assert_eq!(this.state.channels.len(), 3, "the reload must be applied");
        let _ = this.tick_waveform();
        assert!(this.state.histories[&RECORDING_CHANNEL_ID].buckets == before);
    });
    stop_and_shut_down(cx, &app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn root_adr0237_i7_render_plan_counts_recording_row(cx: &mut TestAppContext) {
    for channels in [0, 1, 32] {
        let dir = temp_dir("i7");
        let app = detached_app(cx, &dir, channels);
        app.update(cx, |this, _| {
            this.state.waveform_scope = WaveformScope::All;
            assert_eq!(this.waveform_row_count(), channels);
            set_recording(this, Some("/rec/a.wav"));
            let rows = this.waveform_row_count();
            assert_eq!(rows, channels + 1);
            for width in [320.0, 1_000.0, 3_000.0] {
                for (scale, zoom) in [(1.0, 1.0), (2.0, 1.0), (2.0, 8.0)] {
                    for timebase in [Timebase::Ms100, Timebase::Sec10] {
                        let buckets = effective_waveform_bucket_count(timebase, zoom);
                        let plan = plan_waveform_render_budget(width, scale, rows, buckets, zoom);
                        let quads = rows * plan.max_cols * plan.quads_per_col;
                        assert!(plan.max_cols > 0);
                        assert!(
                            quads <= WAVEFORM_FRAME_QUAD_BUDGET,
                            "{rows} rows, {width} px: {quads} quads"
                        );
                    }
                }
            }
        });
        let _ = fs::remove_dir_all(&dir);
    }
}

#[gpui::test]
fn root_adr0237_a2_attached_gui_receives_recording_buckets(cx: &mut TestAppContext) {
    for shared_memory in [true, false] {
        let dir = temp_dir("a2");
        let telemetry_file = dir.join("run").join("telemetry.shm");
        if !shared_memory {
            // The daemon cannot create its shared memory over a directory, so the GUI falls
            // back to `PollTelemetry`.
            fs::create_dir_all(&telemetry_file).unwrap();
        }
        let app = attached_recording_app(cx, &dir);
        assert_eq!(telemetry_file.is_file(), shared_memory);
        wait_for_recording_history(cx, &app);
        stop_and_shut_down(cx, &app);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[gpui::test]
fn root_adr0270_i4_segment_change_keeps_recording_waveform(cx: &mut TestAppContext) {
    let dir = temp_dir("rollover");
    let app = detached_app(cx, &dir, 0);
    app.update(cx, |this, _| {
        set_recording(this, Some("/rec/take.wav"));
        this.tick_waveform();
        assert!(this.push_waveform_bucket_for_test(bucket(RECORDING_CHANNEL_ID, 0.5)));
        this.tick_waveform();
        assert_eq!(recorded_peaks(this), [0.5]);

        set_recording(this, Some("/rec/take-part-0002.wav"));
        this.state.audio_status.recording_start_path = Some("/rec/take.wav".to_string());
        assert!(this.push_waveform_bucket_for_test(bucket(RECORDING_CHANNEL_ID, 0.75)));
        this.tick_waveform();
        assert_eq!(recorded_peaks(this), [0.5, 0.75]);
    });
}
