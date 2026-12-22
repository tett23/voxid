//! Integration tests for ADR 0151: Unify zoom controls between waveform toolbar and node editor
//! (docs/adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{IsZero, Modifiers, VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig, WAVEFORM_ZOOM_DEFAULT};
use voxid::fs::save_config;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0151-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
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

fn shutdown_app(app: &gpui::Entity<VoxidApp>, cx: &mut gpui::TestAppContext, dir: &PathBuf) {
    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(dir);
}

#[gpui::test]
fn adr0151_i1_i4_a1_a2_zoom_button_dimensions_match_across_modes(cx: &mut gpui::TestAppContext) {
    // Structural check (A1): both waveform_toolbar and render_node_editor must call render_zoom_controls.
    let controls_rs = include_str!("../src/ui/controls.rs");
    let app_rs = include_str!("../src/app/views/waveform.rs");
    let node_editor_rs = include_str!("../src/app/views/node_editor/render.rs");
    assert!(
        controls_rs.contains("pub fn render_zoom_controls<V: 'static>("),
        "ui/controls.rs must define render_zoom_controls (A1)"
    );
    assert!(
        app_rs.contains("render_zoom_controls(")
            && app_rs.contains("\"waveform-zoom-out\"")
            && app_rs.contains("\"waveform-zoom-label\"")
            && app_rs.contains("\"waveform-zoom-in\"")
            && app_rs.contains("\"waveform-zoom-reset\""),
        "waveform_toolbar must invoke render_zoom_controls with waveform zoom IDs (A1, I4)"
    );
    assert!(
        node_editor_rs.contains("render_zoom_controls(")
            && node_editor_rs.contains("\"zoom-out\"")
            && node_editor_rs.contains("\"zoom-level-label\"")
            && node_editor_rs.contains("\"zoom-in\"")
            && node_editor_rs.contains("\"zoom-reset\""),
        "render_node_editor must invoke render_zoom_controls with node editor zoom IDs (A1, I4)"
    );

    let dir = temp_dir("dims");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(2)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    // Open waveform-view-menu to expose waveform zoom controls (ADR 0201).
    app.update(cx, |this, cx| {
        let _ = this.toggle_overflow_menu("waveform-view-menu", 200.0, 120.0);
        cx.notify();
    });
    vcx.run_until_parked();

    // Waveform2D mode: collect all 4 bounds.
    let wf_out = vcx
        .debug_bounds("waveform-zoom-out")
        .expect("waveform-zoom-out bounds missing (I4)");
    let wf_label = vcx
        .debug_bounds("waveform-zoom-label")
        .expect("waveform-zoom-label bounds missing (I4)");
    let wf_in = vcx
        .debug_bounds("waveform-zoom-in")
        .expect("waveform-zoom-in bounds missing (I4)");
    let wf_reset = vcx
        .debug_bounds("waveform-zoom-reset")
        .expect("waveform-zoom-reset bounds missing (I4)");
    assert!(!wf_label.size.width.is_zero() && !wf_label.size.height.is_zero());

    // NodeEditor mode: collect all 4 bounds.
    app.update(cx, |this, cx| {
        this.state.center_pane_mode = CenterPaneMode::NodeEditor;
        cx.notify();
    });
    vcx.run_until_parked();

    let ne_out = vcx
        .debug_bounds("zoom-out")
        .expect("zoom-out bounds missing (I4)");
    let ne_label = vcx
        .debug_bounds("zoom-level-label")
        .expect("zoom-level-label bounds missing (I4)");
    let ne_in = vcx
        .debug_bounds("zoom-in")
        .expect("zoom-in bounds missing (I4)");
    let ne_reset = vcx
        .debug_bounds("zoom-reset")
        .expect("zoom-reset bounds missing (I4)");
    assert!(!ne_label.size.width.is_zero() && !ne_label.size.height.is_zero());

    // Compare button dimensions (I1, A2): width and height must match within 1e-3 px.
    for (name, wf, ne) in [
        ("zoom-out", wf_out, ne_out),
        ("zoom-in", wf_in, ne_in),
        ("zoom-reset", wf_reset, ne_reset),
    ] {
        let dw = (f32::from(wf.size.width) - f32::from(ne.size.width)).abs();
        let dh = (f32::from(wf.size.height) - f32::from(ne.size.height)).abs();
        assert!(
            dw < 1e-3,
            "{name} width mismatch: waveform={:?}, node_editor={:?} (I1, A2)",
            wf.size.width,
            ne.size.width
        );
        assert!(
            dh < 1e-3,
            "{name} height mismatch: waveform={:?}, node_editor={:?} (I1, A2)",
            wf.size.height,
            ne.size.height
        );
    }

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0151_i2_a3_zoom_label_width_stable_across_percentages(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("label");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(2)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    // Open waveform-view-menu to expose waveform zoom controls (ADR 0201).
    app.update(cx, |this, cx| {
        let _ = this.toggle_overflow_menu("waveform-view-menu", 200.0, 120.0);
        cx.notify();
    });
    vcx.run_until_parked();

    // Waveform2D mode: 75%, 100%, 400%, 25%
    let mut wf_label_widths = Vec::new();
    let mut wf_reset_xs = Vec::new();
    for zoom in [0.75_f32, 1.0, 4.0, 0.25] {
        app.update(cx, |this, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| c.waveform_zoom = zoom);
            cx.notify();
        });
        vcx.run_until_parked();
        let label = vcx.debug_bounds("waveform-zoom-label").unwrap();
        let reset = vcx.debug_bounds("waveform-zoom-reset").unwrap();
        wf_label_widths.push(f32::from(label.size.width));
        wf_reset_xs.push(f32::from(reset.origin.x));
    }
    for w in &wf_label_widths {
        assert!(
            (*w - wf_label_widths[0]).abs() < 1e-3,
            "waveform-zoom-label width must stay constant across 25%..=400%: {wf_label_widths:?} (I2, A3)"
        );
    }
    for x in &wf_reset_xs {
        assert!(
            (*x - wf_reset_xs[0]).abs() < 1e-3,
            "waveform-zoom-reset X must not shift across 25%..=400%: {wf_reset_xs:?} (A3)"
        );
    }

    // NodeEditor mode: 75%, 100%, 200%, 50%
    app.update(cx, |this, cx| {
        this.state.center_pane_mode = CenterPaneMode::NodeEditor;
        cx.notify();
    });
    vcx.run_until_parked();

    let mut ne_label_widths = Vec::new();
    let mut ne_reset_xs = Vec::new();
    for zoom in [0.75_f32, 1.0, 2.0, 0.5] {
        app.update(cx, |this, cx| {
            this.layout_mut_for_test()
                .edit_for_test(|c| c.graph_zoom = zoom);
            cx.notify();
        });
        vcx.run_until_parked();
        let label = vcx.debug_bounds("zoom-level-label").unwrap();
        let reset = vcx.debug_bounds("zoom-reset").unwrap();
        ne_label_widths.push(f32::from(label.size.width));
        ne_reset_xs.push(f32::from(reset.origin.x));
    }
    for w in &ne_label_widths {
        assert!(
            (*w - ne_label_widths[0]).abs() < 1e-3,
            "zoom-level-label width must stay constant across 50%..=200%: {ne_label_widths:?} (I2, A3)"
        );
    }
    for x in &ne_reset_xs {
        assert!(
            (*x - ne_reset_xs[0]).abs() < 1e-3,
            "zoom-reset X must not shift across 50%..=200%: {ne_reset_xs:?} (A3)"
        );
    }

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0151_i3_a4_zoom_buttons_click_and_stop_propagation(cx: &mut gpui::TestAppContext) {
    // Structural check (I3): render_zoom_controls must apply .cursor_pointer() and cx.stop_propagation() to all 3 buttons.
    let app_rs = include_str!("../src/ui/controls.rs");
    let fn_start = app_rs
        .find("pub fn render_zoom_controls<V: 'static>(")
        .expect("render_zoom_controls must exist in ui/controls.rs");
    let fn_end = app_rs[fn_start..]
        .find("\n}\n")
        .expect("render_zoom_controls closing brace");
    let fn_body = &app_rs[fn_start..fn_start + fn_end];
    assert_eq!(
        fn_body.matches(".cursor_pointer()").count(),
        3,
        "all 3 zoom buttons in render_zoom_controls must set .cursor_pointer() (I3)"
    );
    assert_eq!(
        fn_body.matches("cx.stop_propagation()").count(),
        3,
        "all 3 zoom buttons in render_zoom_controls must call cx.stop_propagation() (I3)"
    );

    let dir = temp_dir("click");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_channels(2)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(cx).unwrap();

    // Waveform2D mode clicks (A4)
    // Open waveform-view-menu to expose waveform zoom controls (ADR 0201).
    app.update(cx, |this, cx| {
        let _ = this.toggle_overflow_menu("waveform-view-menu", 200.0, 120.0);
        cx.notify();
    });
    vcx.run_until_parked();
    click_selector(&mut vcx, "waveform-zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_zoom() - 1.25).abs() < 1e-4);
    });
    click_selector(&mut vcx, "waveform-zoom-out");
    click_selector(&mut vcx, "waveform-zoom-out");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_zoom() - 0.75).abs() < 1e-4);
    });
    click_selector(&mut vcx, "waveform-zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.layout().waveform_zoom() - WAVEFORM_ZOOM_DEFAULT).abs() < 1e-4);
    });

    // NodeEditor mode clicks (A4)
    app.update(cx, |this, cx| {
        this.state.center_pane_mode = CenterPaneMode::NodeEditor;
        this.layout_mut_for_test()
            .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = (80.0, -30.0));
        cx.notify();
    });
    vcx.run_until_parked();

    click_selector(&mut vcx, "zoom-in");
    app.read_with(cx, |this, _| {
        assert!((this.layout().graph_zoom() - 1.1).abs() < 1e-4);
    });
    click_selector(&mut vcx, "zoom-out");
    click_selector(&mut vcx, "zoom-out");
    app.read_with(cx, |this, _| {
        assert!((this.layout().graph_zoom() - 0.9).abs() < 1e-4);
    });
    click_selector(&mut vcx, "zoom-reset");
    app.read_with(cx, |this, _| {
        assert!((this.layout().graph_zoom() - 1.0).abs() < 1e-4);
        assert_eq!(this.layout().graph_pan(), (0.0, 0.0));
    });

    shutdown_app(&app, cx, &dir);
}
