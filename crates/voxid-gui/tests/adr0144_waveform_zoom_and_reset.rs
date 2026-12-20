//! Integration tests for ADR 0144: Waveform pane horizontal zoom & node editor 100% reset button
//! (docs/adr/0144-waveform-zoom-and-node-editor-reset-button.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase,
    VisualTestContext, point, px, size,
};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig, WAVEFORM_ZOOM_DEFAULT};
use voxid::fs::save_config;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0144-gui-{label}-{}-{n}",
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
fn adr0144_i4_a1_a4_waveform_and_node_editor_zoom_controls(cx: &mut gpui::TestAppContext) {
    // Structural check (I4 superseded by root ADR 0195): reset buttons must use fixed "Reset 100%" labels.
    let controls_rs = include_str!("../src/ui/controls.rs");
    let waveform_rs = include_str!("../src/app/views/waveform.rs");
    let node_editor_rs = include_str!("../src/node_editor/render.rs");
    assert!(
        controls_rs.contains(r#"pill_button(ids.reset, "Reset 100%", false)"#)
            && waveform_rs.contains(r#"reset: "waveform-zoom-reset""#),
        "waveform-zoom-reset must display fixed \"Reset 100%\" label (I4, ADR 0195)"
    );
    assert!(
        controls_rs.contains(r#"pill_button(ids.reset, "Reset 100%", false)"#)
            && node_editor_rs.contains(r#"reset: "zoom-reset""#),
        "zoom-reset must display fixed \"Reset 100%\" label (I4, A4, ADR 0195)"
    );
    assert!(
        node_editor_rs.contains("zoom-level-label"),
        "node_editor must render separate zoom-level-label (A4)"
    );

    let dir = temp_dir("zc");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(2)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    // Open waveform-view-menu to access waveform zoom controls (ADR 0201).
    click_selector(&mut vcx, "waveform-view-trigger");
    // Waveform2D mode: verify all 4 waveform zoom elements are rendered and functional (A1).
    for sel in [
        "waveform-zoom-out",
        "waveform-zoom-label",
        "waveform-zoom-in",
        "waveform-zoom-reset",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "{sel} must be rendered in waveform-view-menu in Waveform2D mode (A1)"
        );
    }

    click_selector(&mut vcx, "waveform-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.waveform_zoom - 1.25).abs() < 1e-4);
    });

    click_selector(&mut vcx, "waveform-zoom-out");
    click_selector(&mut vcx, "waveform-zoom-out");
    app.read_with(cx, |this, _| {
        assert!((this.waveform_zoom - 0.75).abs() < 1e-4);
    });

    click_selector(&mut vcx, "waveform-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.waveform_zoom - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4);
    });

    // Split mode also renders the waveform zoom controls inside waveform-view-menu (A1).
    app.update(cx, |this, cx| {
        this.close_all_context_menus();
        this.state.center_pane_mode = CenterPaneMode::Split;
        cx.notify();
    });
    vcx.run_until_parked();
    click_selector(&mut vcx, "waveform-view-trigger");
    for sel in [
        "waveform-zoom-out",
        "waveform-zoom-label",
        "waveform-zoom-in",
        "waveform-zoom-reset",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "{sel} must be rendered in Split mode (A1)"
        );
    }

    // NodeEditor mode: verify zoom-level-label and zoom-reset (A4).
    app.update(cx, |this, cx| {
        this.state.center_pane_mode = CenterPaneMode::NodeEditor;
        this.graph_pan = (120.0, -45.0);
        cx.notify();
    });
    vcx.run_until_parked();

    for sel in ["zoom-out", "zoom-level-label", "zoom-in", "zoom-reset"] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "{sel} must be rendered in NodeEditor mode (A4)"
        );
    }

    click_selector(&mut vcx, "zoom-out");
    app.read_with(cx, |this, _| {
        assert!((this.graph_zoom - 0.9).abs() < 1e-4);
    });

    click_selector(&mut vcx, "zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.graph_zoom - 1.0).abs() < 1e-4);
        assert_eq!(this.graph_pan, (0.0, 0.0));
    });

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0144_a2_waveform_scroll_zoom_vs_vertical_scroll(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("sz");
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
    let non_canvas_pos = debug_bounds_dyn(&mut vcx, format!("meter-readout-{first_cid}"))
        .expect("meter-readout bounds must exist")
        .center();
    let (zoom_before, offset_before, max_offset) = app.read_with(cx, |this, _| {
        assert!(
            this.bridge().is_some(),
            "bridge must exist, last_error={:?}",
            this.last_error
        );
        (
            this.waveform_zoom,
            this.waveform_scroll_handle.offset(),
            this.waveform_scroll_handle.max_offset(),
        )
    });
    assert!(
        max_offset.y > px(0.0),
        "waveform-scroll must overflow vertically (max_offset={max_offset:?})"
    );

    // Unmodified scroll outside waveform canvas: vertical scroll only, waveform_zoom unchanged (A2, ADR 0149).
    simulate_scroll_y(&mut vcx, non_canvas_pos, -120.0, Modifiers::default());
    let (zoom_after_unmod, offset_after_unmod) = app.read_with(cx, |this, _| {
        (this.waveform_zoom, this.waveform_scroll_handle.offset())
    });
    assert!((zoom_after_unmod - zoom_before).abs() < 1e-4);
    assert_ne!(
        offset_after_unmod.y, offset_before.y,
        "unmodified scroll outside canvas must scroll waveform-scroll vertically (A2)"
    );

    // Cmd/Ctrl + Shift + scroll: updates vertical amplitude zoom (waveform_zoom) and stops propagation (ADR 0165).
    let cmd_shift_mod = Modifiers {
        platform: true,
        shift: true,
        ..Default::default()
    };
    simulate_scroll_y(&mut vcx, non_canvas_pos, 24.0, cmd_shift_mod);
    let (zoom_after_cmd, offset_after_cmd) = app.read_with(cx, |this, _| {
        (this.waveform_zoom, this.waveform_scroll_handle.offset())
    });
    assert!(
        zoom_after_cmd > zoom_after_unmod,
        "Cmd + Shift + positive scroll must zoom amplitude in (A2)"
    );
    assert_eq!(
        offset_after_cmd, offset_after_unmod,
        "Cmd + Shift + scroll must not change vertical scroll offset (A2)"
    );

    let ctrl_shift_mod = Modifiers {
        control: true,
        shift: true,
        ..Default::default()
    };
    simulate_scroll_y(&mut vcx, non_canvas_pos, -24.0, ctrl_shift_mod);
    let (zoom_after_ctrl, offset_after_ctrl) = app.read_with(cx, |this, _| {
        (this.waveform_zoom, this.waveform_scroll_handle.offset())
    });
    assert!(
        zoom_after_ctrl < zoom_after_cmd,
        "Ctrl + Shift + negative scroll must zoom amplitude out (A2)"
    );
    assert_eq!(
        offset_after_ctrl, offset_after_cmd,
        "Ctrl + Shift + scroll must not change vertical scroll offset (A2)"
    );

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0149_i1_a1_waveform_canvas_scroll_zooms_without_modifier(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("c1");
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

    for mode in [CenterPaneMode::Waveform2D, CenterPaneMode::Split] {
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = mode;
            this.waveform_zoom = WAVEFORM_ZOOM_DEFAULT;
            this.waveform_time_zoom = voxid::config::WAVEFORM_TIME_ZOOM_DEFAULT;
            cx.notify();
        });
        vcx.run_until_parked();

        let canvas_bounds = debug_bounds_dyn(&mut vcx, format!("waveform-canvas-{first_cid}"))
            .unwrap_or_else(|| panic!("waveform-canvas-{first_cid} bounds must exist in {mode:?}"));
        let (zoom_before, offset_before, max_offset) = app.read_with(cx, |this, _| {
            (
                this.waveform_zoom,
                this.waveform_scroll_handle.offset(),
                this.waveform_scroll_handle.max_offset(),
            )
        });
        assert!(
            max_offset.y > px(0.0),
            "waveform scroll must overflow vertically in {mode:?}"
        );

        // Unmodified positive scroll on waveform canvas zooms time zoom in without vertical scroll (ADR 0165).
        simulate_scroll_y(&mut vcx, canvas_bounds.center(), 24.0, Modifiers::default());
        let (zoom_after_in, offset_after_in) = app.read_with(cx, |this, _| {
            (
                this.waveform_time_zoom,
                this.waveform_scroll_handle.offset(),
            )
        });
        assert!(
            zoom_after_in > zoom_before,
            "unmodified positive scroll on canvas must zoom time in in {mode:?} (I1, A1, ADR 0165)"
        );
        assert_eq!(
            offset_after_in, offset_before,
            "unmodified scroll on canvas must stop propagation to vertical scroll in {mode:?} (I1, A1)"
        );

        // Unmodified negative scroll on waveform canvas zooms time zoom out without vertical scroll (ADR 0165).
        simulate_scroll_y(
            &mut vcx,
            canvas_bounds.center(),
            -24.0,
            Modifiers::default(),
        );
        let (zoom_after_out, offset_after_out) = app.read_with(cx, |this, _| {
            (
                this.waveform_time_zoom,
                this.waveform_scroll_handle.offset(),
            )
        });
        assert!(
            zoom_after_out < zoom_after_in,
            "unmodified negative scroll on canvas must zoom time out in {mode:?} (I1, A1, ADR 0165)"
        );
        assert_eq!(
            offset_after_out, offset_after_in,
            "unmodified negative scroll on canvas must not scroll vertically in {mode:?} (I1, A1)"
        );

        // At max time zoom (8.0), positive scroll still stops propagation (I1, ADR 0165).
        app.update(cx, |this, cx| {
            this.waveform_time_zoom = voxid::config::WAVEFORM_TIME_ZOOM_MAX;
            cx.notify();
        });
        vcx.run_until_parked();
        simulate_scroll_y(&mut vcx, canvas_bounds.center(), 24.0, Modifiers::default());
        let (zoom_at_max, offset_at_max) = app.read_with(cx, |this, _| {
            (
                this.waveform_time_zoom,
                this.waveform_scroll_handle.offset(),
            )
        });
        assert!(
            (zoom_at_max - voxid::config::WAVEFORM_TIME_ZOOM_MAX).abs() < 1e-4,
            "time zoom must remain clamped at max in {mode:?} (I1, ADR 0165)"
        );
        assert_eq!(
            offset_at_max, offset_after_out,
            "scroll at max zoom on canvas must still stop propagation in {mode:?} (I1)"
        );
    }

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0149_i2_a2_non_canvas_scroll_preserves_vertical_scroll_and_modifier_zoom(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("nc");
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

    for mode in [CenterPaneMode::Waveform2D, CenterPaneMode::Split] {
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = mode;
            this.waveform_zoom = WAVEFORM_ZOOM_DEFAULT;
            this.waveform_scroll_handle
                .set_offset(point(px(0.0), px(0.0)));
            cx.notify();
        });
        vcx.run_until_parked();

        let header_pos = debug_bounds_dyn(&mut vcx, format!("meter-readout-{first_cid}"))
            .unwrap_or_else(|| panic!("meter-readout-{first_cid} bounds must exist in {mode:?}"))
            .center();
        let (zoom_before, offset_before) = app.read_with(cx, |this, _| {
            (this.waveform_zoom, this.waveform_scroll_handle.offset())
        });

        // Unmodified scroll outside canvas: vertical scroll only (I2, A2).
        simulate_scroll_y(&mut vcx, header_pos, -120.0, Modifiers::default());
        let (zoom_after_unmod, offset_after_unmod) = app.read_with(cx, |this, _| {
            (this.waveform_zoom, this.waveform_scroll_handle.offset())
        });
        assert!(
            (zoom_after_unmod - zoom_before).abs() < 1e-4,
            "unmodified scroll outside canvas must not change waveform_zoom in {mode:?} (I2, A2)"
        );
        assert_ne!(
            offset_after_unmod.y, offset_before.y,
            "unmodified scroll outside canvas must scroll vertically in {mode:?} (I2, A2)"
        );

        // Cmd + Shift + scroll outside canvas: zooms amplitude without vertical scroll (ADR 0165).
        let cmd_shift_mod = Modifiers {
            platform: true,
            shift: true,
            ..Default::default()
        };
        simulate_scroll_y(&mut vcx, header_pos, 24.0, cmd_shift_mod);
        let (zoom_after_cmd, offset_after_cmd) = app.read_with(cx, |this, _| {
            (this.waveform_zoom, this.waveform_scroll_handle.offset())
        });
        assert!(
            zoom_after_cmd > zoom_after_unmod,
            "Cmd + Shift + scroll outside canvas must zoom amplitude in in {mode:?} (I2, A2)"
        );
        assert_eq!(
            offset_after_cmd, offset_after_unmod,
            "Cmd + Shift + scroll outside canvas must not scroll vertically in {mode:?} (I2, A2)"
        );
    }

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0149_a3_waveform_toolbar_zoom_buttons_respond_to_clicks(cx: &mut gpui::TestAppContext) {
    // Structural check (A3): zoom buttons must have .cursor_pointer() and stop_propagation().
    let controls_rs = include_str!("../src/ui/controls.rs");
    let waveform_rs = include_str!("../src/app/views/waveform.rs");
    let zoom_start_idx = controls_rs
        .find("pub fn render_zoom_controls<V: 'static>(")
        .expect("render_zoom_controls must exist in ui/controls.rs");
    let zoom_end_idx = controls_rs[zoom_start_idx..]
        .find("\n}\n")
        .expect("render_zoom_controls closing brace");
    let zoom_section = &controls_rs[zoom_start_idx..zoom_start_idx + zoom_end_idx];
    assert_eq!(
        zoom_section.matches(".cursor_pointer()").count(),
        3,
        "all 3 waveform zoom buttons must set .cursor_pointer() (A3)"
    );
    assert_eq!(
        zoom_section.matches("cx.stop_propagation()").count(),
        3,
        "all 3 waveform zoom buttons must call cx.stop_propagation() in on_click (A3)"
    );
    assert!(
        waveform_rs.contains(r#"zoom_out: "waveform-zoom-out""#),
        "waveform_toolbar must use render_zoom_controls with waveform-zoom-out (A3)"
    );

    let dir = temp_dir("tb");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(2)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    for mode in [CenterPaneMode::Waveform2D, CenterPaneMode::Split] {
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = mode;
            this.waveform_zoom = WAVEFORM_ZOOM_DEFAULT;
            this.waveform_time_zoom = voxid::config::WAVEFORM_TIME_ZOOM_DEFAULT;
            cx.notify();
        });
        vcx.run_until_parked();

        // Open waveform-view-menu to expose waveform-zoom-in / zoom-out (ADR 0201).
        app.update(cx, |this, cx| {
            let _ = this.open_context_menu(voxid_gui::app::ContextMenuState::Overflow {
                menu_id: "waveform-view-menu",
                x: 200.0,
                y: 120.0,
            });
            cx.notify();
        });
        vcx.run_until_parked();
        click_selector(&mut vcx, "waveform-zoom-in");
        app.read_with(cx, |this, _| {
            assert!(
                (this.waveform_zoom - 1.25).abs() < 1e-4,
                "waveform-zoom-in click must zoom to 1.25 in {mode:?} (A3)"
            );
        });

        click_selector(&mut vcx, "waveform-zoom-out");
        click_selector(&mut vcx, "waveform-zoom-out");
        app.read_with(cx, |this, _| {
            assert!(
                (this.waveform_zoom - 0.75).abs() < 1e-4,
                "waveform-zoom-out clicks must zoom to 0.75 in {mode:?} (A3)"
            );
        });

        click_selector(&mut vcx, "waveform-zoom-reset");
        app.read_with(cx, |this, _| {
            assert!(
                (this.waveform_zoom - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4,
                "waveform-zoom-reset click must reset to 1.0 in {mode:?} (A3)"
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
fn adr0153_a1_a2_waveform_vertical_zoom_preserves_timebase_and_scales_amplitude(
    cx: &mut gpui::TestAppContext,
) {
    // Structural check (ADR 0153 + ADR 0165): vertical scaling via waveform_amplitude_ratio and
    // horizontal bucket count via effective_waveform_bucket_count(timebase, waveform_time_zoom).
    let app_rs = include_str!("../src/app/views/waveform.rs");
    let paint_start = app_rs
        .find("pub(in crate::app) fn paint_waveform_canvas(")
        .expect("paint_waveform_canvas must exist");
    let paint_end = app_rs[paint_start..]
        .find("\n}\n")
        .expect("paint_waveform_canvas closing brace");
    let paint_body = &app_rs[paint_start..paint_start + paint_end];
    assert!(
        paint_body.contains("waveform_amplitude_ratio(peak_l_lin, waveform_zoom) * lane_h"),
        "paint_waveform_canvas must scale peak_l via waveform_amplitude_ratio (A1)"
    );
    assert!(
        paint_body.contains("waveform_amplitude_ratio(peak_r_lin, waveform_zoom) * lane_h"),
        "paint_waveform_canvas must scale peak_r via waveform_amplitude_ratio (A1)"
    );
    assert!(
        paint_body.contains("effective_waveform_bucket_count(timebase, waveform_time_zoom)"),
        "paint_waveform_canvas must use effective_waveform_bucket_count for total (ADR 0165)"
    );

    let dir = temp_dir("vz");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(1)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    let first_cid = app.read_with(cx, |this, _| this.state.visible_waveform_channels()[0].id);
    app.update(cx, |this, cx| {
        this.detach_bridge_for_test();
        this.state.timebase = voxid::ui_state::Timebase::Sec2;
        for seq in 1..=250 {
            assert!(
                this.push_waveform_bucket_for_test(voxid::ui_state::WaveformBucket {
                    channel_id: first_cid,
                    seq,
                    peak_l_linear: 0.1,
                    peak_r_linear: 0.08,
                    rms_l_linear: 0.05,
                    rms_r_linear: 0.04,
                    true_peak_dbtp: -20.0,
                    lufs_momentary: -24.0,
                    clipped: false,
                })
            );
        }
        assert!(this.tick_waveform());
        cx.notify();
    });
    vcx.run_until_parked();

    // Open waveform-view-menu to expose waveform-zoom-in / zoom-out (ADR 0201).
    app.update(cx, |this, cx| {
        let _ = this.toggle_overflow_menu("waveform-view-menu", 200.0, 120.0);
        cx.notify();
    });
    vcx.run_until_parked();
    click_selector(&mut vcx, "waveform-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.waveform_zoom - 1.25).abs() < 1e-4);
        assert_eq!(this.state.timebase.visible_bucket_count(), 1_000);
    });
    assert!(
        debug_bounds_dyn(&mut vcx, format!("waveform-canvas-{}", first_cid.0)).is_some(),
        "waveform canvas must remain rendered after vertical zoom in (A1, A2)"
    );

    click_selector(&mut vcx, "waveform-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.waveform_zoom - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4);
        assert_eq!(this.state.timebase.visible_bucket_count(), 1_000);
    });

    let _ = fs::remove_dir_all(&dir);
}
