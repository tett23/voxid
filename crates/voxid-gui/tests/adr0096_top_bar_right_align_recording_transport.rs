//! Integration tests for ADR 0096: top bar right-aligned recording transport
//! (docs/adr/0096-top-bar-right-align-recording-transport.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::web_trial::RuntimeTarget;
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::tokens::{PRIMARY_ACTION_MIN_HEIGHT_PX, WCAG_TARGET_MIN_PX};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0096-gui-{label}-{}-{n}",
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
fn adr0096_i1_a1_structural_top_bar_controls_justify_between() {
    let app_rs = include_str!("../src/app/views/top_bar.rs");
    let top_bar_fn = extract_fn_body(app_rs, "pub(in crate::app) fn render_top_bar(");

    let controls_pos = top_bar_fn
        .find("top-bar-controls")
        .expect("render_top_bar must contain top-bar-controls");
    let status_pos = top_bar_fn
        .find("top-bar-status-row")
        .expect("render_top_bar must contain top-bar-status-row");
    assert!(
        controls_pos < status_pos,
        "top-bar-controls must appear before top-bar-status-row"
    );

    let controls_slice = &top_bar_fn[controls_pos..status_pos];
    assert!(
        controls_slice.contains("justify_between"),
        "top-bar-controls must use justify_between"
    );
    assert!(
        controls_slice.contains("flex_wrap"),
        "top-bar-controls must use flex_wrap"
    );

    let status_slice = &top_bar_fn[status_pos..];
    assert!(
        status_slice.contains("justify_start"),
        "top-bar-status-row must maintain justify_start"
    );
}

#[gpui::test]
fn adr0096_i1_i2_a1_a2_right_align_recording_transport_and_left_align_status(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("right-align");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let controls_bounds = vcx
        .debug_bounds("top-bar-controls")
        .expect("top-bar-controls must be rendered");
    let status_row_bounds = vcx
        .debug_bounds("top-bar-status-row")
        .expect("top-bar-status-row must be rendered");
    let toggle_right_bounds = vcx
        .debug_bounds("toggle-right-pane")
        .expect("toggle-right-pane must be rendered");
    let transport_bounds = vcx
        .debug_bounds("recording-transport")
        .expect("recording-transport must be rendered");
    let audio_status_bounds = vcx
        .debug_bounds("audio-status-label")
        .expect("audio-status-label must be rendered");

    assert!(
        toggle_right_bounds.right() < transport_bounds.left(),
        "toggle-right-pane ({:?}) must leave space before right-aligned recording-transport ({:?})",
        toggle_right_bounds,
        transport_bounds
    );
    assert!(
        (f32::from(controls_bounds.right()) - f32::from(transport_bounds.right())).abs() < 1.0,
        "recording-transport ({:?}) right edge must align with top-bar-controls ({:?}) right edge",
        transport_bounds,
        controls_bounds
    );
    assert!(
        (f32::from(audio_status_bounds.left()) - f32::from(status_row_bounds.left())).abs() < 1.0,
        "audio-status-label ({:?}) must remain left-aligned in top-bar-status-row ({:?})",
        audio_status_bounds,
        status_row_bounds
    );

    // BrowserDemo mode at a width where left_controls + recording-transport fit on one row:
    // recording-transport remains right-aligned
    let window_demo = cx.open_window(size(px(2200.0), px(860.0)), |_window, cx| {
        let cfg_path_demo = dir.join("config-demo.toml");
        let mut cfg_demo = VoxidConfig::default();
        cfg_demo.inputs.push(InputDevice::new("in-1", "Mic 1"));
        cfg_demo.outputs.push(OutputDevice::new("out-1", "Main"));
        save_config(&cfg_path_demo, &cfg_demo).unwrap();
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path_demo, dir.clone())
    });
    let mut vcx_demo = VisualTestContext::from_window(window_demo.into(), cx);
    window_demo
        .update(&mut vcx_demo, |app, _window, cx| {
            app.trial_banner.target = RuntimeTarget::BrowserDemo;
            cx.notify();
        })
        .unwrap();
    vcx_demo.run_until_parked();

    let controls_bounds_demo = vcx_demo
        .debug_bounds("top-bar-controls")
        .expect("top-bar-controls must be rendered in BrowserDemo");
    let status_row_bounds_demo = vcx_demo
        .debug_bounds("top-bar-status-row")
        .expect("top-bar-status-row must be rendered in BrowserDemo");
    let transport_bounds_demo = vcx_demo
        .debug_bounds("recording-transport")
        .expect("recording-transport must be rendered in BrowserDemo");
    let audio_status_bounds_demo = vcx_demo
        .debug_bounds("audio-status-label")
        .expect("audio-status-label must be rendered in BrowserDemo");

    assert!(
        (f32::from(controls_bounds_demo.right()) - f32::from(transport_bounds_demo.right())).abs()
            < 1.0,
        "recording-transport ({:?}) right edge must align with top-bar-controls ({:?}) right edge in BrowserDemo",
        transport_bounds_demo,
        controls_bounds_demo
    );
    assert!(
        (f32::from(audio_status_bounds_demo.left()) - f32::from(status_row_bounds_demo.left()))
            .abs()
            < 1.0,
        "audio-status-label ({:?}) must remain left-aligned in top-bar-status-row ({:?}) in BrowserDemo",
        audio_status_bounds_demo,
        status_row_bounds_demo
    );
}

#[gpui::test]
fn adr0096_i3_a2_narrow_viewport_wrap_and_target_size(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("narrow-wrap");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(680.0), px(720.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let top_bar_bounds = vcx
        .debug_bounds("top-bar")
        .expect("top-bar must be rendered");
    let mut top_tops = Vec::new();
    for selector in ["settings-toggle", "toggle-right-pane", "recording-toggle"] {
        let b = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"));
        let w = f32::from(b.size.width);
        let h = f32::from(b.size.height);
        assert!(
            w >= WCAG_TARGET_MIN_PX,
            "{selector} width ({w}) must be >= {WCAG_TARGET_MIN_PX}"
        );
        assert!(
            h >= PRIMARY_ACTION_MIN_HEIGHT_PX,
            "{selector} height ({h}) must be >= {PRIMARY_ACTION_MIN_HEIGHT_PX}"
        );
        assert!(
            b.left() >= top_bar_bounds.left() && b.right() <= top_bar_bounds.right(),
            "{selector} horizontally overflows top-bar: {:?} vs {:?}",
            b,
            top_bar_bounds
        );
        assert!(
            b.top() >= top_bar_bounds.top() && b.bottom() <= top_bar_bounds.bottom(),
            "{selector} vertically overflows top-bar: {:?} vs {:?}",
            b,
            top_bar_bounds
        );
        top_tops.push(f32::from(b.top()));
    }
    let top_min = top_tops.iter().copied().fold(f32::INFINITY, f32::min);
    let top_max = top_tops.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        top_max - top_min >= PRIMARY_ACTION_MIN_HEIGHT_PX,
        "narrow viewport should wrap top-bar controls onto multiple rows (tops: {top_tops:?})"
    );
}
