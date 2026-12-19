//! Integration tests for ADR 0179: unified hover and active visual feedback
//! for UI controls (docs/adr/0179-ui-control-hover-and-active-feedback.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::IoDirection;
use voxid_gui::app::{RecordingToggleStyle, VoxidApp, recording_toggle_presentation};
use voxid_gui::ui::accessibility::wcag_contrast_ratio;
use voxid_gui::ui::controls::{ControlVisualKind, control_visual_palette, pill_button_colors};
use voxid_gui::ui::tokens::{
    ACCENT_RED, BG_CARD, BG_CONTROL_ACTIVE, BG_CONTROL_HOVER, BG_DANGER, BG_DANGER_ACTIVE,
    BG_DANGER_HOVER, BG_GHOST_ACTIVE, BG_GHOST_HOVER, BG_REC_IDLE_ACTIVE, BG_SELECTED,
    BG_SELECTED_ACTIVE, BG_SELECTED_HOVER, BG_TOGGLE_OFF, BG_TOGGLE_OFF_ACTIVE,
    BG_TOGGLE_OFF_HOVER, BORDER_DANGER_HOVER, BORDER_HOVER, BORDER_SELECTED_HOVER,
    PRIMARY_ACTION_MIN_HEIGHT_PX, TEXT_ON_ACCENT, WCAG_AA_MIN_CONTRAST_RATIO, WCAG_TARGET_MIN_PX,
};

const ACCENT_BLUE_HEX: u32 = 0x3b82f6;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0179-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fn_body<'a>(src: &'a str, signature: &str) -> &'a str {
    let start = src
        .find(signature)
        .unwrap_or_else(|| panic!("missing function signature: {signature}"));
    let end = src[start..]
        .find("\n}\n")
        .unwrap_or_else(|| panic!("missing closing brace for: {signature}"));
    &src[start..start + end]
}

fn all_variants() -> [ControlVisualKind; 9] {
    [
        ControlVisualKind::Secondary,
        ControlVisualKind::Selected,
        ControlVisualKind::Danger,
        ControlVisualKind::SmallIconToggle { active: false },
        ControlVisualKind::SmallIconToggle { active: true },
        ControlVisualKind::SmallToggle { active: false },
        ControlVisualKind::SmallToggle { active: true },
        ControlVisualKind::MenuItem,
        ControlVisualKind::Disabled,
    ]
}

