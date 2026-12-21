//! Integration tests for root ADR 0178 Phase 3 (PR-4): UI component catalog (`I6`/`A4`),
//! reverse-import elimination (`I5`/`A5`), `ContextMenuFrame` migration in `node_editor.rs`,
//! and `--catalog` / `--help` CLI flags.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use gpui::{VisualTestContext, px, size};
use voxid_gui::ui::accessibility::{InteractiveButtonKind, button_target_spec};
use voxid_gui::ui::catalog::{
    ALL_CATALOG_STATES, CatalogLayer, CatalogOverlayPreview, UiCatalog, UiCatalogView,
};
use voxid_gui::ui::icons::IconKind;
use voxid_gui::ui::tokens::{
    PRIMARY_ACTION_MIN_HEIGHT_PX, WCAG_AA_MIN_CONTRAST_RATIO, WCAG_TARGET_MIN_PX,
};

fn extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
    let start = src
        .find(fn_sig)
        .unwrap_or_else(|| panic!("missing function signature `{fn_sig}`"));
    let brace_open = start
        + src[start..]
            .find('{')
            .unwrap_or_else(|| panic!("missing opening brace for `{fn_sig}`"));
    let mut depth = 0usize;
    for (idx, ch) in src[brace_open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &src[brace_open..=brace_open + idx];
                }
            }
            _ => {}
        }
    }
    panic!("unclosed brace for `{fn_sig}`");
}

