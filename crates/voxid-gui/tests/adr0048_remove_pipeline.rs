//! Integration tests for ADR 0048: right sidebar Conversion Pipeline removal and Voice pane toggle
//! (docs/adr/0048-remove-sidebar-conversion-pipeline.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::{VoxidApp, right_pane_toggle_presentation};
use voxid_gui::icons::IconKind;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0048-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
    let start = src
        .find(fn_sig)
        .unwrap_or_else(|| panic!("missing function signature `{fn_sig}`"));
    let rest = &src[start..];
    let brace_open = rest.find('{').expect("missing opening brace");
    let mut depth = 0_usize;
    for (idx, ch) in rest[brace_open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[..=brace_open + idx];
                }
            }
            _ => {}
        }
    }
    panic!("unclosed function body for `{fn_sig}`");
}

#[test]
fn adr0048_i1_a1_structural_pipeline_removal() {
    let app_rs = include_str!("../src/app/views/right_pane.rs");
    let right_pane_fn = extract_fn_body(app_rs, "pub(in crate::app) fn render_right_pane(");

    assert!(
        right_pane_fn.contains("\"Voice Profiles\""),
        "render_right_pane must render Voice Profiles"
    );
    assert!(
        right_pane_fn.contains("\"Voice Conversion\""),
        "render_right_pane must render Voice Conversion panel"
    );
    assert!(
        !right_pane_fn.contains("Conversion Pipeline"),
        "render_right_pane must not render Conversion Pipeline heading"
    );
    assert!(
        !right_pane_fn.contains("pipe-add-"),
        "render_right_pane must not render pipe-add-* buttons"
    );
    assert!(
        !right_pane_fn.contains("pipeline-stages"),
        "render_right_pane must not render pipeline-stages list"
    );
    assert!(
        !app_rs.contains("fn pipeline_stage_ids(")
            && !app_rs.contains("fn add_pipeline_stage(")
            && !app_rs.contains("fn remove_pipeline_stage(")
            && !app_rs.contains("fn move_pipeline_stage(")
            && !app_rs.contains("fn toggle_pipeline_stage_enabled(")
            && !app_rs.contains("fn toggle_pipeline_stage_bypass(")
            && !app_rs.contains("fn adjust_pipeline_stage_param("),
        "pipeline stage helper methods must be removed from app.rs"
    );
}

#[gpui::test]
fn adr0048_i1_i2_a1_a2_right_pane_and_toggle_button(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("right-pane");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Initially right_pane_collapsed == true: toggle label is "Show Voice" with ChevronRight and right pane is hidden.
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.state.right_pane_collapsed);
            assert_eq!(app.right_pane_toggle_label(), "Show Voice");
            assert_eq!(
                right_pane_toggle_presentation(app.state.right_pane_collapsed),
                (IconKind::ChevronRight, "Show Voice")
            );
        })
        .unwrap();
    assert!(
        vcx.debug_bounds("prof-add-btn").is_none(),
        "right pane contents must be hidden when collapsed"
    );
    assert!(
        vcx.debug_bounds("voice-conversion-panel").is_none(),
        "voice-conversion-panel must be hidden when collapsed"
    );

    // Click toggle-right-pane -> expands right pane and updates label to "Hide Voice" with ChevronLeft.
    // Voice Profiles and Voice Conversion are rendered; Conversion Pipeline / pipe-add-* / pipeline-stages are absent.
    let toggle_pos = vcx
        .debug_bounds("toggle-right-pane")
        .expect("toggle-right-pane must be rendered")
        .center();
    vcx.simulate_click(toggle_pos, Modifiers::none());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(!app.state.right_pane_collapsed);
            assert_eq!(app.right_pane_toggle_label(), "Hide Voice");
            assert_eq!(
                right_pane_toggle_presentation(app.state.right_pane_collapsed),
                (IconKind::ChevronLeft, "Hide Voice")
            );
        })
        .unwrap();

    assert!(
        vcx.debug_bounds("prof-add-btn").is_some(),
        "Voice Profiles (+ New) must be rendered in right pane"
    );
    assert!(
        vcx.debug_bounds("right-pane-vc").is_some(),
        "Voice Conversion panel must be rendered in right pane"
    );
    assert!(
        vcx.debug_bounds("pipeline-stages").is_none(),
        "pipeline-stages must not be rendered"
    );
    for id in [
        "pipe-add-voice-conversion",
        "pipe-add-noise-suppressor",
        "pipe-add-equalizer",
        "pipe-add-noise-gate",
        "pipe-add-compressor",
        "pipe-add-limiter",
        "pipe-add-gain-pan",
    ] {
        assert!(
            vcx.debug_bounds(id).is_none(),
            "{id} button must not be rendered"
        );
    }

    // Click toggle-right-pane again -> collapses right pane and restores "Show Voice".
    let toggle_pos = vcx
        .debug_bounds("toggle-right-pane")
        .expect("toggle-right-pane must be rendered")
        .center();
    vcx.simulate_click(toggle_pos, Modifiers::none());
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.state.right_pane_collapsed);
            assert_eq!(app.right_pane_toggle_label(), "Show Voice");
            assert_eq!(
                right_pane_toggle_presentation(app.state.right_pane_collapsed),
                (IconKind::ChevronRight, "Show Voice")
            );
        })
        .unwrap();
    assert!(
        vcx.debug_bounds("prof-add-btn").is_none(),
        "right pane contents must be hidden again after collapsing"
    );
    assert!(
        vcx.debug_bounds("voice-conversion-panel").is_none(),
        "voice-conversion-panel must be hidden again after collapsing"
    );
}
