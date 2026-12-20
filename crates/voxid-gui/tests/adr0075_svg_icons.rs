//! Integration tests for SVG vector icons and no text/symbol fallback design principle (ADR 0075).

use std::fs;
use std::path::Path;

use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::{
    RecordingToggleStyle, VoxidApp, recording_toggle_presentation, right_pane_toggle_presentation,
};
use voxid_gui::icons::{ICON_SIZE_MD_PX, ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind};
use voxid_gui::ui::accessibility::{InteractiveButtonKind, button_target_spec};
use voxid_gui::ui::tokens::{
    ACCENT_RED, BG_REC_ACTIVE_HOVER, PRIMARY_ACTION_MIN_HEIGHT_PX, WCAG_TARGET_MIN_PX,
};

fn non_test_source(src: &str) -> &str {
    src.split("#[cfg(test)]").next().unwrap_or(src)
}

#[test]
fn adr0075_i1_a1_no_text_fallback_icons_in_gui_sources() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    fn collect_rs_recursive(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .expect("read source dir")
            .map(|e| e.expect("dir entry").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect_rs_recursive(root, &path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
                && path.file_name().and_then(|n| n.to_str()) != Some("tests.rs")
            {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, fs::read_to_string(&path).expect("read source")));
            }
        }
    }

    let mut sources: Vec<(String, String)> = Vec::new();
    for subdir in ["app", "node_editor", "ui"] {
        collect_rs_recursive(&src_dir, &src_dir.join(subdir), &mut sources);
    }
    for single in ["chain_ui.rs", "foley_editor.rs"] {
        sources.push((
            single.to_string(),
            fs::read_to_string(src_dir.join(single)).expect("read single source"),
        ));
    }

    let forbidden_literals = [
        "\"x\"",
        "\"×\"",
        "\"<\"",
        "\">\"",
        "\"● REC\"",
        "\"■ Stop",
        "\"< Hide Voice\"",
        "\"Show Voice >\"",
        "\"o {port_name}\"",
        "\"{port_name} o\"",
        "\"+ Input\"",
        "\"+ Output\"",
        "\"+ Group\"",
        "\"+ Register\"",
        "\"+ Register Asset\"",
        "\"+ Duck\"",
        "\"+ Band\"",
        "\"- Band\"",
        "\"+ Add Voice Conversion\"",
        "\"+ New\"",
        "\"+ {}\"",
    ];

    for (name, full_src) in &sources {
        let src = non_test_source(full_src);
        for pat in forbidden_literals {
            assert!(
                !src.contains(pat),
                "{name} non-test source must not contain forbidden text fallback icon pattern {pat}"
            );
        }
    }

    // Zoom buttons and asset-add buttons must not use "-" or "+" text labels.
    for (name, full_src) in &sources {
        let src = non_test_source(full_src);
        assert!(
            !src.contains("pill_button(\"zoom-out\", \"-\""),
            "{name}: zoom-out must use SVG icon instead of \"-\""
        );
        assert!(
            !src.contains("pill_button(\"zoom-in\", \"+\""),
            "{name}: zoom-in must use SVG icon instead of \"+\""
        );
        assert!(
            !src.contains("small_toggle(format!(\"asset-add-{}\", entry.id), \"+\""),
            "{name}: asset-add button must use SVG icon instead of \"+\""
        );
    }

    // Forbidden Unicode symbol icons (allow φ in Phase φ).
    let forbidden_unicode = [
        '×', '●', '■', '▶', '◀', '▼', '▲', '▾', '▸', '⚙', '🔍', '📌', '📁', '✓', '✕',
    ];
    for (name, full_src) in &sources {
        let src = non_test_source(full_src);
        for (line_idx, line) in src.lines().enumerate() {
            let code_part = line.split("//").next().unwrap_or("");
            for ch in forbidden_unicode {
                assert!(
                    !code_part.contains(ch),
                    "{name}:{} contains forbidden Unicode icon symbol '{ch}'",
                    line_idx + 1
                );
            }
        }
    }
}

