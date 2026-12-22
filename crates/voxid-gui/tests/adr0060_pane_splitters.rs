use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;

use voxid::config::{
    DECK_HEIGHT_DEFAULT_PX, DECK_HEIGHT_MAX_PX, DECK_HEIGHT_MIN_PX, EQ_PANEL_HEIGHT_DEFAULT_PX,
    EQ_PANEL_HEIGHT_MAX_PX, EQ_PANEL_HEIGHT_MIN_PX, SPLIT_RATIO_DEFAULT, SPLIT_RATIO_MAX,
    SPLIT_RATIO_MIN, UiLayoutConfig, VoxidConfig,
};
use voxid::fs::{load_config, save_config};
use voxid_gui::app::{
    MAIN_PANE_MIN_HEIGHT_PX, PaneHeightDragState, PaneHeightDragTarget, VoxidApp,
    apply_pane_height_drag, clamp_deck_height, clamp_eq_panel_height, clamp_split_ratio,
    effective_panel_height,
};
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0060-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0060_i1_clamp_split_ratio_and_panel_heights() {
    assert_eq!(clamp_split_ratio(0.0), SPLIT_RATIO_MIN);
    assert_eq!(clamp_split_ratio(-1.0), SPLIT_RATIO_MIN);
    assert_eq!(clamp_split_ratio(1.0), SPLIT_RATIO_MAX);
    assert_eq!(clamp_split_ratio(2.5), SPLIT_RATIO_MAX);
    assert_eq!(clamp_split_ratio(f32::NAN), SPLIT_RATIO_DEFAULT);
    assert_eq!(clamp_split_ratio(f32::INFINITY), SPLIT_RATIO_DEFAULT);
    assert_eq!(clamp_split_ratio(0.65), 0.65);

    assert_eq!(clamp_eq_panel_height(80.0), EQ_PANEL_HEIGHT_MIN_PX);
    assert_eq!(clamp_eq_panel_height(-10.0), EQ_PANEL_HEIGHT_MIN_PX);
    assert_eq!(clamp_eq_panel_height(600.0), EQ_PANEL_HEIGHT_MAX_PX);
    assert_eq!(clamp_eq_panel_height(f32::NAN), EQ_PANEL_HEIGHT_DEFAULT_PX);
    assert_eq!(clamp_eq_panel_height(280.0), 280.0);

    assert_eq!(clamp_deck_height(20.0), DECK_HEIGHT_MIN_PX);
    assert_eq!(clamp_deck_height(-50.0), DECK_HEIGHT_MIN_PX);
    assert_eq!(clamp_deck_height(500.0), DECK_HEIGHT_MAX_PX);
    assert_eq!(clamp_deck_height(f32::NAN), DECK_HEIGHT_DEFAULT_PX);
    assert_eq!(clamp_deck_height(180.0), 180.0);
}

#[test]
fn adr0060_i1_effective_height_prevents_main_pane_collapse() {
    // Small window/container height (360 px) with desired EQ height 420 px:
    // effective height must leave at least MAIN_PANE_MIN_HEIGHT_PX (120 px) for the main pane.
    let eff_eq = effective_panel_height(
        420.0,
        EQ_PANEL_HEIGHT_MIN_PX,
        360.0,
        MAIN_PANE_MIN_HEIGHT_PX,
    );
    assert_eq!(eff_eq, 240.0);
    assert!(360.0 - eff_eq >= MAIN_PANE_MIN_HEIGHT_PX);

    // Very small container (100 px < MAIN_PANE_MIN_HEIGHT_PX) clamps panel to 0.0.
    let eff_tiny = effective_panel_height(
        220.0,
        EQ_PANEL_HEIGHT_MIN_PX,
        100.0,
        MAIN_PANE_MIN_HEIGHT_PX,
    );
    assert_eq!(eff_tiny, 0.0);

    // Non-positive or non-finite container height for SplitRatio drag avoids division by zero.
    for bad_h in [0.0, -100.0, f32::NAN, f32::INFINITY] {
        let drag = PaneHeightDragState {
            target: PaneHeightDragTarget::SplitRatio,
            start_mouse_y: 200.0,
            start_value: 0.62,
            container_height_px: bad_h,
        };
        assert_eq!(apply_pane_height_drag(drag, 280.0), 0.62);
    }

    // Out-of-range start_value is still clamped even on zero container_height_px.
    let out_of_range_drag = PaneHeightDragState {
        target: PaneHeightDragTarget::SplitRatio,
        start_mouse_y: 200.0,
        start_value: 5.0,
        container_height_px: 0.0,
    };
    assert_eq!(
        apply_pane_height_drag(out_of_range_drag, 280.0),
        SPLIT_RATIO_MAX
    );
}

