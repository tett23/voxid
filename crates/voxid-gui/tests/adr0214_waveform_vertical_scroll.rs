//! Integration tests for ADR 0214: Restore waveform vertical scroll and unify modifier-only wheel zoom
//! (docs/adr/0214-restore-waveform-vertical-scroll-and-modifier-zoom.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Bounds, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase,
    VisualTestContext, point, px, size,
};
use voxid::config::{
    InputDevice, OutputDevice, VoxidConfig, WAVEFORM_TIME_ZOOM_DEFAULT, WAVEFORM_TIME_ZOOM_MAX,
    WAVEFORM_TIME_ZOOM_MIN, WAVEFORM_ZOOM_DEFAULT, WAVEFORM_ZOOM_MAX, WAVEFORM_ZOOM_MIN,
};
use voxid::fs::save_config;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::{REGION_DENSITY_BUDGETS, UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0214-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn debug_bounds_dyn(vcx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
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

fn simulate_scroll(
    vcx: &mut VisualTestContext,
    position: Point<Pixels>,
    dx: f32,
    dy: f32,
    modifiers: Modifiers,
) {
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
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
async fn adr0214_i1_i4_a1_unmodified_canvas_scroll_reaches_bottom_track(
    cx: &mut gpui::TestAppContext,
) {
    // Structural check (I1): waveform-canvas-{cid.0} must not define its own .on_scroll(.
    let waveform_rs = include_str!("../src/app/views/waveform.rs");
    let canvas_idx = waveform_rs
        .find(".debug_selector(move || format!(\"waveform-canvas-{}\", cid.0))")
        .expect("waveform-canvas debug_selector must exist");
    let child_idx = waveform_rs[canvas_idx..]
        .find(".child(")
        .expect("waveform-canvas .child( must follow debug_selector");
    let canvas_header = &waveform_rs[canvas_idx..canvas_idx + child_idx];
    assert!(
        !canvas_header.contains(".on_scroll("),
        "waveform-canvas must not attach its own .on_scroll handler (I1)"
    );

    // 1. Waveform2D (waveform-scroll) and Split (waveform-scroll-split) at desktop size.
    // The window is tall enough for the Split viewport to hold one whole 102 px waveform row
    // (root ADR 0231).
    let dir = temp_dir("scroll");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(12)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(920.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    let (first_cid, last_cid) = app.read_with(cx, |this, _| {
        let ch = this.state.visible_waveform_channels();
        (ch[0].id.0, ch.last().unwrap().id.0)
    });

    for (mode, scroll_selector) in [
        (CenterPaneMode::Waveform2D, "waveform-scroll"),
        (CenterPaneMode::Split, "waveform-scroll-split"),
    ] {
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

        let canvas_pos = debug_bounds_dyn(&mut vcx, format!("waveform-canvas-{first_cid}"))
            .unwrap_or_else(|| panic!("missing waveform-canvas-{first_cid} in {mode:?}"))
            .center();
        let scroll_bounds = vcx
            .debug_bounds(scroll_selector)
            .unwrap_or_else(|| panic!("missing {scroll_selector} in {mode:?}"));
        let max_offset = app.read_with(cx, |this, _| this.waveform().scroll_handle().max_offset());
        assert!(
            max_offset.y > px(0.0),
            "{scroll_selector} must overflow vertically in {mode:?}"
        );

        // Zero and horizontal-only unmodified deltas must not zoom (I1).
        simulate_scroll(&mut vcx, canvas_pos, 0.0, 0.0, Modifiers::default());
        simulate_scroll(&mut vcx, canvas_pos, 24.0, 0.0, Modifiers::default());
        app.read_with(cx, |this, _| {
            assert!((this.layout().waveform_time_zoom() - WAVEFORM_TIME_ZOOM_DEFAULT).abs() < 1e-4);
            assert!((this.layout().waveform_zoom() - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4);
        });

        // Continuous unmodified negative vertical scroll over canvas reaches bottom track (I1, I4, A1).
        for _ in 0..20 {
            simulate_scroll(&mut vcx, canvas_pos, 0.0, -160.0, Modifiers::default());
        }

        let (time_after, amp_after, offset_after) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(
            (time_after - WAVEFORM_TIME_ZOOM_DEFAULT).abs() < 1e-4,
            "unmodified canvas scroll must not change waveform_time_zoom in {mode:?} (I1)"
        );
        assert!(
            (amp_after - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4,
            "unmodified canvas scroll must not change waveform_zoom in {mode:?} (I1)"
        );
        assert!(
            offset_after.y < px(0.0),
            "unmodified canvas scroll must move scroll offset down in {mode:?} (offset={offset_after:?})"
        );
        let last_bounds = debug_bounds_dyn(&mut vcx, format!("waveform-canvas-{last_cid}"))
            .unwrap_or_else(|| panic!("missing waveform-canvas-{last_cid} in {mode:?}"));
        assert!(
            last_bounds.bottom() <= scroll_bounds.bottom() + px(2.0)
                && last_bounds.top() >= scroll_bounds.top() - px(2.0),
            "bottom track must enter {scroll_selector} viewport in {mode:?}: last={last_bounds:?}, scroll={scroll_bounds:?}, offset={offset_after:?}, max={max_offset:?}"
        );
    }

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });

    // 2. Narrow SinglePane (320x640, center-narrow-scroll without track_scroll).
    let narrow_window = cx.open_window(size(px(320.0), px(640.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut nvcx = VisualTestContext::from_window(narrow_window.into(), cx);
    nvcx.run_until_parked();
    let napp = narrow_window.root(cx).unwrap();

    napp.update(cx, |this, cx| {
        this.state.center_pane_mode = CenterPaneMode::Waveform2D;
        this.layout_mut_for_test()
            .edit_for_test(|c| c.waveform_zoom = WAVEFORM_ZOOM_DEFAULT);
        this.layout_mut_for_test()
            .edit_for_test(|c| c.waveform_time_zoom = WAVEFORM_TIME_ZOOM_DEFAULT);
        cx.notify();
    });
    nvcx.run_until_parked();

    let narrow_bounds = nvcx
        .debug_bounds("center-narrow-scroll")
        .expect("center-narrow-scroll must exist at 320x640");
    let first_narrow_bounds = debug_bounds_dyn(&mut nvcx, format!("waveform-canvas-{first_cid}"))
        .expect("first waveform-canvas must exist in narrow mode");
    let last_before = debug_bounds_dyn(&mut nvcx, format!("waveform-canvas-{last_cid}"))
        .expect("last waveform-canvas must exist in narrow mode");
    assert!(
        last_before.bottom() > narrow_bounds.bottom(),
        "narrow mode must initially overflow vertically: last_before={last_before:?}, narrow={narrow_bounds:?}"
    );

    let scroll_point = point(
        first_narrow_bounds.center().x,
        first_narrow_bounds
            .center()
            .y
            .min(narrow_bounds.bottom() - px(8.0)),
    );
    let mut reached_bottom_track = false;
    let mut last_after = last_before;
    // The step must be shorter than viewport height - row height, or a row can be skipped over.
    for _ in 0..60 {
        simulate_scroll(&mut nvcx, scroll_point, 0.0, -80.0, Modifiers::default());
        last_after = debug_bounds_dyn(&mut nvcx, format!("waveform-canvas-{last_cid}"))
            .expect("last waveform-canvas must exist after scroll in narrow mode");
        if last_after.bottom() <= narrow_bounds.bottom() + px(2.0)
            && last_after.top() >= narrow_bounds.top() - px(2.0)
        {
            reached_bottom_track = true;
            break;
        }
    }

    let (narrow_time, narrow_amp) = napp.read_with(cx, |this, _| {
        (
            this.layout().waveform_time_zoom(),
            this.layout().waveform_zoom(),
        )
    });
    assert!(
        (narrow_time - WAVEFORM_TIME_ZOOM_DEFAULT).abs() < 1e-4,
        "narrow unmodified scroll must not change waveform_time_zoom"
    );
    assert!(
        (narrow_amp - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4,
        "narrow unmodified scroll must not change waveform_zoom"
    );
    assert!(
        reached_bottom_track && last_after.top() < last_before.top(),
        "bottom track must reach center-narrow-scroll viewport: before={last_before:?}, after={last_after:?}, narrow={narrow_bounds:?}"
    );

    napp.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0214_i2_i3_a2_modifier_scroll_zooms_and_stops_propagation_at_bounds(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("mod");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(12)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    let first_cid = app.read_with(cx, |this, _| this.state.visible_waveform_channels()[0].id.0);
    let canvas_pos = debug_bounds_dyn(&mut vcx, format!("waveform-canvas-{first_cid}"))
        .expect("waveform-canvas bounds must exist")
        .center();
    let header_pos = debug_bounds_dyn(&mut vcx, format!("meter-readout-{first_cid}"))
        .expect("meter-readout bounds must exist")
        .center();

    let cmd = Modifiers {
        platform: true,
        ..Default::default()
    };
    let ctrl = Modifiers {
        control: true,
        ..Default::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let cmd_shift = Modifiers {
        platform: true,
        shift: true,
        ..Default::default()
    };
    let ctrl_shift = Modifiers {
        control: true,
        shift: true,
        ..Default::default()
    };

    for (label, pos) in [("canvas", canvas_pos), ("header", header_pos)] {
        app.update(cx, |this, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_time_zoom = WAVEFORM_TIME_ZOOM_DEFAULT);
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_zoom = WAVEFORM_ZOOM_DEFAULT);
            this.waveform()
                .scroll_handle()
                .set_offset(point(px(0.0), px(-40.0)));
            cx.notify();
        });
        vcx.run_until_parked();

        let (t0, a0, o0) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });

        // Cmd + positive dy -> time zoom in only, no vertical scroll (I3).
        simulate_scroll(&mut vcx, pos, 0.0, 24.0, cmd);
        let (t1, a1, o1) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(t1 > t0, "{label}: Cmd+scroll must increase time zoom");
        assert!(
            (a1 - a0).abs() < 1e-4,
            "{label}: Cmd+scroll must not change amp zoom"
        );
        assert_eq!(o1, o0, "{label}: Cmd+scroll must stop propagation");

        // Ctrl + negative dy -> time zoom out only, no vertical scroll (I3).
        simulate_scroll(&mut vcx, pos, 0.0, -24.0, ctrl);
        let (t2, a2, o2) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(t2 < t1, "{label}: Ctrl+scroll must decrease time zoom");
        assert!(
            (a2 - a1).abs() < 1e-4,
            "{label}: Ctrl+scroll must not change amp zoom"
        );
        assert_eq!(o2, o1, "{label}: Ctrl+scroll must stop propagation");

        // Cmd + horizontal-only delta -> no zoom change, stop propagation (I3).
        simulate_scroll(&mut vcx, pos, 24.0, 0.0, cmd);
        let (t3, a3, o3) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(
            (t3 - t2).abs() < 1e-4,
            "{label}: Cmd+dx must not change time zoom"
        );
        assert!(
            (a3 - a2).abs() < 1e-4,
            "{label}: Cmd+dx must not change amp zoom"
        );
        assert_eq!(o3, o2, "{label}: Cmd+dx must stop propagation");

        // Shift + positive dy -> amp zoom in only, no vertical scroll (I2).
        simulate_scroll(&mut vcx, pos, 0.0, 24.0, shift);
        let (t4, a4, o4) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(a4 > a3, "{label}: Shift+dy must increase amp zoom");
        assert!(
            (t4 - t3).abs() < 1e-4,
            "{label}: Shift+dy must not change time zoom"
        );
        assert_eq!(o4, o3, "{label}: Shift+dy must stop propagation");

        // Shift + horizontal delta (macOS Shift+wheel) -> amp zoom in only (I2).
        simulate_scroll(&mut vcx, pos, 24.0, 0.0, shift);
        let (t5, a5, o5) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(a5 > a4, "{label}: Shift+dx must increase amp zoom");
        assert!(
            (t5 - t4).abs() < 1e-4,
            "{label}: Shift+dx must not change time zoom"
        );
        assert_eq!(o5, o4, "{label}: Shift+dx must stop propagation");

        // Cmd + Shift + negative dy -> amp zoom out only (I2).
        simulate_scroll(&mut vcx, pos, 0.0, -24.0, cmd_shift);
        let (t6, a6, o6) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(a6 < a5, "{label}: Cmd+Shift+dy must decrease amp zoom");
        assert!(
            (t6 - t5).abs() < 1e-4,
            "{label}: Cmd+Shift+dy must not change time zoom"
        );
        assert_eq!(o6, o5, "{label}: Cmd+Shift+dy must stop propagation");

        // Ctrl + Shift + negative dx -> amp zoom out only (I2).
        simulate_scroll(&mut vcx, pos, -24.0, 0.0, ctrl_shift);
        let (t7, a7, o7) = app.read_with(cx, |this, _| {
            (
                this.layout().waveform_time_zoom(),
                this.layout().waveform_zoom(),
                this.waveform().scroll_handle().offset(),
            )
        });
        assert!(a7 < a6, "{label}: Ctrl+Shift+dx must decrease amp zoom");
        assert!(
            (t7 - t6).abs() < 1e-4,
            "{label}: Ctrl+Shift+dx must not change time zoom"
        );
        assert_eq!(o7, o6, "{label}: Ctrl+Shift+dx must stop propagation");

        // At max/min bounds, modifier scrolls must still stop propagation (I2, I3).
        app.update(cx, |this, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_time_zoom = WAVEFORM_TIME_ZOOM_MAX);
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_zoom = WAVEFORM_ZOOM_MAX);
            this.waveform()
                .scroll_handle()
                .set_offset(point(px(0.0), px(-40.0)));
            cx.notify();
        });
        vcx.run_until_parked();
        let off_max = app.read_with(cx, |this, _| this.waveform().scroll_handle().offset());

        simulate_scroll(&mut vcx, pos, 0.0, 24.0, cmd);
        simulate_scroll(&mut vcx, pos, 0.0, 24.0, shift);
        app.read_with(cx, |this, _| {
            assert!((this.layout().waveform_time_zoom() - WAVEFORM_TIME_ZOOM_MAX).abs() < 1e-4);
            assert!((this.layout().waveform_zoom() - WAVEFORM_ZOOM_MAX).abs() < 1e-4);
            assert_eq!(
                this.waveform().scroll_handle().offset(),
                off_max,
                "{label}: max-bound modifier scroll must still stop propagation"
            );
        });

        app.update(cx, |this, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_time_zoom = WAVEFORM_TIME_ZOOM_MIN);
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_zoom = WAVEFORM_ZOOM_MIN);
            this.waveform()
                .scroll_handle()
                .set_offset(point(px(0.0), px(-40.0)));
            cx.notify();
        });
        vcx.run_until_parked();
        let off_min = app.read_with(cx, |this, _| this.waveform().scroll_handle().offset());

        simulate_scroll(&mut vcx, pos, 0.0, -24.0, ctrl);
        simulate_scroll(&mut vcx, pos, 0.0, -24.0, shift);
        app.read_with(cx, |this, _| {
            assert!((this.layout().waveform_time_zoom() - WAVEFORM_TIME_ZOOM_MIN).abs() < 1e-4);
            assert!((this.layout().waveform_zoom() - WAVEFORM_ZOOM_MIN).abs() < 1e-4);
            assert_eq!(
                this.waveform().scroll_handle().offset(),
                off_min,
                "{label}: min-bound modifier scroll must still stop propagation"
            );
        });
    }

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0214_i5_a3_toolbar_click_zoom_remains_unmodified(cx: &mut gpui::TestAppContext) {
    assert_eq!(REGION_DENSITY_BUDGETS.len(), 8);
    assert_eq!(
        region_density_budget(UiRegionId::WaveformToolbar).max_always_visible_controls,
        8
    );

    let dir = temp_dir("click");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(4)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    let off0 = app.read_with(cx, |this, _| this.waveform().scroll_handle().offset());
    click_selector(&mut vcx, "waveform-view-trigger");

    click_selector(&mut vcx, "waveform-time-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_time_zoom() - 1.25).abs() < 1e-4);
        assert!((this.layout().waveform_zoom() - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4);
        assert_eq!(this.waveform().scroll_handle().offset(), off0);
    });
    click_selector(&mut vcx, "waveform-time-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_time_zoom() - WAVEFORM_TIME_ZOOM_DEFAULT).abs() < 1e-4);
    });

    click_selector(&mut vcx, "waveform-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_zoom() - 1.25).abs() < 1e-4);
        assert!((this.layout().waveform_time_zoom() - WAVEFORM_TIME_ZOOM_DEFAULT).abs() < 1e-4);
        assert_eq!(this.waveform().scroll_handle().offset(), off0);
    });
    click_selector(&mut vcx, "waveform-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_zoom() - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4);
    });

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}
