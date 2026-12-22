//! Integration tests for ADR 0102: center-toolbar toggle consistency and Split right placement
//! (docs/adr/0102-center-pane-toggle-buttons-and-split-right.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::controls::pill_button_colors;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0102-gui-{label}-{}-{n}",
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
    vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
    vcx.simulate_click(pos, gpui::Modifiers::default());
    vcx.run_until_parked();
}

fn flush_and_save_count(window: gpui::WindowHandle<VoxidApp>, vcx: &mut VisualTestContext) -> u64 {
    window
        .update(vcx, |app, _window, _cx| {
            if let Some(bridge) = app.bridge_mut() {
                bridge.flush_pending_save().unwrap();
            }
            assert!(!app.has_pending_save());
            app.config_save_count()
        })
        .unwrap()
}

#[gpui::test]
fn adr0102_i1_i2_i3_i4_a1_a2_a3_toolbar_order_toggle_and_persist(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("toolbar");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // I1, A1: Button horizontal order must be [Waveform] [Node Editor] [EQ] [Split]
    let wf_bounds = vcx
        .debug_bounds("mode-wf")
        .expect("mode-wf must be rendered");
    let ne_bounds = vcx
        .debug_bounds("mode-ne")
        .expect("mode-ne must be rendered");
    let eq_bounds = vcx
        .debug_bounds("toggle-eq-panel")
        .expect("toggle-eq-panel must be rendered");
    let split_bounds = vcx
        .debug_bounds("mode-split")
        .expect("mode-split must be rendered");
    assert!(
        wf_bounds.left() < ne_bounds.left()
            && ne_bounds.left() < eq_bounds.left()
            && eq_bounds.left() < split_bounds.left(),
        "expected left-to-right order mode-wf ({:?}) < mode-ne ({:?}) < toggle-eq-panel ({:?}) < mode-split ({:?})",
        wf_bounds.left(),
        ne_bounds.left(),
        eq_bounds.left(),
        split_bounds.left(),
    );

    // Verify pill_button_colors distinguishes active vs inactive fill/border
    let active_colors = pill_button_colors(true);
    let inactive_colors = pill_button_colors(false);
    assert_ne!(active_colors, inactive_colors);
    assert_eq!(active_colors.1, 0x1d4ed8);

    // Initial state: Waveform2D, EQ shown
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Waveform2D);
            assert!(app.layout().show_eq_panel());
            assert_eq!(
                app.center_toolbar_active_states(),
                (true, false, true, false)
            );
        })
        .unwrap();

    // Waveform2D + click mode-wf -> no-op, no persist_ui_layout
    let saves_before = flush_and_save_count(window, &mut vcx);
    click_selector(&mut vcx, "mode-wf");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Waveform2D);
            assert_eq!(
                app.center_toolbar_active_states(),
                (true, false, true, false)
            );
            assert!(!app.has_pending_save());
            assert_eq!(app.config_save_count(), saves_before);
        })
        .unwrap();

    // Waveform2D + click mode-ne -> Split (wf, ne, split all active), persist scheduled
    click_selector(&mut vcx, "mode-ne");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Split);
            assert_eq!(app.center_toolbar_active_states(), (true, true, true, true));
            assert!(app.has_pending_save());
        })
        .unwrap();

    // Split + click mode-split -> no-op, no persist_ui_layout
    let saves_before = flush_and_save_count(window, &mut vcx);
    click_selector(&mut vcx, "mode-split");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Split);
            assert_eq!(app.center_toolbar_active_states(), (true, true, true, true));
            assert!(!app.has_pending_save());
            assert_eq!(app.config_save_count(), saves_before);
        })
        .unwrap();

    // Split + click mode-wf -> NodeEditor (only ne active + eq), persist scheduled
    click_selector(&mut vcx, "mode-wf");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::NodeEditor);
            assert_eq!(
                app.center_toolbar_active_states(),
                (false, true, true, false)
            );
            assert!(app.has_pending_save());
        })
        .unwrap();

    // NodeEditor + click mode-ne -> no-op, no persist_ui_layout
    let saves_before = flush_and_save_count(window, &mut vcx);
    click_selector(&mut vcx, "mode-ne");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::NodeEditor);
            assert_eq!(
                app.center_toolbar_active_states(),
                (false, true, true, false)
            );
            assert!(!app.has_pending_save());
            assert_eq!(app.config_save_count(), saves_before);
        })
        .unwrap();

    // NodeEditor + click mode-wf -> Split, persist scheduled
    click_selector(&mut vcx, "mode-wf");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Split);
            assert_eq!(app.center_toolbar_active_states(), (true, true, true, true));
            assert!(app.has_pending_save());
        })
        .unwrap();

    // Split + click mode-ne -> Waveform2D, persist scheduled
    let _ = flush_and_save_count(window, &mut vcx);
    click_selector(&mut vcx, "mode-ne");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Waveform2D);
            assert_eq!(
                app.center_toolbar_active_states(),
                (true, false, true, false)
            );
            assert!(app.has_pending_save());
        })
        .unwrap();

    // Waveform2D + click mode-split -> Split, persist scheduled
    let _ = flush_and_save_count(window, &mut vcx);
    click_selector(&mut vcx, "mode-split");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Split);
            assert!(app.has_pending_save());
        })
        .unwrap();

    // Split + click mode-wf -> NodeEditor, then click toggle-eq-panel -> EQ off while keeping NodeEditor
    let _ = flush_and_save_count(window, &mut vcx);
    click_selector(&mut vcx, "mode-wf");
    let _ = flush_and_save_count(window, &mut vcx);
    click_selector(&mut vcx, "toggle-eq-panel");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::NodeEditor);
            assert!(!app.layout().show_eq_panel());
            assert_eq!(
                app.center_toolbar_active_states(),
                (false, true, false, false)
            );
            assert!(app.has_pending_save());
            if let Some(bridge) = app.bridge_mut() {
                bridge.shutdown().unwrap();
            }
        })
        .unwrap();

    // A3: Restart restores persisted mode and EQ panel state
    let app2 =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app2.update(cx, |app, _cx| {
        assert_eq!(app.state.center_pane_mode, CenterPaneMode::NodeEditor);
        assert!(!app.layout().show_eq_panel());
        if let Some(bridge) = app.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
}
