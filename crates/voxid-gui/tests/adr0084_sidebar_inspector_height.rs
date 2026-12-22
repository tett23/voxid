use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, Modifiers, MouseButton, VisualTestContext, point, px, size};

use voxid::config::{
    INSPECTOR_HEIGHT_DEFAULT_PX, INSPECTOR_HEIGHT_MAX_PX, INSPECTOR_HEIGHT_MIN_PX, UiLayoutConfig,
    VoxidConfig,
};
use voxid::fs::{load_config, save_config};
use voxid_gui::app::{
    PaneHeightDragState, PaneHeightDragTarget, SIDEBAR_LIST_MIN_HEIGHT_PX, VoxidApp,
    apply_pane_height_drag, clamp_inspector_height, effective_panel_height,
};
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0084-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0084_i1_clamp_inspector_height_and_sidebar_list_protection() {
    assert_eq!(INSPECTOR_HEIGHT_MIN_PX, 280.0);
    assert_eq!(INSPECTOR_HEIGHT_DEFAULT_PX, 280.0);
    assert_eq!(INSPECTOR_HEIGHT_MAX_PX, 720.0);
    assert_eq!(SIDEBAR_LIST_MIN_HEIGHT_PX, 120.0);

    assert_eq!(clamp_inspector_height(100.0), INSPECTOR_HEIGHT_MIN_PX);
    assert_eq!(clamp_inspector_height(-50.0), INSPECTOR_HEIGHT_MIN_PX);
    assert_eq!(clamp_inspector_height(999.0), INSPECTOR_HEIGHT_MAX_PX);
    assert_eq!(
        clamp_inspector_height(f32::NAN),
        INSPECTOR_HEIGHT_DEFAULT_PX
    );
    assert_eq!(
        clamp_inspector_height(f32::INFINITY),
        INSPECTOR_HEIGHT_DEFAULT_PX
    );
    assert_eq!(
        clamp_inspector_height(f32::NEG_INFINITY),
        INSPECTOR_HEIGHT_DEFAULT_PX
    );
    assert_eq!(clamp_inspector_height(360.0), 360.0);

    // Small sidebar_body (320 px): effective inspector height shrinks to 200 px so sidebar-scroll keeps 120 px.
    let eff_small = effective_panel_height(
        280.0,
        INSPECTOR_HEIGHT_MIN_PX,
        320.0,
        SIDEBAR_LIST_MIN_HEIGHT_PX,
    );
    assert_eq!(eff_small, 200.0);
    assert!(320.0 - eff_small >= SIDEBAR_LIST_MIN_HEIGHT_PX);

    // Tiny sidebar_body (80 px < 120 px): effective inspector height clamps to 0.0.
    let eff_tiny = effective_panel_height(
        280.0,
        INSPECTOR_HEIGHT_MIN_PX,
        80.0,
        SIDEBAR_LIST_MIN_HEIGHT_PX,
    );
    assert_eq!(eff_tiny, 0.0);

    // Non-positive or non-finite container_height_px falls back to clamp_inspector_height(start_value - dy).
    for bad_h in [0.0, -50.0, f32::NAN, f32::INFINITY] {
        let drag = PaneHeightDragState {
            target: PaneHeightDragTarget::InspectorHeight,
            start_mouse_y: 400.0,
            start_value: 280.0,
            container_height_px: bad_h,
        };
        assert_eq!(apply_pane_height_drag(drag, 340.0), 340.0);
        assert_eq!(apply_pane_height_drag(drag, 600.0), INSPECTOR_HEIGHT_MIN_PX);
    }

    // With container_height_px = 520.0, dragging far upward (dy = -500.0) caps at 520.0 - 120.0 = 400.0.
    let capped_drag = PaneHeightDragState {
        target: PaneHeightDragTarget::InspectorHeight,
        start_mouse_y: 500.0,
        start_value: 280.0,
        container_height_px: 520.0,
    };
    assert_eq!(apply_pane_height_drag(capped_drag, 0.0), 400.0);
}