#[gpui::test]
async fn adr0178_i6_a4_catalog_entries_meet_wcag_and_target_size(cx: &mut gpui::TestAppContext) {
    let catalog = UiCatalog::default_catalog();
    assert!(!catalog.entries.is_empty(), "UiCatalog must be non-empty");

    let mut ids = HashSet::new();
    let mut seen_layers = HashSet::new();
    let mut seen_states = HashSet::new();

    for entry in catalog.entries {
        assert!(
            ids.insert(entry.id),
            "duplicate catalog entry id `{}`",
            entry.id
        );
        assert!(
            !entry.title.is_empty(),
            "entry `{}` missing title",
            entry.id
        );
        assert!(
            !entry.states.is_empty(),
            "entry `{}` missing states",
            entry.id
        );
        assert!(
            !entry.contrast_pairs.is_empty(),
            "entry `{}` must register contrast pairs",
            entry.id
        );
        seen_layers.insert(entry.layer);
        for st in entry.states {
            seen_states.insert(*st);
        }
        for pair in entry.contrast_pairs {
            let ratio = pair.contrast_ratio();
            assert!(
                ratio >= WCAG_AA_MIN_CONTRAST_RATIO,
                "entry `{}` pair `{}` contrast {ratio:.2} < {WCAG_AA_MIN_CONTRAST_RATIO}",
                entry.id,
                pair.name
            );
        }
        if let Some(kind) = entry.min_target {
            let spec = button_target_spec(kind);
            let min_h = match kind {
                InteractiveButtonKind::PillButton => PRIMARY_ACTION_MIN_HEIGHT_PX,
                _ => WCAG_TARGET_MIN_PX,
            };
            assert!(
                spec.min_width_px >= WCAG_TARGET_MIN_PX && spec.min_height_px >= min_h,
                "entry `{}` target {:?} below ADR 0056 minimum",
                entry.id,
                kind
            );
        }
    }

    assert!(catalog.all_contrast_pairs_meet_aa());
    assert!(catalog.all_targets_meet_adr0056());
    for layer in CatalogLayer::ALL {
        assert!(
            seen_layers.contains(&layer),
            "catalog missing layer {layer:?}"
        );
    }
    for state in ALL_CATALOG_STATES {
        assert!(
            seen_states.contains(state),
            "catalog missing state `{state}`"
        );
    }
    assert_eq!(IconKind::ALL.len(), 17);

    // Render UiCatalogView at standard (1360x860) and narrow (960x640) sizes.
    for (w, h) in [(1360.0_f32, 860.0_f32), (960.0_f32, 640.0_f32)] {
        let window = cx.open_window(size(px(w), px(h)), |_w, _cx| UiCatalogView::new());
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        assert!(vcx.debug_bounds("ui-catalog-root").is_some());
        assert!(vcx.debug_bounds("ui-catalog-scroll").is_some());
        for layer in CatalogLayer::ALL {
            assert!(
                vcx.debug_bounds(layer.section_id()).is_some(),
                "missing layer section `{}` at {w}x{h}",
                layer.section_id()
            );
        }
        for entry in catalog.entries {
            let bounds = vcx
                .debug_bounds(entry.id)
                .unwrap_or_else(|| panic!("missing catalog entry `{}` at {w}x{h}", entry.id));
            let ew: f32 = bounds.size.width.into();
            let eh: f32 = bounds.size.height.into();
            assert!(
                ew > 0.0 && eh > 0.0,
                "empty bounds for `{}` at {w}x{h}",
                entry.id
            );
        }

        // Rendered controls satisfy ADR 0056 minimum target dimensions.
        for (btn_id, min_h) in [
            ("cat-btn-primary", PRIMARY_ACTION_MIN_HEIGHT_PX),
            ("cat-btn-secondary", PRIMARY_ACTION_MIN_HEIGHT_PX),
            ("cat-btn-danger", PRIMARY_ACTION_MIN_HEIGHT_PX),
            ("cat-btn-ghost", PRIMARY_ACTION_MIN_HEIGHT_PX),
            ("cat-btn-disabled", PRIMARY_ACTION_MIN_HEIGHT_PX),
            ("cat-icon-btn", WCAG_TARGET_MIN_PX),
            ("cat-btn-with-icon", PRIMARY_ACTION_MIN_HEIGHT_PX),
            ("cat-toggle-off", WCAG_TARGET_MIN_PX),
            ("cat-toggle-on", WCAG_TARGET_MIN_PX),
            ("cat-onoff-off", WCAG_TARGET_MIN_PX),
            ("cat-onoff-on", WCAG_TARGET_MIN_PX),
        ] {
            let bounds = vcx
                .debug_bounds(btn_id)
                .unwrap_or_else(|| panic!("missing control `{btn_id}` at {w}x{h}"));
            let bw: f32 = bounds.size.width.into();
            let bh: f32 = bounds.size.height.into();
            assert!(
                bw >= WCAG_TARGET_MIN_PX,
                "{btn_id} width {bw} < {WCAG_TARGET_MIN_PX}"
            );
            assert!(bh >= min_h, "{btn_id} height {bh} < {min_h}");
        }

        // Cycle through all 7 interactive states.
        for (btn_id, expected_state) in [
            ("catalog-state-active", "Active"),
            ("catalog-state-disabled", "Disabled"),
            ("catalog-state-danger", "Danger"),
            ("catalog-state-warning", "Warning"),
            ("catalog-state-longtext", "LongText"),
            ("catalog-state-narrow", "Narrow"),
            ("catalog-state-default", "Default"),
        ] {
            let pos = vcx
                .debug_bounds(btn_id)
                .unwrap_or_else(|| panic!("missing state button `{btn_id}`"))
                .center();
            vcx.simulate_click(pos, gpui::Modifiers::none());
            vcx.run_until_parked();
            window
                .read_with(&vcx, |view, _| {
                    assert_eq!(view.selected_state, expected_state);
                })
                .unwrap();
        }

        // Verify 2-choice and 3-choice ConfirmDialogFrame, ModalFrame, and ContextMenu previews.
        for (preview, expected_ids) in [
            (
                CatalogOverlayPreview::ModalFrame,
                &[
                    "catalog-preview-modal-backdrop",
                    "catalog-preview-modal-card",
                    "catalog-overlay-close",
                ][..],
            ),
            (
                CatalogOverlayPreview::ConfirmTwoChoice,
                &[
                    "catalog-preview-confirm2-backdrop",
                    "catalog-preview-confirm2-card",
                    "catalog-confirm2-cancel",
                    "catalog-confirm2-confirm",
                ][..],
            ),
            (
                CatalogOverlayPreview::ConfirmThreeChoice,
                &[
                    "catalog-preview-confirm3-backdrop",
                    "catalog-preview-confirm3-card",
                    "catalog-confirm3-cancel",
                    "catalog-confirm3-keep",
                    "catalog-confirm3-stop",
                ][..],
            ),
            (
                CatalogOverlayPreview::ContextMenu,
                &["catalog-preview-context-menu"][..],
            ),
        ] {
            window
                .update(&mut vcx, |view, _, cx| {
                    view.preview_overlay = preview;
                    cx.notify();
                })
                .unwrap();
            vcx.run_until_parked();
            for id in expected_ids {
                assert!(
                    vcx.debug_bounds(id).is_some(),
                    "missing preview element `{id}` for {preview:?} at {w}x{h}"
                );
            }
        }
    }
}

