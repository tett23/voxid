//! Integration tests for root ADR 0198:
//! WCAG 2.2 AA contrast (1.4.3 / 1.4.11), non-color state indicators (1.4.1),
//! and OBS password paste support (3.3.8).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, ClipboardItem, VisualTestContext, px, size};
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, InputDevice, NodeGroupConfig, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::engine::audio_edit::encode_wav_f32_stereo;
use voxid::fs::save_config;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::{
    AssetTextField, SettingsTab, VoxidApp, eq_band_handle_visual_spec,
    recording_toggle_presentation,
};
use voxid_gui::ui::accessibility::{
    blend_srgb_over, meets_wcag_aa, meets_wcag_aa_non_text, wcag_contrast_ratio,
};
use voxid_gui::ui::controls::{ControlVisualKind, control_visual_palette};
use voxid_gui::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_CARD, BG_CONTROL_HOVER, BG_DANGER, BG_PANEL,
    BG_TOGGLE_OFF, BG_TRACK, BG_WINDOW, BINAURAL_GUIDE_COLOR, BINAURAL_RING_COLOR, BORDER_HOVER,
    BORDER_SUBTLE, TEXT_DANGER, TEXT_INFO, TEXT_ON_ACCENT, TEXT_ON_BRIGHT, WAVE_PEAK_ALPHA,
    WAVE_PEAK_L, WAVE_PEAK_R,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0198-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in-1".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("Mic 1".to_string()),
                device_id: Some("mic-1".to_string()),
                position: NodePosition { x: 40.0, y: 80.0 },
                enabled: true,
                bypass: false,
                params: Default::default(),
            },
            GraphNodeConfig {
                id: "out-1".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Main".to_string()),
                device_id: Some("main".to_string()),
                position: NodePosition { x: 420.0, y: 80.0 },
                enabled: true,
                bypass: false,
                params: Default::default(),
            },
        ],
        edges: Vec::new(),
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["in-1".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 20.0, y: 20.0 },
        }],
    });
    cfg
}

#[test]
fn adr0198_i1_a1_text_contrast_meets_wcag_aa() {
    let toggle_on = control_visual_palette(ControlVisualKind::SmallToggle { active: true });
    let rec = recording_toggle_presentation(false, true, 1_000);

    let pairs: Vec<(&str, u32, u32)> = vec![
        ("port_chip_highlighted_input", TEXT_ON_BRIGHT, ACCENT_GREEN),
        ("port_chip_highlighted_output", TEXT_ON_BRIGHT, ACCENT_AMBER),
        (
            "small_toggle_active_default",
            toggle_on.default.text_color,
            toggle_on.default.bg_color,
        ),
        (
            "small_toggle_active_hover",
            toggle_on.hover.text_color,
            toggle_on.hover.bg_color,
        ),
        (
            "small_toggle_active_active",
            toggle_on.active.text_color,
            toggle_on.active.bg_color,
        ),
        ("recording_filled_default", rec.text_color, rec.bg_color),
        ("recording_filled_hover", rec.text_color, rec.hover_bg_color),
        (
            "recording_filled_active",
            rec.text_color,
            rec.active_bg_color,
        ),
        ("clip_latched", TEXT_ON_ACCENT, BG_DANGER),
        ("guard_badge", TEXT_DANGER, BG_CARD),
        ("chain_import_error", TEXT_DANGER, BG_CARD),
        ("bgm_playing", TEXT_INFO, BG_CARD),
    ];

    let mut violations = 0usize;
    for (name, fg, bg) in &pairs {
        if !meets_wcag_aa(*fg, *bg) {
            eprintln!(
                "1.4.3 violation: {name} ratio={:.2} (fg=0x{fg:06x}, bg=0x{bg:06x})",
                wcag_contrast_ratio(*fg, *bg)
            );
            violations += 1;
        }
    }
    println!("WCAG_1_4_3_VIOLATIONS={violations}");
    assert_eq!(violations, 0, "1.4.3 text contrast violations must be 0");
}

