//! Integration tests for ADR 0165: High-resolution waveform sub-buckets and
//! separation of horizontal time zoom vs vertical amplitude zoom
//! (docs/adr/0165-high-resolution-waveform-zoom-and-detail.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AppContext, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase,
    VisualTestContext, point, px, size,
};
use voxid::config::{
    InputDevice, OutputDevice, UiLayoutConfig, VoxidConfig, WAVEFORM_TIME_ZOOM_DEFAULT,
    WAVEFORM_TIME_ZOOM_MAX, WAVEFORM_TIME_ZOOM_MIN, WAVEFORM_ZOOM_DEFAULT,
};
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, Timebase};
use voxid_gui::app::{VoxidApp, format_waveform_time_window};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0165-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn debug_bounds_dyn(vcx: &mut VisualTestContext, selector: String) -> Option<gpui::Bounds<Pixels>> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    vcx.debug_bounds(leaked)
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let pos = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"))
        .center();
    vcx.simulate_mouse_move(pos, None, Modifiers::default());
    vcx.simulate_click(pos, Modifiers::default());
    vcx.run_until_parked();
}

fn simulate_scroll_y(
    vcx: &mut VisualTestContext,
    position: Point<Pixels>,
    dy: f32,
    modifiers: Modifiers,
) {
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
        modifiers,
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    vcx.run_until_parked();
}

fn sample_config_with_channels(input_count: usize) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    for i in 0..input_count {
        let mut mic = InputDevice::new(format!("in-{i}"), format!("Mic {i}"));
        mic.enabled = true;
        cfg.inputs.push(mic);
    }
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg
}