#[test]
fn adr0179_i1_i2_palettes_distinguish_states_and_freeze_disabled() {
    for kind in all_variants() {
        let p = control_visual_palette(kind);
        if kind == ControlVisualKind::Disabled {
            assert!(p.is_disabled, "{kind:?} must set is_disabled = true (I2)");
            assert_eq!(p.hover, p.default, "{kind:?} hover must equal default (I2)");
            assert_eq!(
                p.active, p.default,
                "{kind:?} active must equal default (I2)"
            );
            continue;
        }

        assert!(!p.is_disabled, "{kind:?} must set is_disabled = false (I1)");
        assert_ne!(
            p.default.bg_color, p.active.bg_color,
            "{kind:?} default and active bg colors must differ (I1)"
        );
        assert!(
            p.hover.bg_color != p.active.bg_color || p.hover.border_color != p.active.border_color,
            "{kind:?} hover and active must differ in bg or border (I1)"
        );
        if kind != (ControlVisualKind::SmallToggle { active: true }) {
            assert!(
                p.default.bg_color != p.hover.bg_color
                    || p.default.border_color != p.hover.border_color,
                "{kind:?} default and hover must differ in bg or border (I1)"
            );
        }
    }

    // Spot-check exact token values from ADR 0179 palette table.
    let secondary = control_visual_palette(ControlVisualKind::Secondary);
    assert_eq!(secondary.hover.bg_color, BG_CONTROL_HOVER);
    assert_eq!(secondary.active.bg_color, BG_CONTROL_ACTIVE);

    let selected = control_visual_palette(ControlVisualKind::Selected);
    assert_eq!(selected.default.bg_color, BG_SELECTED);
    assert_eq!(selected.hover.bg_color, BG_SELECTED_HOVER);
    assert_eq!(selected.hover.border_color, Some(BORDER_SELECTED_HOVER));
    assert_eq!(selected.active.bg_color, BG_SELECTED_ACTIVE);
    assert_eq!(selected.default.text_color, TEXT_ON_ACCENT);

    let danger = control_visual_palette(ControlVisualKind::Danger);
    assert_eq!(danger.default.bg_color, BG_DANGER);
    assert_eq!(danger.hover.bg_color, BG_DANGER_HOVER);
    assert_eq!(danger.hover.border_color, Some(BORDER_DANGER_HOVER));
    assert_eq!(danger.active.bg_color, BG_DANGER_ACTIVE);

    let icon_off = control_visual_palette(ControlVisualKind::SmallIconToggle { active: false });
    assert_eq!(icon_off.default.bg_color, BG_CARD);
    assert_eq!(icon_off.hover.border_color, Some(BORDER_HOVER));
    assert_eq!(icon_off.active.bg_color, BG_CONTROL_ACTIVE);

    let icon_on = control_visual_palette(ControlVisualKind::SmallIconToggle { active: true });
    assert_eq!(icon_on.default.bg_color, BG_SELECTED);
    assert_eq!(icon_on.hover.bg_color, BG_SELECTED_HOVER);
    assert_eq!(icon_on.active.bg_color, BG_SELECTED_ACTIVE);
    assert_eq!(icon_on.default.text_color, TEXT_ON_ACCENT);

    let toggle_off = control_visual_palette(ControlVisualKind::SmallToggle { active: false });
    assert_eq!(toggle_off.default.bg_color, BG_TOGGLE_OFF);
    assert_eq!(toggle_off.hover.bg_color, BG_TOGGLE_OFF_HOVER);
    assert_eq!(toggle_off.active.bg_color, BG_TOGGLE_OFF_ACTIVE);

    let toggle_on = control_visual_palette(ControlVisualKind::SmallToggle { active: true });
    assert_eq!(toggle_on.default.bg_color, ACCENT_BLUE_HEX);
    assert_eq!(toggle_on.hover.bg_color, ACCENT_BLUE_HEX);
    assert_eq!(toggle_on.active.bg_color, BG_SELECTED_HOVER);

    let menu = control_visual_palette(ControlVisualKind::MenuItem);
    assert_eq!(menu.hover.bg_color, BG_GHOST_HOVER);
    assert_eq!(menu.active.bg_color, BG_GHOST_ACTIVE);

    // ADR 0102 compatibility.
    assert_eq!(pill_button_colors(true).1, BG_SELECTED);

    // Recording toggle presentation active colors and BrowserDemoDisabled freeze (I1, I2).
    let idle = recording_toggle_presentation(false, false, 0);
    assert_eq!(idle.style, RecordingToggleStyle::IdleOutlined);
    assert_eq!(idle.active_bg_color, BG_REC_IDLE_ACTIVE);
    assert_eq!(idle.active_border_color, ACCENT_RED);
    assert_ne!(idle.bg_color, idle.active_bg_color);

    let rec = recording_toggle_presentation(false, true, 5_000);
    assert_eq!(rec.style, RecordingToggleStyle::RecordingFilled);
    assert_eq!(rec.active_bg_color, BG_DANGER_HOVER);
    assert_eq!(rec.active_border_color, ACCENT_RED);
    assert_ne!(rec.bg_color, rec.active_bg_color);

    let demo = recording_toggle_presentation(true, false, 0);
    assert_eq!(demo.style, RecordingToggleStyle::BrowserDemoDisabled);
    assert_eq!(demo.hover_bg_color, demo.bg_color);
    assert_eq!(demo.hover_border_color, demo.border_color);
    assert_eq!(demo.active_bg_color, demo.bg_color);
    assert_eq!(demo.active_border_color, demo.border_color);
}

#[test]
fn adr0179_i3_palettes_meet_wcag_aa_contrast() {
    for kind in all_variants() {
        if kind == (ControlVisualKind::SmallToggle { active: true }) {
            // ADR 0110 compatibility: ON toggle keeps ACCENT_BLUE on default/hover.
            let p = control_visual_palette(kind);
            let active_ratio = wcag_contrast_ratio(p.active.text_color, p.active.bg_color);
            assert!(
                active_ratio >= WCAG_AA_MIN_CONTRAST_RATIO,
                "{kind:?} active contrast {active_ratio:.2} < {WCAG_AA_MIN_CONTRAST_RATIO} (I3)"
            );
            continue;
        }
        let p = control_visual_palette(kind);
        for (state, style) in [
            ("default", p.default),
            ("hover", p.hover),
            ("active", p.active),
        ] {
            let ratio = wcag_contrast_ratio(style.text_color, style.bg_color);
            assert!(
                ratio >= WCAG_AA_MIN_CONTRAST_RATIO,
                "{kind:?} {state} contrast {ratio:.2} < {WCAG_AA_MIN_CONTRAST_RATIO} (fg=0x{:06x}, bg=0x{:06x}) (I3)",
                style.text_color,
                style.bg_color
            );
        }
    }

    // Recording toggle idle/active states meet WCAG AA on active bg.
    let idle = recording_toggle_presentation(false, false, 0);
    assert!(
        wcag_contrast_ratio(idle.text_color, idle.active_bg_color) >= WCAG_AA_MIN_CONTRAST_RATIO
    );
    let rec = recording_toggle_presentation(false, true, 1_000);
    assert!(wcag_contrast_ratio(rec.text_color, rec.active_bg_color) >= WCAG_AA_MIN_CONTRAST_RATIO);
}