#[test]
fn adr0060_i2_drag_target_isolation_and_delta_direction() {
    // SplitRatio: dragging downward (larger Y) increases top pane ratio.
    let split_drag = PaneHeightDragState {
        target: PaneHeightDragTarget::SplitRatio,
        start_mouse_y: 200.0,
        start_value: 0.5,
        container_height_px: 400.0,
    };
    assert!((apply_pane_height_drag(split_drag, 240.0) - 0.6).abs() < 1e-5);
    assert!((apply_pane_height_drag(split_drag, 160.0) - 0.4).abs() < 1e-5);
    // Extreme downward drag clamps to SPLIT_RATIO_MAX.
    assert_eq!(apply_pane_height_drag(split_drag, 1000.0), SPLIT_RATIO_MAX);
    // Extreme upward drag clamps to SPLIT_RATIO_MIN.
    assert_eq!(apply_pane_height_drag(split_drag, -400.0), SPLIT_RATIO_MIN);

    // EqPanelHeight: dragging upward (smaller Y) increases panel height.
    let eq_drag = PaneHeightDragState {
        target: PaneHeightDragTarget::EqPanelHeight,
        start_mouse_y: 500.0,
        start_value: 220.0,
        container_height_px: 700.0,
    };
    assert_eq!(apply_pane_height_drag(eq_drag, 440.0), 280.0);
    assert_eq!(apply_pane_height_drag(eq_drag, 540.0), 180.0);
    assert_eq!(
        apply_pane_height_drag(eq_drag, 100.0),
        EQ_PANEL_HEIGHT_MAX_PX
    );
    assert_eq!(
        apply_pane_height_drag(eq_drag, 900.0),
        EQ_PANEL_HEIGHT_MIN_PX
    );

    // BottomDeckHeight: dragging upward (smaller Y) increases deck height.
    let deck_drag = PaneHeightDragState {
        target: PaneHeightDragTarget::BottomDeckHeight,
        start_mouse_y: 700.0,
        start_value: 148.0,
        container_height_px: 900.0,
    };
    assert_eq!(apply_pane_height_drag(deck_drag, 650.0), 198.0);
    assert_eq!(apply_pane_height_drag(deck_drag, 730.0), 118.0);
    assert_eq!(apply_pane_height_drag(deck_drag, 300.0), DECK_HEIGHT_MAX_PX);
    assert_eq!(apply_pane_height_drag(deck_drag, 900.0), DECK_HEIGHT_MIN_PX);
}

#[gpui::test]
fn adr0060_i2_i3_app_restore_clamp_and_bridge_pending_save(cx: &mut gpui::TestAppContext) {
    // 1. Legacy TOML without `[ui_layout]` deserializes to default values.
    let legacy_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256
"#;
    let parsed_legacy = VoxidConfig::from_toml_str(legacy_toml).expect("legacy TOML must parse");
    assert_eq!(parsed_legacy.ui_layout, UiLayoutConfig::default());

    // 2. Out-of-range values in config.toml are clamped when restored into VoxidApp.
    let dir = temp_dir("restore");
    let cfg_path = dir.join("config.toml");
    let cfg = VoxidConfig {
        ui_layout: UiLayoutConfig {
            split_ratio: 5.0,
            eq_panel_height_px: 40.0,
            deck_height_px: 999.0,
            ..Default::default()
        },
        ..Default::default()
    };
    save_config(&cfg_path, &cfg).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir));
    app.update(cx, |this, _cx| {
        assert_eq!(this.layout().split_ratio(), SPLIT_RATIO_MAX);
        assert_eq!(this.layout().eq_panel_height_px(), EQ_PANEL_HEIGHT_MIN_PX);
        assert_eq!(this.layout().deck_height_px(), DECK_HEIGHT_MAX_PX);
        assert!(this.layout().pane_height_drag().is_none());
    });

    // 3. GuiEngineBridge::set_ui_layout clamps values, updates config, and sets pending_save.
    let dir2 = temp_dir("persist");
    let cfg_path2 = dir2.join("config.toml");
    let rt_dir2 = dir2.join("run");
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path2.clone(), rt_dir2).unwrap();
    assert!(!bridge.has_pending_save());

    bridge.set_ui_layout(UiLayoutConfig {
        split_ratio: 0.68,
        eq_panel_height_px: 310.0,
        deck_height_px: 204.0,
        ..Default::default()
    });
    assert!(bridge.has_pending_save());
    assert_eq!(bridge.config().ui_layout.split_ratio, 0.68);
    assert_eq!(bridge.config().ui_layout.eq_panel_height_px, 310.0);
    assert_eq!(bridge.config().ui_layout.deck_height_px, 204.0);

    bridge.flush_pending_save().unwrap();
    assert!(!bridge.has_pending_save());

    let reloaded = load_config(&cfg_path2).unwrap().expect("config saved");
    assert_eq!(reloaded.ui_layout.split_ratio, 0.68);
    assert_eq!(reloaded.ui_layout.eq_panel_height_px, 310.0);
    assert_eq!(reloaded.ui_layout.deck_height_px, 204.0);

    bridge.shutdown().unwrap();
}