#[gpui::test]
async fn adr0165_i5_a3_waveform_scroll_and_toolbar_separate_time_and_amp_zoom(
    cx: &mut gpui::TestAppContext,
) {
    // 1. UiLayoutConfig clamping and invalid TOML fallback for waveform_time_zoom.
    let low = UiLayoutConfig {
        waveform_time_zoom: 0.05,
        ..Default::default()
    }
    .clamped();
    assert_eq!(low.waveform_time_zoom, WAVEFORM_TIME_ZOOM_MIN);

    let high = UiLayoutConfig {
        waveform_time_zoom: 20.0,
        ..Default::default()
    }
    .clamped();
    assert_eq!(high.waveform_time_zoom, WAVEFORM_TIME_ZOOM_MAX);

    let nan = UiLayoutConfig {
        waveform_time_zoom: f32::NAN,
        ..Default::default()
    }
    .clamped();
    assert_eq!(nan.waveform_time_zoom, WAVEFORM_TIME_ZOOM_DEFAULT);

    let invalid_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[ui_layout]
waveform_time_zoom = "bad-value"
"#;
    let parsed = VoxidConfig::from_toml_str(invalid_toml)
        .expect("invalid waveform_time_zoom TOML must recover");
    assert_eq!(
        parsed.ui_layout.waveform_time_zoom,
        WAVEFORM_TIME_ZOOM_DEFAULT
    );

    // Time window readout formatting (< 1000 ms vs >= 1000 ms).
    assert_eq!(format_waveform_time_window(Timebase::Ms100, 1.0), "100 ms");
    assert_eq!(format_waveform_time_window(Timebase::Ms250, 1.0), "250 ms");
    assert_eq!(format_waveform_time_window(Timebase::Sec2, 1.0), "2.0 s");
    assert_eq!(format_waveform_time_window(Timebase::Sec10, 1.0), "10.0 s");

    // 2. Live GUI: separate toolbar groups, readout, Timebase buttons, and scroll separation.
    let dir = temp_dir("sep");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(12)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    // Open waveform-range-menu to verify Timebase buttons (ADR 0201).
    click_selector(&mut vcx, "waveform-range-trigger");
    for sel in ["tb-100ms", "tb-250ms", "tb-500ms", "tb-2s", "tb-10s"] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "missing debug_bounds for `{sel}` (A3)"
        );
    }

    // Clicking Timebase buttons selects Ms100 / Ms250.
    click_selector(&mut vcx, "tb-100ms");
    app.read_with(cx, |this, _| {
        assert_eq!(this.state.timebase, Timebase::Ms100);
    });
    click_selector(&mut vcx, "waveform-range-trigger");
    click_selector(&mut vcx, "tb-250ms");
    app.read_with(cx, |this, _| {
        assert_eq!(this.state.timebase, Timebase::Ms250);
    });
    click_selector(&mut vcx, "waveform-range-trigger");
    click_selector(&mut vcx, "tb-2s");

    // Open waveform-view-menu to verify Time Zoom and Amp Zoom controls (ADR 0201).
    click_selector(&mut vcx, "waveform-view-trigger");
    for sel in [
        "waveform-time-zoom-out",
        "waveform-time-zoom-label",
        "waveform-time-zoom-in",
        "waveform-time-zoom-reset",
        "waveform-time-window-readout",
        "waveform-zoom-out",
        "waveform-zoom-label",
        "waveform-zoom-in",
        "waveform-zoom-reset",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "missing debug_bounds for `{sel}` (A3)"
        );
    }

    // Clicking time zoom controls changes only waveform_time_zoom (step 0.25 < 2.0, 0.5 >= 2.0).
    click_selector(&mut vcx, "waveform-time-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_time_zoom() - 1.25).abs() < 1e-4);
        assert!((this.layout().waveform_zoom() - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4);
    });
    app.update(cx, |this, cx| {
        this.layout_mut_for_test()
            .edit_for_test(|c| c.waveform_time_zoom = 2.0);
        cx.notify();
    });
    vcx.run_until_parked();
    click_selector(&mut vcx, "waveform-time-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_time_zoom() - 2.5).abs() < 1e-4);
    });
    click_selector(&mut vcx, "waveform-time-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_time_zoom() - WAVEFORM_TIME_ZOOM_DEFAULT).abs() < 1e-4);
    });

    // Clicking amplitude zoom controls changes only waveform_zoom.
    click_selector(&mut vcx, "waveform-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_zoom() - 1.25).abs() < 1e-4);
        assert!((this.layout().waveform_time_zoom() - WAVEFORM_TIME_ZOOM_DEFAULT).abs() < 1e-4);
    });
    click_selector(&mut vcx, "waveform-zoom-reset");
    app.update(cx, |this, cx| {
        this.close_all_context_menus();
        cx.notify();
    });
    vcx.run_until_parked();

    let first_cid = app.read_with(cx, |this, _| this.state.visible_waveform_channels()[0].id.0);

    for mode in [CenterPaneMode::Waveform2D, CenterPaneMode::Split] {
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = mode;
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_zoom = WAVEFORM_ZOOM_DEFAULT);
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_time_zoom = WAVEFORM_TIME_ZOOM_DEFAULT);
            this.waveform()
                .scroll_handle()
                .set_offset(point(px(0.0), px(0.0)));
            cx.notify();
        });
        vcx.run_until_parked();

        let canvas_bounds = debug_bounds_dyn(&mut vcx, format!("waveform-canvas-{first_cid}"))
            .expect("waveform-canvas bounds missing");
        let canvas_pos = canvas_bounds.center();
        let toolbar_bounds = vcx.debug_bounds("waveform-toolbar");
        let scroll_bounds = vcx.debug_bounds(if mode == CenterPaneMode::Split {
            "waveform-scroll-split"
        } else {
            "waveform-scroll"
        });
        let header_pos = debug_bounds_dyn(&mut vcx, format!("meter-readout-{first_cid}"))
            .expect("meter-readout bounds missing")
            .center();

        let (amp0, time0, off0) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_zoom(),
                this.layout().waveform_time_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });

        // Cmd + positive scroll on canvas -> time zoom only, no vertical scroll (ADR 0214).
        let cmd_mod = Modifiers {
            platform: true,
            ..Default::default()
        };
        simulate_scroll_y(&mut vcx, canvas_pos, 24.0, cmd_mod);
        let (amp1, time1, off1) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_zoom(),
                this.layout().waveform_time_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(
            time1 > time0,
            "Cmd+scroll on canvas must increase waveform_time_zoom in {mode:?} (time0={time0}, time1={time1}, canvas={canvas_bounds:?}, scroll={scroll_bounds:?}, toolbar={toolbar_bounds:?})"
        );
        assert!(
            (amp1 - amp0).abs() < 1e-4,
            "Cmd+scroll on canvas must not change waveform_zoom in {mode:?}"
        );
        assert_eq!(
            off1, off0,
            "Cmd+scroll on canvas must not vertically scroll in {mode:?}"
        );

        // Shift + positive scroll on canvas -> amplitude zoom only, no vertical scroll.
        let shift_mod = Modifiers {
            shift: true,
            ..Default::default()
        };
        simulate_scroll_y(&mut vcx, canvas_pos, 24.0, shift_mod);
        let (amp2, time2, off2) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_zoom(),
                this.layout().waveform_time_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(
            amp2 > amp1,
            "Shift+scroll on canvas must increase waveform_zoom in {mode:?}"
        );
        assert!(
            (time2 - time1).abs() < 1e-4,
            "Shift+scroll on canvas must not change waveform_time_zoom in {mode:?}"
        );
        assert_eq!(
            off2, off1,
            "Shift+scroll on canvas must not vertically scroll in {mode:?}"
        );

        // Unmodified scroll outside canvas -> vertical scroll only.
        simulate_scroll_y(&mut vcx, header_pos, -120.0, Modifiers::default());
        let (amp3, time3, off3) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_zoom(),
                this.layout().waveform_time_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!((amp3 - amp2).abs() < 1e-4);
        assert!((time3 - time2).abs() < 1e-4);
        assert_ne!(
            off3.y, off2.y,
            "unmodified scroll outside canvas must scroll vertically in {mode:?}"
        );
    }

    // 3. Persistence across restart.
    app.update(cx, |this, _| {
        this.layout_mut_for_test()
            .edit_for_test(|c| c.waveform_time_zoom = 3.5);
        this.layout_mut_for_test()
            .edit_for_test(|c| c.waveform_zoom = 1.75);
        let bridge = this.bridge_mut().expect("bridge must exist");
        let mut layout = bridge.config().ui_layout.clone();
        layout.waveform_time_zoom = 3.5;
        layout.waveform_zoom = 1.75;
        bridge.set_ui_layout(layout);
        bridge.shutdown().unwrap();
    });
    let app2 =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app2.update(cx, |this, _| {
        assert!((this.layout().waveform_time_zoom() - 3.5).abs() < 1e-4);
        assert!((this.layout().waveform_zoom() - 1.75).abs() < 1e-4);
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });

    let _ = fs::remove_dir_all(&dir);
}