#[test]
fn adr0179_i4_a2_helpers_and_interactive_sites_apply_single_feedback() {
    fn read_tree(dir: &std::path::Path, out: &mut String) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read_tree(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
                && path.file_name().and_then(|n| n.to_str()) != Some("tests.rs")
            {
                out.push_str(&fs::read_to_string(&path).unwrap());
                out.push('\n');
            }
        }
    }
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let controls_rs = include_str!("../src/ui/controls.rs");
    let mut app_combined = String::new();
    let mut node_combined = String::new();
    read_tree(&src_dir.join("app"), &mut app_combined);
    read_tree(&src_dir.join("node_editor"), &mut node_combined);
    let app_rs = app_combined.as_str();
    let node_rs = node_combined.as_str();
    let node_render_rs = include_str!("../src/node_editor/render.rs");
    let chain_rs = include_str!("../src/chain_ui.rs");
    let foley_rs = include_str!("../src/foley_editor.rs");

    // 1. apply_button_feedback registers cursor_pointer, hover, active exactly once each.
    let apply_body = fn_body(controls_rs, "pub fn apply_button_feedback(");
    assert_eq!(apply_body.matches(".cursor_pointer()").count(), 1);
    assert_eq!(apply_body.matches(".hover(").count(), 1);
    assert_eq!(apply_body.matches(".active(").count(), 1);

    // 2. apply_disabled_feedback sets cursor_default + opacity(0.5) and never registers hover/active.
    let disabled_body = fn_body(controls_rs, "pub fn apply_disabled_feedback(");
    assert_eq!(disabled_body.matches(".cursor_default()").count(), 1);
    assert_eq!(disabled_body.matches(".opacity(0.5)").count(), 1);
    assert_eq!(disabled_body.matches(".hover(").count(), 0);
    assert_eq!(disabled_body.matches(".active(").count(), 0);

    // 3. Common helpers delegate to apply_button_feedback / apply_disabled_feedback.
    for sig in [
        "pub fn button_scaled(",
        "pub fn icon_button(",
        "pub fn toggle_button(",
    ] {
        let body = fn_body(controls_rs, sig);
        assert!(
            body.contains("apply_button_feedback("),
            "{sig} must delegate to apply_button_feedback (I4)"
        );
        assert_eq!(
            body.matches(".hover(").count(),
            0,
            "{sig} must not call .hover( directly to avoid double registration (I4)"
        );
    }

    let icon_body = fn_body(controls_rs, "pub fn icon_button(");
    assert!(
        icon_body.contains(".border_1()"),
        "icon_button must set .border_1() to prevent 2px shift"
    );

    for sig in ["pub fn button_disabled(", "pub fn small_toggle_disabled("] {
        let body = fn_body(controls_rs, sig);
        assert!(
            body.contains("apply_disabled_feedback(")
                || body.contains("ControlVisualKind::Disabled"),
            "{sig} must use disabled feedback (I2)"
        );
        assert_eq!(body.matches(".hover(").count(), 0);
        assert_eq!(body.matches(".active(").count(), 0);
    }

    // 4. Only apply_button_feedback and the vertical/horizontal splitter may call .hover( across all UI/feature modules.
    let total_hovers = [controls_rs, app_rs, node_rs, chain_rs, foley_rs]
        .into_iter()
        .map(|s| s.matches(".hover(").count())
        .sum::<usize>();
    assert_eq!(
        total_hovers, 2,
        "only apply_button_feedback and pane splitter should call .hover( directly; found {total_hovers} (I4)"
    );
    assert_eq!(node_rs.matches(".hover(").count(), 0);
    assert_eq!(chain_rs.matches(".hover(").count(), 0);
    assert_eq!(foley_rs.matches(".hover(").count(), 0);

    // 5. Representative fixed sites use the unified helpers.
    assert!(
        app_rs.contains(
            "pill_button_danger(\n                                    \"consent-confirm-btn\""
        ) || app_rs.contains("pill_button_danger(\"consent-confirm-btn\""),
        "consent-confirm-btn must use pill_button_danger (I5, A2)"
    );
    assert!(
        app_rs.contains("pill_button_danger(\"ctx-ch-delete\""),
        "ctx-ch-delete must use pill_button_danger (A2)"
    );
    assert!(
        node_rs.contains("pill_button_danger(\"ctx-edge-delete\""),
        "ctx-edge-delete must use pill_button_danger (A2)"
    );
    assert!(
        node_rs.contains("pill_button_danger(\"ctx-node-delete\""),
        "ctx-node-delete must use pill_button_danger (A2)"
    );
    assert!(
        node_rs.contains("pill_button_danger(\"ctx-group-ungroup\""),
        "ctx-group-ungroup must use pill_button_danger (A2)"
    );
    assert!(
        node_rs.contains("small_icon_toggle(\"inline-graph-param-close\"")
            || node_rs.contains("small_icon_toggle(\n                                        \"inline-graph-param-close\""),
        "inline-graph-param-close must use small_icon_toggle (A2)"
    );

    let port_chip_body = fn_body(node_render_rs, "    pub(super) fn render_graph_port_chip(");
    assert!(port_chip_body.contains(".border_1()"));
    assert!(port_chip_body.contains("apply_interactive_feedback("));

    assert!(
        foley_rs.contains("apply_interactive_feedback("),
        "foley-eq-band-* must call apply_interactive_feedback (A2)"
    );
    assert!(
        app_rs.contains("recording-target-link")
            && app_rs.contains("apply_interactive_feedback(")
            && app_rs.contains("apply_disabled_feedback("),
        "recording-toggle / recording-target-link / SE pad must use feedback helpers (A2)"
    );
}