#[test]
fn adr0198_i2_a2_non_text_contrast_meets_wcag_aa() {
    let peak_l_comp = blend_srgb_over(WAVE_PEAK_L, BG_TRACK, WAVE_PEAK_ALPHA);
    let peak_r_comp = blend_srgb_over(WAVE_PEAK_R, BG_TRACK, WAVE_PEAK_ALPHA);
    assert_eq!(peak_l_comp, 0x277092);
    assert_eq!(peak_r_comp, 0x257b5f);

    const BINAURAL_BG: u32 = 0x10131a;
    let pairs: Vec<(&str, u32, u32)> = vec![
        ("BORDER_SUBTLE/BG_WINDOW", BORDER_SUBTLE, BG_WINDOW),
        ("BORDER_SUBTLE/BG_TRACK", BORDER_SUBTLE, BG_TRACK),
        ("BORDER_SUBTLE/BG_PANEL", BORDER_SUBTLE, BG_PANEL),
        ("BORDER_SUBTLE/BG_CARD", BORDER_SUBTLE, BG_CARD),
        ("BORDER_SUBTLE/BG_TOGGLE_OFF", BORDER_SUBTLE, BG_TOGGLE_OFF),
        ("BORDER_HOVER/BG_WINDOW", BORDER_HOVER, BG_WINDOW),
        ("BORDER_HOVER/BG_TRACK", BORDER_HOVER, BG_TRACK),
        ("BORDER_HOVER/BG_PANEL", BORDER_HOVER, BG_PANEL),
        ("BORDER_HOVER/BG_CARD", BORDER_HOVER, BG_CARD),
        ("BORDER_HOVER/BG_TOGGLE_OFF", BORDER_HOVER, BG_TOGGLE_OFF),
        (
            "BORDER_HOVER/BG_CONTROL_HOVER",
            BORDER_HOVER,
            BG_CONTROL_HOVER,
        ),
        ("fader_thumb_outer/WAVE_PEAK_R", TEXT_ON_BRIGHT, WAVE_PEAK_R),
        ("fader_thumb_outer/ACCENT_BLUE", TEXT_ON_BRIGHT, ACCENT_BLUE),
        ("fader_thumb_inner/BG_WINDOW", TEXT_ON_ACCENT, BG_WINDOW),
        ("wave_peak_l_composited/BG_TRACK", peak_l_comp, BG_TRACK),
        ("wave_peak_r_composited/BG_TRACK", peak_r_comp, BG_TRACK),
        ("port_icon_input/ACCENT_GREEN", TEXT_ON_BRIGHT, ACCENT_GREEN),
        (
            "port_icon_output/ACCENT_AMBER",
            TEXT_ON_BRIGHT,
            ACCENT_AMBER,
        ),
        ("binaural_ring/pad_bg", BINAURAL_RING_COLOR, BINAURAL_BG),
        ("binaural_guide/pad_bg", BINAURAL_GUIDE_COLOR, BINAURAL_BG),
        ("binaural_horizon/pad_bg", BORDER_SUBTLE, BINAURAL_BG),
    ];

    let mut violations = 0usize;
    for (name, fg, bg) in &pairs {
        if !meets_wcag_aa_non_text(*fg, *bg) {
            eprintln!(
                "1.4.11 violation: {name} ratio={:.2} (fg=0x{fg:06x}, bg=0x{bg:06x})",
                wcag_contrast_ratio(*fg, *bg)
            );
            violations += 1;
        }
    }
    println!("WCAG_1_4_11_VIOLATIONS={violations}");
    assert_eq!(
        violations, 0,
        "1.4.11 non-text contrast violations must be 0"
    );
}

