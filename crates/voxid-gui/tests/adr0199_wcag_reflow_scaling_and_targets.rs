//! Integration tests for root ADR 0199: WCAG 2.2 AA minimum target sizes (2.5.8),
//! text scaling 100%..=200% (1.4.4), text spacing resilience (1.4.12),
//! and 320x640 single-pane reflow + modal/toast clamping (1.4.10).

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Keystroke, Modifiers, VisualTestContext, px, size};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, UI_TEXT_SCALE_DEFAULT, UI_TEXT_SCALE_MAX,
    UI_TEXT_SCALE_MIN, UiLayoutConfig, VoxidConfig,
};
use voxid::engine::audio_edit::encode_wav_f32_stereo;
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, IoDirection, SelectionTarget};
use voxid_gui::app::{
    NarrowReflowPane, ReflowMode, SettingsTab, UiTextScaleShortcut, VoxidApp,
    plan_eq_freq_axis_labels_scaled, plan_shell_reflow_layout, ui_text_scale_shortcut_action,
};
use voxid_gui::ui::accessibility::{TextSpacingSpec, normalize_text_scale, rem_size_px_for_scale};
use voxid_gui::ui::catalog::UiCatalogView;
use voxid_gui::ui::controls::route_column_widths_px;
use voxid_gui::ui::overlay::{ModalFrameSpec, clamp_modal_card_bounds};
use voxid_gui::ui::tokens::{
    BASE_REM_SIZE_PX, BORDER_SUBTLE, LINE_HEIGHT_MIN_RATIO, PANE_DIVIDER_HIT_HEIGHT_PX,
    PANE_DIVIDER_VISUAL_HEIGHT_PX, SHELL_NARROW_REFLOW_BREAKPOINT_PX, WCAG_TARGET_MIN_PX,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx199-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn shutdown_app(app: &gpui::Entity<VoxidApp>, cx: &mut gpui::TestAppContext, dir: &PathBuf) {
    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(dir);
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("in-1", "Mic 1");
    mic.enabled = true;
    cfg.inputs.push(mic);
    cfg.outputs
        .push(OutputDevice::new("out-long", "FOSTEX USB AUDIO HP-A4"));
    cfg.outputs.push(OutputDevice::new("out-short", "Main"));
    cfg.sends.push(voxid::config::MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-long".to_string(),
        level_db: 0.0,
        tap: voxid::config::SendTap::PostFader,
        enabled: true,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("dsp-bin", GraphNodeKind::BinauralPanner, None, 220.0, 80.0),
            node_cfg("dsp-gain", GraphNodeKind::GainPan, None, 420.0, 220.0),
            node_cfg(
                "n-out",
                GraphNodeKind::Output,
                Some("out-long"),
                580.0,
                80.0,
            ),
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "grp-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "grp-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "dsp-gain".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "dsp-gain".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Voice Group".to_string(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 200.0, y: 60.0 },
            node_ids: vec!["dsp-bin".to_string()],
        }],
    });
    cfg.normalized()
}