#[gpui::test]
fn adr0179_i5_a2_consent_confirm_and_disabled_buttons_render(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("render");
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

    // Open channel context menu and click Delete to display consent-confirm-btn.
    let input_cid = window
        .read_with(&vcx, |this, _| {
            this.state
                .channels
                .iter()
                .find(|c| c.direction == IoDirection::Input)
                .expect("input channel must exist")
                .id
        })
        .unwrap();
    window
        .update(&mut vcx, |this, _, cx| {
            this.open_channel_context_menu(input_cid, 120.0, 200.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let del_pos = vcx
        .debug_bounds("ctx-ch-delete")
        .expect("ctx-ch-delete should appear in context menu")
        .center();
    vcx.simulate_click(del_pos, gpui::Modifiers::default());
    vcx.run_until_parked();

    let confirm_bounds = vcx
        .debug_bounds("consent-confirm-btn")
        .expect("consent-confirm-btn should appear in consent modal");
    let width: f32 = confirm_bounds.size.width.into();
    let height: f32 = confirm_bounds.size.height.into();
    assert!(
        width >= WCAG_TARGET_MIN_PX,
        "consent-confirm-btn width {width} < {WCAG_TARGET_MIN_PX} (I5)"
    );
    assert!(
        height >= PRIMARY_ACTION_MIN_HEIGHT_PX,
        "consent-confirm-btn height {height} < {PRIMARY_ACTION_MIN_HEIGHT_PX} (I5)"
    );

    // Also verify BrowserDemoDisabled presentation freeze and disabled SE pad source guard.
    let demo = recording_toggle_presentation(true, false, 0);
    assert_eq!(demo.style, RecordingToggleStyle::BrowserDemoDisabled);
    assert_eq!(demo.hover_bg_color, demo.bg_color);
    assert_eq!(demo.hover_border_color, demo.border_color);
    assert_eq!(demo.active_bg_color, demo.bg_color);
    assert_eq!(demo.active_border_color, demo.border_color);

    let app_rs = include_str!("../src/app/views/bgm_se.rs");
    let se_pad_idx = app_rs
        .find(".id(format!(\"se-pad-{}\", btn.id))")
        .expect("SE pad rendering must exist");
    let se_pad_end = app_rs[se_pad_idx..]
        .find("pad_list = pad_list.child(pad);")
        .expect("SE pad block end must exist");
    let se_pad_tail = &app_rs[se_pad_idx..se_pad_idx + se_pad_end];
    assert!(
        se_pad_tail.contains("apply_interactive_feedback(")
            && se_pad_tail.contains("apply_disabled_feedback("),
        "SE pad must branch to apply_interactive_feedback (enabled) and apply_disabled_feedback (disabled) (I2, A2)"
    );

    let _ = fs::remove_dir_all(&dir);
}