#[test]
fn adr0075_i2_a2_all_svg_icon_assets_exist_and_valid() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");

    assert_eq!(IconKind::ALL.len(), 17, "IconKind::ALL must have 17 icons");

    for kind in IconKind::ALL {
        let rel = kind.asset_rel_path();
        assert!(
            rel.starts_with("assets/icons/") && rel.ends_with(".svg"),
            "unexpected asset path: {rel}"
        );
        let full_path = workspace_root.join(rel);
        assert!(
            full_path.is_file(),
            "missing SVG icon file: {}",
            full_path.display()
        );
        let disk_bytes = fs::read(&full_path).expect("read svg file");
        assert_eq!(
            disk_bytes.as_slice(),
            kind.svg_bytes(),
            "embedded bytes must match {}",
            full_path.display()
        );
        let text = std::str::from_utf8(kind.svg_bytes()).expect("valid UTF-8 SVG");
        assert!(text.contains("<svg"), "{rel} must contain <svg");
        assert!(text.contains("viewBox="), "{rel} must contain viewBox=");
    }

    // Verify render_svg_icon calls in app/views/top_bar.rs and node_editor/render.rs use size tokens.
    let app_src = non_test_source(include_str!("../src/app/views/top_bar.rs"));
    let node_src = non_test_source(include_str!("../src/node_editor/render.rs"));
    assert!(app_src.contains("render_svg_icon("));
    assert!(node_src.contains("render_svg_icon("));
    const { assert!(ICON_SIZE_XS_PX < ICON_SIZE_SM_PX && ICON_SIZE_SM_PX < ICON_SIZE_MD_PX) };
}

#[test]
fn adr0075_i1_i2_recording_and_right_pane_presentations_use_icon_kind() {
    let idle = recording_toggle_presentation(false, false, 0);
    assert_eq!(idle.icon, Some(IconKind::RecordDot));
    assert_eq!(idle.label, "REC");
    assert_eq!(idle.style, RecordingToggleStyle::IdleOutlined);
    assert_eq!(idle.border_color, ACCENT_RED);

    let active = recording_toggle_presentation(false, true, 65_000);
    assert_eq!(active.icon, Some(IconKind::StopSquare));
    assert_eq!(active.label, "Stop (01:05)");
    assert_eq!(active.style, RecordingToggleStyle::RecordingFilled);
    assert_eq!(active.bg_color, BG_REC_ACTIVE_HOVER);

    let demo = recording_toggle_presentation(true, false, 0);
    assert_eq!(demo.icon, None);
    assert_eq!(demo.label, "REC (Desktop Only)");
    assert_eq!(demo.style, RecordingToggleStyle::BrowserDemoDisabled);

    assert_eq!(
        right_pane_toggle_presentation(true),
        (IconKind::ChevronRight, "Show Voice")
    );
    assert_eq!(
        right_pane_toggle_presentation(false),
        (IconKind::ChevronLeft, "Hide Voice")
    );
}

#[gpui::test]
fn adr0075_i3_a3_icon_buttons_meet_wcag_target_size(cx: &mut gpui::TestAppContext) {
    let icon_spec = button_target_spec(InteractiveButtonKind::SmallIconToggle);
    assert!(icon_spec.min_width_px >= WCAG_TARGET_MIN_PX);
    assert!(icon_spec.min_height_px >= WCAG_TARGET_MIN_PX);
    assert!(icon_spec.min_width_px >= 24.0);
    assert!(icon_spec.min_height_px >= 24.0);
    assert!(icon_spec.flex_shrink_zero);

    let toggle_spec = button_target_spec(InteractiveButtonKind::SmallToggle);
    assert!(toggle_spec.min_width_px >= 24.0);
    assert!(toggle_spec.min_height_px >= 24.0);

    let pill_spec = button_target_spec(InteractiveButtonKind::PillButton);
    assert!(pill_spec.min_width_px >= 24.0);
    assert!(pill_spec.min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX);
    assert!(pill_spec.min_height_px >= 28.0);

    let n = std::process::id();
    let dir = std::env::temp_dir().join(format!("voxid-adr0075-{n}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    for id in ["settings-toggle", "recording-toggle", "toggle-right-pane"] {
        let bounds = vcx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} must be rendered"));
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        assert!(w >= 24.0, "{id} width {w} < 24.0");
        assert!(h >= 24.0, "{id} height {h} < 24.0");
    }

    let _ = fs::remove_dir_all(&dir);
}