#[test]
fn adr0084_i2_inspector_drag_isolation_from_other_splitters_and_fader() {
    // Dragging upward (smaller Y) increases inspector height; dragging downward decreases it.
    let drag = PaneHeightDragState {
        target: PaneHeightDragTarget::InspectorHeight,
        start_mouse_y: 500.0,
        start_value: 300.0,
        container_height_px: 800.0,
    };
    assert_eq!(apply_pane_height_drag(drag, 420.0), 380.0);
    assert_eq!(apply_pane_height_drag(drag, 520.0), 280.0);
    assert_eq!(apply_pane_height_drag(drag, 700.0), INSPECTOR_HEIGHT_MIN_PX);
    assert_eq!(
        apply_pane_height_drag(drag, -100.0),
        800.0 - SIDEBAR_LIST_MIN_HEIGHT_PX
    );
}

#[gpui::test]
fn adr0084_i2_app_drag_leaves_other_splitters_and_fader_untouched(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i2-app");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &VoxidConfig::default()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
    app.update(cx, |this, _cx| {
        let orig_split = this.layout().split_ratio();
        let orig_eq = this.layout().eq_panel_height_px();
        let orig_deck = this.layout().deck_height_px();
        assert!(this.dragging_fader.is_none());

        this.layout_mut_for_test()
            .set_height_drag_for_test(PaneHeightDragState {
                target: PaneHeightDragTarget::InspectorHeight,
                start_mouse_y: 500.0,
                start_value: 280.0,
                container_height_px: 700.0,
            });

        assert_eq!(this.layout().split_ratio(), orig_split);
        assert_eq!(this.layout().eq_panel_height_px(), orig_eq);
        assert_eq!(this.layout().deck_height_px(), orig_deck);
        assert!(this.dragging_fader.is_none());
    });
}

#[gpui::test]
fn adr0084_i3_a4_ui_layout_inspector_height_compat_and_clamp(cx: &mut gpui::TestAppContext) {
    // 1. Legacy TOML without `[ui_layout]` defaults inspector_height_px to 280.0.
    let legacy_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256
"#;
    let parsed_legacy = VoxidConfig::from_toml_str(legacy_toml).expect("legacy TOML must parse");
    assert_eq!(
        parsed_legacy.ui_layout.inspector_height_px,
        INSPECTOR_HEIGHT_DEFAULT_PX
    );

    // 2. Existing TOML with `[ui_layout]` missing `inspector_height_px` defaults it to 280.0.
    let partial_layout_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[ui_layout]
split_ratio = 0.62
eq_panel_height_px = 240.0
deck_height_px = 160.0
"#;
    let parsed_partial =
        VoxidConfig::from_toml_str(partial_layout_toml).expect("partial ui_layout TOML must parse");
    assert_eq!(parsed_partial.ui_layout.split_ratio, 0.62);
    assert_eq!(parsed_partial.ui_layout.eq_panel_height_px, 240.0);
    assert_eq!(parsed_partial.ui_layout.deck_height_px, 160.0);
    assert_eq!(
        parsed_partial.ui_layout.inspector_height_px,
        INSPECTOR_HEIGHT_DEFAULT_PX
    );

    // 3. Out-of-range values are clamped on UiLayoutConfig::clamped and VoxidApp startup.
    assert_eq!(
        UiLayoutConfig {
            inspector_height_px: f32::NAN,
            ..Default::default()
        }
        .clamped()
        .inspector_height_px,
        INSPECTOR_HEIGHT_DEFAULT_PX
    );

    for (raw, expected) in [
        (100.0, INSPECTOR_HEIGHT_MIN_PX),
        (999.0, INSPECTOR_HEIGHT_MAX_PX),
    ] {
        let dir = temp_dir("clamp-restore");
        let cfg_path = dir.join("config.toml");
        let cfg = VoxidConfig {
            ui_layout: UiLayoutConfig {
                inspector_height_px: raw,
                ..Default::default()
            },
            ..Default::default()
        };
        save_config(&cfg_path, &cfg).unwrap();

        let app =
            cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
        app.update(cx, |this, _cx| {
            assert_eq!(this.layout().inspector_height_px(), expected);
        });
    }

    // 4. Bridge set_ui_layout clamps and persists inspector_height_px.
    let dir2 = temp_dir("bridge-persist");
    let cfg_path2 = dir2.join("config.toml");
    let rt_dir2 = dir2.join("run");
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path2.clone(), rt_dir2).unwrap();
    bridge.set_ui_layout(UiLayoutConfig {
        inspector_height_px: 380.0,
        ..Default::default()
    });
    assert!(bridge.has_pending_save());
    bridge.flush_pending_save().unwrap();
    let reloaded = load_config(&cfg_path2).unwrap().expect("config saved");
    assert_eq!(reloaded.ui_layout.inspector_height_px, 380.0);
    bridge.shutdown().unwrap();
}