#[test]
fn adr0178_i5_a5_no_reverse_app_imports_and_node_context_menus_use_frame() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");

    // ui/ and tray.rs must have zero occurrences of `crate::app` of any kind.
    for entry in fs::read_dir(src_dir.join("ui")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let content = fs::read_to_string(&path).unwrap();
            assert!(
                !content.contains("crate::app"),
                "{} must not reference crate::app (I5)",
                path.display()
            );
        }
    }
    let tray_src = fs::read_to_string(src_dir.join("tray.rs")).unwrap();
    assert!(
        !tray_src.contains("crate::app"),
        "tray.rs must not reference crate::app (I5)"
    );

    // Feature modules must have zero `use crate::app` imports, and their non-test sources under
    // `features/` must not reference `crate::app` at all; `impl VoxidApp` adapters live in
    // `app/views/` (I5, A5).
    fn collect_rs(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_rs(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
    let mut feature_files = vec![src_dir.join("tray.rs")];
    collect_rs(&src_dir.join("features"), &mut feature_files);
    assert!(
        feature_files.len() >= 7,
        "features/ must hold node_editor/, foley_editor.rs, and chain_ui.rs"
    );
    for path in feature_files {
        let rel = path
            .strip_prefix(&src_dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let content = fs::read_to_string(&path).unwrap();
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim_start();
            assert!(
                !trimmed.starts_with("use crate::app"),
                "{rel}:{} must not contain `use crate::app` import (I5, A5)",
                idx + 1
            );
        }
        if rel.starts_with("features/") && !rel.ends_with("/tests.rs") {
            assert!(
                !content.contains("crate::app"),
                "{rel} must not reference crate::app (I5)"
            );
        }
    }

    // All 3 context menus in app/views/node_editor/render.rs must build through ContextMenuFrame.
    let node_src = fs::read_to_string(src_dir.join("app/views/node_editor/render.rs")).unwrap();
    let render_body = extract_fn_body(&node_src, "pub(crate) fn render_node_editor(");
    for menu_id in [
        "edge-context-menu",
        "node-context-menu",
        "group-context-menu",
    ] {
        let needle = format!("ContextMenuFrame::new(\"{menu_id}\"");
        assert!(
            render_body.contains(&needle),
            "node_editor.rs must render `{menu_id}` through `{needle}` (I2)"
        );
    }
}

#[test]
fn adr0178_a4_a7_cli_catalog_and_help_flags() {
    let bin = env!("CARGO_BIN_EXE_voxid-gui");

    for flag in ["--help", "-h"] {
        let output = Command::new(bin).arg(flag).output().expect("run voxid-gui");
        assert!(
            output.status.success(),
            "{flag} must exit 0, got {:?}",
            output.status
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        for token in [
            "--catalog",
            "--config",
            "--render-tray-preview",
            "--help",
            "exclusive",
        ] {
            assert!(
                stdout.contains(token),
                "{flag} stdout missing `{token}`:\n{stdout}"
            );
        }
        for removed in ["--embedded", "--allow-embedded-fallback"] {
            assert!(
                !stdout.contains(removed),
                "{flag} stdout must not list `{removed}` (root ADR 0226):\n{stdout}"
            );
        }
    }

    for removed in [
        &["--catalog", "--embedded"][..],
        &["--catalog", "--allow-embedded-fallback"][..],
    ] {
        let output = Command::new(bin)
            .args(removed)
            .output()
            .expect("run voxid-gui");
        assert_eq!(output.status.code(), Some(1), "{removed:?} must exit 1");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("root ADR 0226"),
            "{removed:?} stderr must say the flag was removed:\n{stderr}"
        );
    }

    for conflicting in [
        &["--catalog", "--config", "/tmp/cfg.toml"][..],
        &["--catalog", "-c", "/tmp/cfg.toml"][..],
        &["--catalog", "--render-tray-preview", "/tmp/tray"][..],
    ] {
        let output = Command::new(bin)
            .args(conflicting)
            .output()
            .expect("run voxid-gui");
        assert!(
            !output.status.success(),
            "{conflicting:?} must fail with non-zero exit"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--catalog"),
            "{conflicting:?} stderr must mention --catalog:\n{stderr}"
        );
    }

    #[cfg(not(feature = "native-window"))]
    {
        let output = Command::new(bin)
            .arg("--catalog")
            .output()
            .expect("run voxid-gui");
        assert!(
            !output.status.success(),
            "--catalog without native-window feature must fail"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("native-window"),
            "stderr must mention native-window:\n{stderr}"
        );
    }
}