fn assert_wcag_target(vcx: &mut VisualTestContext, id: &'static str) {
    let size = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{id}`"))
        .size;
    assert!(
        f32::from(size.width) >= WCAG_TARGET_MIN_PX - 1e-3
            && f32::from(size.height) >= WCAG_TARGET_MIN_PX - 1e-3,
        "`{id}` is smaller than {WCAG_TARGET_MIN_PX}: {size:?}"
    );
}

#[gpui::test]
fn adr0199_i1_a1_all_pointer_targets_meet_24px_minimum(cx: &mut gpui::TestAppContext) {
    assert_eq!(PANE_DIVIDER_VISUAL_HEIGHT_PX, 6.0);
    assert_eq!(PANE_DIVIDER_HIT_HEIGHT_PX, WCAG_TARGET_MIN_PX);

    let dir = temp_dir("targets");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    // Select input channel and open Split mode with EQ panel visible to render faders, clip, eq-freq-edit-btn, and splitters.
    app.update(cx, |this, cx| {
        let input_cid = this
            .state
            .channels
            .iter()
            .find(|c| c.direction == IoDirection::Input)
            .expect("input channel")
            .id;
        this.select_target(SelectionTarget::Channel(input_cid));
        this.state.center_pane_mode = CenterPaneMode::Split;
        this.layout_mut_for_test()
            .edit_for_test(|c| c.show_eq_panel = true);
        this.layout_mut_for_test()
            .edit_for_test(|c| c.graph_zoom = 0.5);
        this.layout_mut_for_test()
            .edit_for_test(|c| c.ui_text_scale = 1.0);
        this.add_active_eq_band();
        this.eq_mut_for_test().select_band(0);
        cx.notify();
    });
    vcx.run_until_parked();

    for id in [
        "sb-fader-0",
        "insp-fader-0",
        "clip-0",
        "eq-freq-edit-btn",
        "split-divider",
        "eq-height-divider",
        "inspector-height-divider",
        "deck-height-divider",
        "graph-node-dsp-bin",
        "graph-node-dsp-gain",
        "node-group-frame-grp-1",
    ] {
        assert_wcag_target(&mut vcx, id);
    }
    // The regular controls would be too small here, so the compact view hides them (root ADR 0273).
    for id in ["card-en-dsp-gain", "card-byp-dsp-gain", "group-byp-grp-1"] {
        assert!(vcx.debug_bounds(id).is_none(), "`{id}` in the compact view");
    }

    // Zoomed out, but still with the regular controls.
    app.update(cx, |this, cx| {
        this.layout_mut_for_test()
            .edit_for_test(|c| c.graph_zoom = 0.85);
        cx.notify();
    });
    vcx.run_until_parked();
    for id in [
        "card-en-dsp-bin",
        "card-en-dsp-gain",
        "card-byp-dsp-gain",
        "group-byp-grp-1",
        "group-ungroup-grp-1",
        "port-in-dsp-gain-in",
        "port-out-dsp-gain-out",
    ] {
        assert_wcag_target(&mut vcx, id);
    }

    // Re-check composite boundary: graph_zoom = 0.5 && ui_text_scale = 2.0 (rem_size = 32 px).
    app.update(cx, |this, cx| {
        this.layout_mut_for_test()
            .edit_for_test(|c| c.graph_zoom = 0.5);
        this.set_ui_text_scale(2.0);
        cx.notify();
    });
    vcx.run_until_parked();
    for id in [
        "card-en-dsp-gain",
        "card-byp-dsp-gain",
        "group-byp-grp-1",
        "group-ungroup-grp-1",
    ] {
        let b = vcx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing debug_bounds for `{id}` at zoom=0.5, scale=2.0"));
        assert!(
            f32::from(b.size.width) >= WCAG_TARGET_MIN_PX - 1e-3
                && f32::from(b.size.height) >= WCAG_TARGET_MIN_PX - 1e-3,
            "`{id}` shrunk below 24px at zoom=0.5, scale=2.0: {b:?}"
        );
    }

    // Select binaural node and verify bin-dir-fl / bin-mic-reset >= 24px at 1.0x.
    app.update(cx, |this, cx| {
        this.set_ui_text_scale(1.0);
        this.node_editor_mut_for_test().select_node("dsp-bin");
        cx.notify();
    });
    vcx.run_until_parked();
    for id in ["inline-bin-dir-fl", "inline-bin-mic-reset"] {
        let b = vcx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing debug_bounds for `{id}`"));
        assert!(
            f32::from(b.size.width) >= WCAG_TARGET_MIN_PX - 1e-3
                && f32::from(b.size.height) >= WCAG_TARGET_MIN_PX - 1e-3,
            "`{id}` below 24px: {b:?}"
        );
    }

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0199_i2_a2_ui_text_scale_clamping_shortcuts_and_200_percent_rendering(
    cx: &mut gpui::TestAppContext,
) {
    assert_eq!(normalize_text_scale(f32::NAN), UI_TEXT_SCALE_DEFAULT);
    assert_eq!(normalize_text_scale(0.5), UI_TEXT_SCALE_MIN);
    assert_eq!(normalize_text_scale(1.0), 1.0);
    assert_eq!(normalize_text_scale(1.5), 1.5);
    assert_eq!(normalize_text_scale(2.0), 2.0);
    assert_eq!(normalize_text_scale(3.0), UI_TEXT_SCALE_MAX);
    assert_eq!(rem_size_px_for_scale(2.0), BASE_REM_SIZE_PX * 2.0);

    // TOML fallback on invalid / missing ui_text_scale.
    let parsed_legacy: UiLayoutConfig = toml::from_str("split_ratio = 0.5\n").unwrap();
    assert_eq!(parsed_legacy.ui_text_scale, UI_TEXT_SCALE_DEFAULT);

    let parsed_bad: UiLayoutConfig = toml::from_str("ui_text_scale = \"invalid\"\n").unwrap();
    assert_eq!(parsed_bad.ui_text_scale, UI_TEXT_SCALE_DEFAULT);

    let clamped = UiLayoutConfig {
        ui_text_scale: 5.0,
        ..UiLayoutConfig::default()
    }
    .clamped();
    assert_eq!(clamped.ui_text_scale, UI_TEXT_SCALE_MAX);

    // Shortcut matching.
    let cmd_eq = Keystroke {
        modifiers: Modifiers {
            platform: true,
            ..Modifiers::default()
        },
        key: "=".to_string(),
        key_char: Some("=".to_string()),
    };
    let ctrl_minus = Keystroke {
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        key: "-".to_string(),
        key_char: Some("-".to_string()),
    };
    let ctrl_zero = Keystroke {
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        key: "0".to_string(),
        key_char: Some("0".to_string()),
    };
    assert_eq!(
        ui_text_scale_shortcut_action(&cmd_eq),
        Some(UiTextScaleShortcut::ZoomIn)
    );
    assert_eq!(
        ui_text_scale_shortcut_action(&ctrl_minus),
        Some(UiTextScaleShortcut::ZoomOut)
    );
    assert_eq!(
        ui_text_scale_shortcut_action(&ctrl_zero),
        Some(UiTextScaleShortcut::Reset)
    );

    let dir = temp_dir("scale");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    // Text scale controls reside inside Settings -> Appearance tab (root ADR 0201).
    app.update(cx, |this, cx| {
        this.set_settings_tab(SettingsTab::Appearance);
        this.open_settings_panel();
        cx.notify();
    });
    vcx.run_until_parked();
    for id in [
        "ui-text-scale-out",
        "ui-text-scale-label",
        "ui-text-scale-in",
        "ui-text-scale-reset",
        "ui-text-scale-100",
        "ui-text-scale-125",
        "ui-text-scale-150",
        "ui-text-scale-200",
    ] {
        assert!(
            vcx.debug_bounds(id).is_some(),
            "missing `{id}` in Settings -> Appearance tab"
        );
    }

    let btn_200 = vcx.debug_bounds("ui-text-scale-200").unwrap().center();
    vcx.simulate_click(btn_200, Modifiers::default());
    vcx.run_until_parked();
    app.read_with(cx, |this, _| {
        assert!((this.layout().ui_text_scale() - 2.0).abs() < 1e-5);
    });
    window
        .update(&mut vcx, |_, window, _| {
            assert!((f32::from(window.rem_size()) - 32.0).abs() < 1e-3);
        })
        .unwrap();

    // Cmd/Ctrl + 0 resets to 100% (focus root window first as in desktop app).
    window
        .update(&mut vcx, |this, window, cx| {
            let focus = this.root_focus_handle_for_test();
            window.focus(&focus, cx);
        })
        .unwrap();
    vcx.run_until_parked();
    vcx.simulate_keystrokes("ctrl-0");
    vcx.run_until_parked();
    app.read_with(cx, |this, _| {
        assert!((this.layout().ui_text_scale() - 1.0).abs() < 1e-5);
    });
    window
        .update(&mut vcx, |_, window, _| {
            assert!((f32::from(window.rem_size()) - 16.0).abs() < 1e-3);
        })
        .unwrap();

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0199_i3_a3_text_spacing_tolerance_and_routing_column_alignment(
    cx: &mut gpui::TestAppContext,
) {
    let spacing = TextSpacingSpec::wcag_minimum();
    assert_eq!(spacing.line_height_ratio, LINE_HEIGHT_MIN_RATIO);
    assert!(spacing.char_width_expansion_factor() > 1.0);

    let widths_1x = route_column_widths_px(BASE_REM_SIZE_PX, Some(spacing));
    let widths_2x = route_column_widths_px(BASE_REM_SIZE_PX * 2.0, Some(spacing));
    assert!(widths_2x.toggle_w > widths_1x.toggle_w);
    assert!(widths_2x.tap_w > widths_1x.tap_w);
    assert!(widths_2x.step_w > widths_1x.step_w);

    let labels_1x = plan_eq_freq_axis_labels_scaled(320.0, 1.0, Some(spacing));
    let labels_2x = plan_eq_freq_axis_labels_scaled(320.0, 2.0, Some(spacing));
    assert!(labels_2x.len() <= labels_1x.len());

    let dir = temp_dir("spacing");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    app.update(cx, |this, cx| {
        let input_cid = this
            .state
            .channels
            .iter()
            .find(|c| c.direction == IoDirection::Input)
            .unwrap()
            .id;
        this.select_target(SelectionTarget::Channel(input_cid));
        this.layout_mut_for_test()
            .edit_for_test(|c| c.show_eq_panel = true);
        this.set_ui_text_scale(1.0);
        cx.notify();
    });
    vcx.run_until_parked();

    let axis_inner = vcx
        .debug_bounds("eq-freq-axis-inner")
        .expect("eq-freq-axis-inner bounds");
    assert!(f32::from(axis_inner.size.height) > 0.0);

    let t0 = vcx.debug_bounds("in-route-0-0").unwrap();
    let t1 = vcx.debug_bounds("in-route-0-1").unwrap();
    assert!((f32::from(t0.origin.x) - f32::from(t1.origin.x)).abs() < 1e-3);

    let c0 = vcx.debug_bounds("in-route-controls-0-0").unwrap();
    let c1 = vcx.debug_bounds("in-route-controls-0-1").unwrap();
    assert!((f32::from(c0.right()) - f32::from(c1.right())).abs() < 1e-3);

    // At 200% text scale, EQ axis remains non-collapsed and route controls remain aligned.
    app.update(cx, |this, cx| {
        this.set_ui_text_scale(2.0);
        cx.notify();
    });
    vcx.run_until_parked();
    let axis_inner_2x = vcx.debug_bounds("eq-freq-axis-inner").unwrap();
    assert!(f32::from(axis_inner_2x.size.height) > f32::from(axis_inner.size.height));
    let c0_2x = vcx.debug_bounds("in-route-controls-0-0").unwrap();
    let c1_2x = vcx.debug_bounds("in-route-controls-0-1").unwrap();
    assert!((f32::from(c0_2x.right()) - f32::from(c1_2x.right())).abs() < 1e-3);

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0199_i4_a4_narrow_320x640_single_pane_reflow_without_collapse(cx: &mut gpui::TestAppContext) {
    assert_eq!(
        plan_shell_reflow_layout(320.0, 640.0).mode,
        ReflowMode::SinglePane
    );
    assert_eq!(
        plan_shell_reflow_layout(SHELL_NARROW_REFLOW_BREAKPOINT_PX, 640.0).mode,
        ReflowMode::ThreePane
    );
    assert_eq!(
        plan_shell_reflow_layout(1360.0, 860.0).mode,
        ReflowMode::ThreePane
    );

    let dir = temp_dir("reflow");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(320.0), px(640.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("narrow-pane-tabs").is_some());

    // Workspace tab: waveform-scroll has positive width & height and fits within 320 px.
    let wf = vcx
        .debug_bounds("waveform-scroll")
        .expect("waveform-scroll visible in Workspace tab");
    assert!(f32::from(wf.size.width) > 0.0 && f32::from(wf.size.height) > 0.0);
    assert!(f32::from(wf.right()) <= 320.0 + 1e-2);

    // Channels tab: sidebar-scroll has positive height and fits within 320 px.
    app.update(cx, |this, cx| {
        this.layout_mut_for_test()
            .select_narrow_pane(NarrowReflowPane::Channels);
        cx.notify();
    });
    vcx.run_until_parked();
    let sb = vcx
        .debug_bounds("sidebar-scroll")
        .expect("sidebar-scroll visible in Channels tab");
    assert!(f32::from(sb.size.height) > 0.0);
    assert!(f32::from(sb.right()) <= 320.0 + 1e-2);

    // Voice tab: right-pane-scroll fits within 320 px even when right_pane_collapsed is true.
    app.update(cx, |this, cx| {
        this.layout_mut_for_test()
            .select_narrow_pane(NarrowReflowPane::Voice);
        cx.notify();
    });
    vcx.run_until_parked();
    let rp = vcx
        .debug_bounds("right-pane-scroll")
        .expect("right-pane-scroll visible in Voice tab");
    assert!(f32::from(rp.size.width) > 0.0 && f32::from(rp.right()) <= 320.0 + 1e-2);

    // Deck tab: bottom-bgm-se-deck fits within 320 px.
    app.update(cx, |this, cx| {
        this.layout_mut_for_test()
            .select_narrow_pane(NarrowReflowPane::Deck);
        cx.notify();
    });
    vcx.run_until_parked();
    let deck = vcx
        .debug_bounds("bottom-bgm-se-deck")
        .expect("bottom-bgm-se-deck visible in Deck tab");
    assert!(f32::from(deck.size.height) > 0.0 && f32::from(deck.right()) <= 320.0 + 1e-2);

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0199_i5_a4_modals_and_toasts_clamp_within_320x640_viewport(cx: &mut gpui::TestAppContext) {
    let spec = ModalFrameSpec {
        backdrop_id: "b",
        card_id: "c",
        width_px: 920.0,
        max_height_px: Some(720.0),
        border_color: BORDER_SUBTLE,
    };
    let (cw, ch) = clamp_modal_card_bounds(spec, 320.0, 640.0);
    assert_eq!(cw, 304.0);
    assert_eq!(ch, 624.0);

    let dir = temp_dir("modals");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(320.0), px(640.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    let assert_card_clamped = |vcx: &mut VisualTestContext, card_id: &'static str| {
        let b = vcx
            .debug_bounds(card_id)
            .unwrap_or_else(|| panic!("missing `{card_id}` bounds"));
        assert!(
            f32::from(b.size.width) <= 304.0 + 1e-2,
            "`{card_id}` width {:?} > 304.0",
            b.size.width
        );
        assert!(
            f32::from(b.origin.x) >= 8.0 - 1e-2,
            "`{card_id}` left {:?} < 8.0",
            b.origin.x
        );
        assert!(
            f32::from(b.right()) <= 312.0 + 1e-2,
            "`{card_id}` right {:?} > 312.0",
            b.right()
        );
        assert!(
            f32::from(b.size.height) <= 624.0 + 1e-2,
            "`{card_id}` height {:?} > 624.0",
            b.size.height
        );
    };

    // 1. Settings modal
    app.update(cx, |this, cx| {
        this.set_settings_tab(SettingsTab::Appearance);
        this.open_settings_panel();
        cx.notify();
    });
    vcx.run_until_parked();
    assert_card_clamped(&mut vcx, "settings-panel-modal");

    // 2. Foley editor modal
    let wav_path = dir.join("test-foley.wav");
    let wav_bytes =
        encode_wav_f32_stereo(&vec![[0.1_f32, -0.1_f32]; 1_024], 48_000).expect("encode wav");
    fs::write(&wav_path, &wav_bytes).unwrap();
    app.update(cx, |this, cx| {
        this.close_settings_panel();
        this.open_foley_editor_for_path(&wav_path, Some("Test Foley".to_string()));
        assert!(this.ui.foley_editor().is_some(), "foley editor must open");
        cx.notify();
    });
    vcx.run_until_parked();
    assert_card_clamped(&mut vcx, "foley-editor-modal");

    // 3. Chain export modal
    app.update(cx, |this, cx| {
        this.ui.close_overlay();
        this.open_chain_export_modal();
        cx.notify();
    });
    vcx.run_until_parked();
    assert_card_clamped(&mut vcx, "chain-export-modal");

    // 4. Chain toast fits within viewport width
    app.update(cx, |this, cx| {
        this.close_chain_export_modal();
        this.chain_toast = Some(voxid_gui::chain_ui::ChainToastState {
            message: "Imported chain configuration successfully with undo available.".to_string(),
            can_undo: true,
        });
        cx.notify();
    });
    vcx.run_until_parked();
    let toast = vcx.debug_bounds("chain-toast").expect("chain-toast bounds");
    assert!(f32::from(toast.right()) <= 320.0 + 1e-2);
    assert!(f32::from(toast.origin.x) >= 0.0 - 1e-2);

    shutdown_app(&app, cx, &dir);

    // 5. Catalog preview controls work at 200%, 1.4.12 spacing, and 320x640 reflow.
    let cat_win = cx.open_window(size(px(320.0), px(640.0)), |_window, _cx| {
        UiCatalogView::new()
    });
    let mut cat_vcx = VisualTestContext::from_window(cat_win.into(), cx);
    cat_win
        .update(&mut cat_vcx, |view, _, cx| {
            view.set_preview_text_scale(2.0);
            view.set_preview_wcag_spacing(true);
            view.set_preview_narrow_320(true);
            cx.notify();
        })
        .unwrap();
    cat_vcx.run_until_parked();
    for id in [
        "catalog-scale-100",
        "catalog-scale-200",
        "catalog-spacing-wcag",
        "catalog-reflow-320",
    ] {
        assert!(cat_vcx.debug_bounds(id).is_some(), "missing `{id}`");
    }
}