#[gpui::test]
async fn adr0084_i1_i2_i3_a1_a2_a3_gui_divider_drag_persist_and_restore(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("gui-drag");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &VoxidConfig::default()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let list_bounds = vcx
        .debug_bounds("sidebar-scroll")
        .expect("sidebar-scroll bounds must exist");
    let divider_bounds = vcx
        .debug_bounds("inspector-height-divider")
        .expect("inspector-height-divider bounds must exist");
    let insp_bounds = vcx
        .debug_bounds("inspector-scroll")
        .expect("inspector-scroll bounds must exist");

    // Ascending Y order: sidebar-scroll -> inspector-height-divider -> inspector-scroll.
    assert!(list_bounds.origin.y < divider_bounds.origin.y);
    assert!(divider_bounds.origin.y < insp_bounds.origin.y);
    assert!((f32::from(insp_bounds.size.height) - INSPECTOR_HEIGHT_DEFAULT_PX).abs() < 1.5);

    // Drag upward by 100 px -> inspector grows by ~100 px, sidebar-scroll stays >= 120 px.
    let start = divider_bounds.center();
    let up_target = point(start.x, start.y - px(100.0));
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(up_target, Some(MouseButton::Left), Modifiers::default());
    vcx.run_until_parked();

    // Verify other splitters and fader did not change during drag.
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.layout().pane_height_drag().is_some());
            assert!(app.dragging_fader.is_none());
            assert!((app.layout().inspector_height_px() - 380.0).abs() < 1.5);
        })
        .unwrap();

    let list_after_up = vcx.debug_bounds("sidebar-scroll").unwrap();
    let insp_after_up = vcx.debug_bounds("inspector-scroll").unwrap();
    assert!((f32::from(insp_after_up.size.height) - 380.0).abs() < 1.5);
    assert!(f32::from(list_after_up.size.height) >= SIDEBAR_LIST_MIN_HEIGHT_PX);

    // Drag far downward -> inspector must not shrink below 280.0 px.
    let far_down = point(start.x, start.y + px(260.0));
    vcx.simulate_mouse_move(far_down, Some(MouseButton::Left), Modifiers::default());
    vcx.run_until_parked();
    let insp_after_down = vcx.debug_bounds("inspector-scroll").unwrap();
    assert!((f32::from(insp_after_down.size.height) - INSPECTOR_HEIGHT_MIN_PX).abs() < 1.5);

    // Drag back up by 80 px (to ~360.0 px) and release to persist.
    let persist_target = point(start.x, start.y - px(80.0));
    vcx.simulate_mouse_move(
        persist_target,
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    vcx.simulate_mouse_up(persist_target, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();

    let persisted_height = window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.layout().pane_height_drag().is_none());
            assert!(app.has_pending_save());
            app.flush_pending_save().unwrap();
            app.layout().inspector_height_px()
        })
        .unwrap();
    assert!((persisted_height - 360.0).abs() < 1.5);

    // Launch a new VoxidApp instance from the saved config and verify restoration.
    let dir_restore = temp_dir("gui-restore");
    let app_restored = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir_restore)
    });
    app_restored.update(cx, |this, _cx| {
        assert!((this.layout().inspector_height_px() - persisted_height).abs() < 1e-3);
    });

    // Small window check: sidebar-scroll keeps at least 120.0 px and inspector shrinks cleanly.
    let small_dir = temp_dir("gui-small");
    let small_cfg_path = small_dir.join("config.toml");
    save_config(&small_cfg_path, &VoxidConfig::default()).unwrap();
    let small_window = cx.open_window(size(px(1280.0), px(540.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, small_cfg_path, small_dir)
    });
    let mut small_vcx = VisualTestContext::from_window(small_window.into(), cx);
    small_vcx.run_until_parked();
    small_window
        .update(&mut small_vcx, |_app, _window, cx| cx.notify())
        .unwrap();
    small_vcx.run_until_parked();

    let small_list = small_vcx.debug_bounds("sidebar-scroll").unwrap();
    let small_insp = small_vcx.debug_bounds("inspector-scroll").unwrap();
    assert!(f32::from(small_list.size.height) >= SIDEBAR_LIST_MIN_HEIGHT_PX - 1.0);
    assert!(f32::from(small_insp.size.height) < INSPECTOR_HEIGHT_MIN_PX);
}
