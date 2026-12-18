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
    // Structural check (I4): reset buttons must use fixed "100%" labels.
    let app_rs = include_str!("../src/app.rs");
    let node_editor_rs = include_str!("../src/node_editor.rs");
    assert!(
        app_rs.contains(r#"pill_button("waveform-zoom-reset", "100%", false)"#),
        "waveform-zoom-reset must display fixed \"100%\" label (I4)"
    );
    assert!(
        node_editor_rs.contains(r#"pill_button("zoom-reset", "100%", false)"#),
        "zoom-reset must display fixed \"100%\" label (I4, A4)"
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

    // Waveform2D mode: verify all 4 waveform zoom elements are rendered and functional (A1).
    for sel in [
        "waveform-zoom-out",
        "waveform-zoom-label",
        "waveform-zoom-in",
        "waveform-zoom-reset",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "{sel} must be rendered in Waveform2D mode (A1)"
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

    // Split mode also renders the waveform zoom controls (A1).
    app.update(cx, |this, cx| {
        this.state.center_pane_mode = CenterPaneMode::Split;
        cx.notify();
    });
    vcx.run_until_parked();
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

    let scroll_bounds = vcx
        .debug_bounds("waveform-scroll")
        .expect("waveform-scroll bounds must exist");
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

    // Unmodified scroll: vertical scroll only, waveform_zoom unchanged (A2).
    simulate_scroll_y(
        &mut vcx,
        scroll_bounds.center(),
        -120.0,
        Modifiers::default(),
    );
    let (zoom_after_unmod, offset_after_unmod) = app.read_with(cx, |this, _| {
        (this.waveform_zoom, this.waveform_scroll_handle.offset())
    });
    assert!((zoom_after_unmod - zoom_before).abs() < 1e-4);
    assert_ne!(
        offset_after_unmod.y, offset_before.y,
        "unmodified scroll must scroll waveform-scroll vertically (A2)"
    );

    // Cmd/Ctrl + scroll: updates waveform_zoom and stops propagation to waveform-scroll (A2).
    let cmd_mod = Modifiers {
        platform: true,
        ..Default::default()
    };
    simulate_scroll_y(&mut vcx, scroll_bounds.center(), 24.0, cmd_mod);
    let (zoom_after_cmd, offset_after_cmd) = app.read_with(cx, |this, _| {
        (this.waveform_zoom, this.waveform_scroll_handle.offset())
    });
    assert!(
        zoom_after_cmd > zoom_after_unmod,
        "Cmd + positive scroll must zoom in (A2)"
    );
    assert_eq!(
        offset_after_cmd, offset_after_unmod,
        "Cmd + scroll must not change vertical scroll offset (A2)"
    );

    let ctrl_mod = Modifiers {
        control: true,
        ..Default::default()
    };
    simulate_scroll_y(&mut vcx, scroll_bounds.center(), -24.0, ctrl_mod);
    let (zoom_after_ctrl, offset_after_ctrl) = app.read_with(cx, |this, _| {
        (this.waveform_zoom, this.waveform_scroll_handle.offset())
    });
    assert!(
        zoom_after_ctrl < zoom_after_cmd,
        "Ctrl + negative scroll must zoom out (A2)"
    );
    assert_eq!(
        offset_after_ctrl, offset_after_cmd,
        "Ctrl + scroll must not change vertical scroll offset (A2)"
    );

    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}
