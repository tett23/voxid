//! Integration and conformance tests for ADR 0094:
//! Persist and restore UI layout and display state (I1..I6, A1..A6).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext as _;
use voxid::config::{
    ChannelGroup, DECK_HEIGHT_DEFAULT_PX, EQ_PANEL_HEIGHT_DEFAULT_PX, GRAPH_PAN_MAX, GRAPH_PAN_MIN,
    GRAPH_ZOOM_DEFAULT, GRAPH_ZOOM_MAX, GRAPH_ZOOM_MIN, GroupKind, INSPECTOR_HEIGHT_DEFAULT_PX,
    InputDevice, OutputDevice, SPLIT_RATIO_DEFAULT, SeQueueConfig, UiLayoutConfig, VoxidConfig,
};
use voxid::engine::EngineError;
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, GroupId, SidebarTab, Timebase, WaveformScope};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0094-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config_with_group_and_queue() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.groups.push(ChannelGroup {
        id: "grp-1".to_string(),
        name: "Group 1".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic-1".to_string()],
        enabled: true,
        gain_db: 0.0,
        mute: false,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.se_queues.push(SeQueueConfig {
        id: "se-q-1".to_string(),
        name: "SE Queue 1".to_string(),
        max_queue_len: 8,
    });
    cfg.normalized()
}

#[test]
fn adr0094_i1_a1_legacy_toml_deserializes_with_defaults() {
    let without_ui_layout = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[[groups]]
id = "grp-a"
name = "Group A"
kind = "dca"
member_ids = []
gain_db = 0.0
mute = false
"#;
    let parsed = VoxidConfig::from_toml_str(without_ui_layout).expect("legacy TOML must parse");
    assert_eq!(parsed.ui_layout, UiLayoutConfig::default());
    assert_eq!(parsed.groups.len(), 1);
    assert!(!parsed.groups[0].collapsed);

    let four_fields_only = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[ui_layout]
split_ratio = 0.62
eq_panel_height_px = 260.0
deck_height_px = 180.0
inspector_height_px = 340.0
"#;
    let parsed_four =
        VoxidConfig::from_toml_str(four_fields_only).expect("4-field TOML must parse");
    assert_eq!(parsed_four.ui_layout.split_ratio, 0.62);
    assert_eq!(parsed_four.ui_layout.eq_panel_height_px, 260.0);
    assert_eq!(parsed_four.ui_layout.deck_height_px, 180.0);
    assert_eq!(parsed_four.ui_layout.inspector_height_px, 340.0);
    assert_eq!(
        parsed_four.ui_layout.center_pane_mode,
        CenterPaneMode::Waveform2D
    );
    assert!(parsed_four.ui_layout.right_pane_collapsed);
    assert_eq!(parsed_four.ui_layout.sidebar_tab, SidebarTab::Devices);
    assert!(parsed_four.ui_layout.show_eq_panel);
    assert!(!parsed_four.ui_layout.se_panel_collapsed);
    assert_eq!(parsed_four.ui_layout.se_selected_queue_id, None);
    assert_eq!(parsed_four.ui_layout.waveform_scope, WaveformScope::All);
    assert_eq!(parsed_four.ui_layout.timebase, Timebase::Sec2);
    assert_eq!(parsed_four.ui_layout.graph_zoom, GRAPH_ZOOM_DEFAULT);
    assert_eq!(parsed_four.ui_layout.graph_pan_x, 0.0);
    assert_eq!(parsed_four.ui_layout.graph_pan_y, 0.0);
}

#[test]
fn adr0094_i2_a2_clamps_graph_zoom_and_pan_boundaries() {
    let low = UiLayoutConfig {
        graph_zoom: 0.1,
        graph_pan_x: -200_000.0,
        graph_pan_y: 200_000.0,
        ..Default::default()
    }
    .clamped();
    assert_eq!(low.graph_zoom, GRAPH_ZOOM_MIN);
    assert_eq!(low.graph_pan_x, GRAPH_PAN_MIN);
    assert_eq!(low.graph_pan_y, GRAPH_PAN_MAX);

    let high = UiLayoutConfig {
        graph_zoom: 5.0,
        graph_pan_x: 150_000.0,
        graph_pan_y: -150_000.0,
        ..Default::default()
    }
    .clamped();
    assert_eq!(high.graph_zoom, GRAPH_ZOOM_MAX);
    assert_eq!(high.graph_pan_x, GRAPH_PAN_MAX);
    assert_eq!(high.graph_pan_y, GRAPH_PAN_MIN);

    let non_finite = UiLayoutConfig {
        graph_zoom: f32::NAN,
        graph_pan_x: f32::INFINITY,
        graph_pan_y: f32::NEG_INFINITY,
        ..Default::default()
    }
    .clamped();
    assert_eq!(non_finite.graph_zoom, GRAPH_ZOOM_DEFAULT);
    assert_eq!(non_finite.graph_pan_x, 0.0);
    assert_eq!(non_finite.graph_pan_y, 0.0);

    let inf_zoom = UiLayoutConfig {
        graph_zoom: f32::INFINITY,
        ..Default::default()
    }
    .clamped();
    assert_eq!(inf_zoom.graph_zoom, GRAPH_ZOOM_DEFAULT);
}

#[gpui::test]
fn adr0094_i3_a3_invalid_or_missing_se_queue_falls_back_to_none(cx: &mut gpui::TestAppContext) {
    for raw_queue_id in [
        Some(String::new()),
        Some("   \t ".to_string()),
        Some("deleted-queue".to_string()),
    ] {
        let dir = temp_dir("invalid-queue");
        let cfg_path = dir.join("config.toml");
        let mut cfg = sample_config_with_group_and_queue();
        cfg.ui_layout.se_selected_queue_id = raw_queue_id;
        save_config(&cfg_path, &cfg).unwrap();

        let app =
            cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
        app.update(cx, |this, _cx| {
            assert_eq!(this.layout().se_selected_queue_id(), None);
            if let Some(bridge) = this.bridge_mut() {
                let _ = bridge.shutdown();
            }
        });
    }

    let dir_ok = temp_dir("valid-queue");
    let cfg_path_ok = dir_ok.join("config.toml");
    let mut cfg_ok = sample_config_with_group_and_queue();
    cfg_ok.ui_layout.se_selected_queue_id = Some("se-q-1".to_string());
    save_config(&cfg_path_ok, &cfg_ok).unwrap();

    let app_ok =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path_ok, dir_ok));
    app_ok.update(cx, |this, _cx| {
        assert_eq!(this.layout().se_selected_queue_id(), Some("se-q-1"));
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
}

#[test]
fn adr0094_i4_a5_ui_state_changes_use_debounced_save_without_reload() {
    let dir = temp_dir("debounced");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_group_and_queue()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    let saves_before = bridge.config_save_count();
    assert!(!bridge.has_pending_save());

    // Invalid group id returns InvalidConfig and does not mark dirty.
    let err = bridge
        .set_group_collapsed(GroupId(99), true)
        .expect_err("nonexistent group must fail");
    assert!(matches!(err, EngineError::InvalidConfig(_)));
    assert!(!bridge.has_pending_save());
    assert_eq!(bridge.config_save_count(), saves_before);

    // Valid UI layout and group collapsed updates only schedule debounced save.
    let mut next_layout = bridge.config().ui_layout.clone();
    next_layout.center_pane_mode = CenterPaneMode::Split;
    next_layout.right_pane_collapsed = false;
    next_layout.graph_zoom = 1.5;
    bridge.set_ui_layout(next_layout);
    assert!(bridge.has_pending_save());
    assert_eq!(bridge.config_save_count(), saves_before);

    bridge.set_group_collapsed(GroupId(0), true).unwrap();
    assert!(bridge.has_pending_save());
    assert_eq!(bridge.config_save_count(), saves_before);

    // Shutdown flushes pending save once.
    bridge.shutdown().unwrap();
    assert!(!bridge.has_pending_save());
    assert_eq!(bridge.config_save_count(), saves_before + 1);
}

#[gpui::test]
fn adr0094_i5_a4_roundtrip_persists_and_restores_all_ui_state(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("roundtrip");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_group_and_queue()).unwrap();

    let app1 = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    app1.update(cx, |this, _cx| {
        this.state.center_pane_mode = CenterPaneMode::Split;
        this.state.right_pane_collapsed = false;
        this.layout_mut_for_test()
            .select_sidebar_tab(SidebarTab::Assets);
        this.layout_mut_for_test()
            .edit_for_test(|c| c.show_eq_panel = false);
        this.layout_mut_for_test()
            .edit_for_test(|c| c.se_panel_collapsed = true);
        this.layout_mut_for_test()
            .edit_for_test(|c| c.se_selected_queue_id = Some("se-q-1".to_string()));
        this.state.waveform_scope = WaveformScope::SelectedOnly;
        this.state.timebase = Timebase::Sec10;
        this.layout_mut_for_test()
            .edit_for_test(|c| c.graph_zoom = 1.65);
        this.layout_mut_for_test()
            .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = (-120.5, 48.25));

        let layout = UiLayoutConfig {
            split_ratio: this.layout().split_ratio(),
            eq_panel_height_px: this.layout().eq_panel_height_px(),
            deck_height_px: this.layout().deck_height_px(),
            inspector_height_px: this.layout().inspector_height_px(),
            center_pane_mode: this.state.center_pane_mode,
            right_pane_collapsed: this.state.right_pane_collapsed,
            sidebar_tab: this.layout().sidebar_tab(),
            show_eq_panel: this.layout().show_eq_panel(),
            show_bottom_deck: this.layout().show_bottom_deck(),
            se_panel_collapsed: this.layout().se_panel_collapsed(),
            se_selected_queue_id: this.layout().se_selected_queue_id().map(str::to_string),
            waveform_scope: this.state.waveform_scope,
            timebase: this.state.timebase,
            graph_zoom: this.layout().graph_zoom(),
            graph_pan_x: this.layout().graph_pan().0,
            graph_pan_y: this.layout().graph_pan().1,
            waveform_zoom: this.layout().waveform_zoom(),
            waveform_time_zoom: this.layout().waveform_time_zoom(),
            ui_text_scale: this.layout().ui_text_scale(),
            waveform_refresh_rate: this.layout().waveform_refresh_rate(),
        };
        let bridge = this.bridge_mut().expect("bridge must exist");
        bridge.set_ui_layout(layout);
        bridge.set_group_collapsed(GroupId(0), true).unwrap();
        bridge.shutdown().unwrap();
    });

    let app2 =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app2.update(cx, |this, _cx| {
        assert_eq!(this.state.center_pane_mode, CenterPaneMode::Split);
        assert!(!this.state.right_pane_collapsed);
        assert_eq!(this.layout().sidebar_tab(), SidebarTab::Assets);
        assert!(!this.layout().show_eq_panel());
        assert!(this.layout().se_panel_collapsed());
        assert_eq!(this.layout().se_selected_queue_id(), Some("se-q-1"));
        assert_eq!(this.state.waveform_scope, WaveformScope::SelectedOnly);
        assert_eq!(this.state.timebase, Timebase::Sec10);
        assert!((this.layout().graph_zoom() - 1.65).abs() < 1e-4);
        assert!((this.layout().graph_pan().0 - (-120.5)).abs() < 1e-4);
        assert!((this.layout().graph_pan().1 - 48.25).abs() < 1e-4);
        assert!(this.state.groups[0].collapsed);
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
}

#[test]
fn adr0094_i6_a6_hand_edited_invalid_ui_toml_fails_safe() {
    let hand_edited_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[[groups]]
id = "grp-a"
name = "Group A"
kind = "dca"
member_ids = []
gain_db = 0.0
mute = false
collapsed = "bad"

[ui_layout]
unknown_future_key = "ignored"
split_ratio = "not-a-number"
eq_panel_height_px = false
deck_height_px = "tall"
inspector_height_px = []
center_pane_mode = "typo"
right_pane_collapsed = "yes"
sidebar_tab = "unknown_tab"
show_eq_panel = 123
se_panel_collapsed = "nope"
se_selected_queue_id = 42
waveform_scope = "invalid_scope"
timebase = "1hour"
graph_zoom = "abc"
graph_pan_x = "left"
graph_pan_y = true
"#;
    let parsed = VoxidConfig::from_toml_str(hand_edited_toml).expect("hand-edited TOML must parse");
    parsed.validate().expect("hand-edited TOML must validate");

    assert!(!parsed.groups[0].collapsed);
    assert_eq!(parsed.ui_layout.split_ratio, SPLIT_RATIO_DEFAULT);
    assert_eq!(
        parsed.ui_layout.eq_panel_height_px,
        EQ_PANEL_HEIGHT_DEFAULT_PX
    );
    assert_eq!(parsed.ui_layout.deck_height_px, DECK_HEIGHT_DEFAULT_PX);
    assert_eq!(
        parsed.ui_layout.inspector_height_px,
        INSPECTOR_HEIGHT_DEFAULT_PX
    );
    assert_eq!(
        parsed.ui_layout.center_pane_mode,
        CenterPaneMode::Waveform2D
    );
    assert!(parsed.ui_layout.right_pane_collapsed);
    assert_eq!(parsed.ui_layout.sidebar_tab, SidebarTab::Devices);
    assert!(parsed.ui_layout.show_eq_panel);
    assert!(!parsed.ui_layout.se_panel_collapsed);
    assert_eq!(parsed.ui_layout.se_selected_queue_id, None);
    assert_eq!(parsed.ui_layout.waveform_scope, WaveformScope::All);
    assert_eq!(parsed.ui_layout.timebase, Timebase::Sec2);
    assert_eq!(parsed.ui_layout.graph_zoom, GRAPH_ZOOM_DEFAULT);
    assert_eq!(parsed.ui_layout.graph_pan_x, 0.0);
    assert_eq!(parsed.ui_layout.graph_pan_y, 0.0);
}

#[gpui::test]
fn adr0144_a3_ui_layout_persists_and_recovers_waveform_zoom(cx: &mut gpui::TestAppContext) {
    use voxid::config::{WAVEFORM_ZOOM_DEFAULT, WAVEFORM_ZOOM_MAX, WAVEFORM_ZOOM_MIN};

    let low = UiLayoutConfig {
        waveform_zoom: 0.05,
        ..UiLayoutConfig::default()
    }
    .clamped();
    assert_eq!(low.waveform_zoom, WAVEFORM_ZOOM_MIN);

    let high = UiLayoutConfig {
        waveform_zoom: 8.0,
        ..UiLayoutConfig::default()
    }
    .clamped();
    assert_eq!(high.waveform_zoom, WAVEFORM_ZOOM_MAX);

    let non_finite = UiLayoutConfig {
        waveform_zoom: f32::NAN,
        ..UiLayoutConfig::default()
    }
    .clamped();
    assert_eq!(non_finite.waveform_zoom, WAVEFORM_ZOOM_DEFAULT);

    let invalid_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[ui_layout]
waveform_zoom = "not-a-float"
"#;
    let parsed =
        VoxidConfig::from_toml_str(invalid_toml).expect("invalid waveform_zoom must recover");
    assert_eq!(parsed.ui_layout.waveform_zoom, WAVEFORM_ZOOM_DEFAULT);

    let dir = temp_dir("wfz");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config_with_group_and_queue()).unwrap();

    let app1 = cx.new(|cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    app1.update(cx, |this, _cx| {
        this.layout_mut_for_test()
            .edit_for_test(|c| c.waveform_zoom = 2.25);
        let bridge = this.bridge_mut().expect("bridge must exist");
        let mut layout = bridge.config().ui_layout.clone();
        layout.waveform_zoom = 2.25;
        bridge.set_ui_layout(layout);
        bridge.shutdown().unwrap();
    });

    let app2 =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir));
    app2.update(cx, |this, _cx| {
        assert!((this.layout().waveform_zoom() - 2.25).abs() < 1e-4);
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
}