#[gpui::test]
fn adr0198_i3_a3_color_independent_indicators(cx: &mut gpui::TestAppContext) {
    let sel = eq_band_handle_visual_spec(true);
    assert_eq!(sel.diameter_px, 12.0);
    assert_eq!(sel.fill_color, ACCENT_AMBER);
    assert_eq!(sel.outer_border_width_px, 2.0);
    assert_eq!(sel.outer_border_color, Some(TEXT_ON_ACCENT));
    assert_eq!(sel.inner_border_width_px, 1.0);
    assert_eq!(sel.inner_border_color, Some(TEXT_ON_BRIGHT));

    let unsel = eq_band_handle_visual_spec(false);
    assert_eq!(unsel.diameter_px, 8.0);
    assert_eq!(unsel.outer_border_width_px, 0.0);
    assert_eq!(unsel.outer_border_color, None);
    assert_eq!(unsel.inner_border_width_px, 0.0);
    assert_eq!(unsel.inner_border_color, None);

    let dir = temp_dir("indicators");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let wav_path = dir.join("foley.wav");
    let wav_bytes =
        encode_wav_f32_stereo(&vec![[0.1_f32, -0.1_f32]; 1_024], 48_000).expect("encode wav");
    fs::write(&wav_path, &wav_bytes).unwrap();

    let window = cx.open_window(size(px(1280.0), px(820.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Waveform clip indicator (latched and unlatched) and EQ curve box exist in Waveform2D mode.
    let first_clip_raw = vcx
        .update_window(window.into(), |root, _window, cx| {
            let app = root.downcast::<VoxidApp>().unwrap();
            app.update(cx, |this, cx| {
                this.state.center_pane_mode = CenterPaneMode::Waveform2D;
                let ch = this
                    .state
                    .channels
                    .first()
                    .expect("sample config should create at least one channel");
                let cid = ch.id;
                // Toggle clip latch via history and ensure re-render stays healthy.
                this.state
                    .histories
                    .entry(cid)
                    .or_insert_with(|| voxid::ui_state::TrackWaveformHistory::new(cid))
                    .clip_latched = true;
                cx.notify();
                cid.0
            })
        })
        .unwrap();
    vcx.run_until_parked();
    let clip_selector = match first_clip_raw {
        0 => "clip-0",
        1 => "clip-1",
        2 => "clip-2",
        other => panic!("unexpected first channel id {other}"),
    };
    assert!(
        vcx.debug_bounds(clip_selector).is_some(),
        "expected {clip_selector} to render"
    );

    // Root ADR 0273 retains the selection frames without adding SEL badges.
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |this, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.node_editor_mut_for_test().select_node("out-1");
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("graph-node-out-1").is_some());
    assert!(vcx.debug_bounds("node-selected-badge-out-1").is_none());
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |this, cx| {
            this.node_editor_mut_for_test().select_group("grp-1");
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("node-group-frame-grp-1").is_some());
    assert!(vcx.debug_bounds("group-state-badge-grp-1").is_none());

    // Foley editor selected EQ band row shows SEL badge.
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |this, cx| {
            this.open_foley_editor_for_path(&wav_path, Some("foley.wav".to_string()));
            let session = this.ui.foley_editor_mut().unwrap_or_else(|| {
                panic!(
                    "foley editor did not open: notice={:?} err={:?}",
                    this.recording_status_notice, this.last_error
                )
            });
            assert!(session.add_eq_band(), "add_eq_band must succeed");
            session.selected_eq_band = 0;
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("foley-eq-band-sel-0").is_some());
}

#[gpui::test]
fn adr0198_i4_i5_a4_obs_password_paste_via_shortcut_and_button(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("obs-paste");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1280.0), px(820.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |this, cx| {
            this.open_settings_panel();
            this.set_settings_tab(SettingsTab::Obs);
            this.forms_mut_for_test()
                .start_editing(AssetTextField::ObsPassword);
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::ObsPassword, "");
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    // Ensure both input and Paste button render with accessible button dimensions.
    assert!(vcx.debug_bounds("settings-obs-password-input").is_some());
    let paste_bounds = vcx
        .debug_bounds("settings-obs-password-paste")
        .expect("settings-obs-password-paste button must render");
    assert!(f32::from(paste_bounds.size.height) >= 28.0);
    assert!(f32::from(paste_bounds.size.width) >= 24.0);

    // 1. Clicking Paste button appends sanitized clipboard text.
    vcx.write_to_clipboard(ClipboardItem::new_string("ab\r\ncd\x00ef".to_string()));
    vcx.simulate_click(paste_bounds.center(), gpui::Modifiers::default());
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |this, _cx| {
            assert_eq!(this.forms().text(AssetTextField::ObsPassword), "abcdef");
        });
    })
    .unwrap();

    // 2. Cmd+V / Ctrl+V appends sanitized text; Alt+Cmd+V is ignored.
    vcx.write_to_clipboard(ClipboardItem::new_string("-12\n34".to_string()));
    let cmd_v = if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    };
    vcx.simulate_keystrokes(cmd_v);
    vcx.run_until_parked();
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |this, _cx| {
            assert_eq!(
                this.forms().text(AssetTextField::ObsPassword),
                "abcdef-1234"
            );
        });
    })
    .unwrap();

    let alt_cmd_v = if cfg!(target_os = "macos") {
        "alt-cmd-v"
    } else {
        "alt-ctrl-v"
    };
    vcx.simulate_keystrokes(alt_cmd_v);
    vcx.run_until_parked();
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |this, _cx| {
            assert_eq!(
                this.forms().text(AssetTextField::ObsPassword),
                "abcdef-1234"
            );
        });
    })
    .unwrap();

    // 3. Empty clipboard string leaves value unchanged.
    vcx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    vcx.simulate_click(paste_bounds.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |this, _cx| {
            assert_eq!(
                this.forms().text(AssetTextField::ObsPassword),
                "abcdef-1234"
            );
        });
    })
    .unwrap();
}
