//! Integration tests for ADR 0082: top bar Buf relocation to waveform toolbar and left-aligned layout
//! (docs/adr/0082-top-bar-buf-and-show-voice-layout.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::CenterPaneMode;
use voxid::web_trial::RuntimeTarget;
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::tokens::{PRIMARY_ACTION_MIN_HEIGHT_PX, WCAG_TARGET_MIN_PX};

const BUFFER_PRESET_SELECTORS: [&str; 4] = [
    "buffer-preset-64",
    "buffer-preset-128",
    "buffer-preset-256",
    "buffer-preset-512",
];

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0082-gui-{label}-{}-{n}",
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

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let pos = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"))
        .center();
    vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
    vcx.simulate_click(pos, gpui::Modifiers::default());
    vcx.run_until_parked();
}

#[test]
fn adr0082_i1_i2_a1_a2_structural_top_bar_and_waveform_buffer_separation() {
    let top_bar_rs = include_str!("../src/app/views/top_bar.rs");
    let waveform_rs = include_str!("../src/app/views/waveform.rs");
    let top_bar_fn = extract_fn_body(top_bar_rs, "pub(in crate::app) fn render_top_bar(");
    let center_fn = extract_fn_body(waveform_rs, "pub(in crate::app) fn render_center_pane(");

    assert!(
        !top_bar_fn.contains("\"Buf:\""),
        "render_top_bar must not contain \"Buf:\" label"
    );
    assert!(
        !top_bar_fn.contains("buffer-preset-"),
        "render_top_bar must not contain buffer-preset-* buttons"
    );
    assert!(
        top_bar_fn.contains("justify_between"),
        "render_top_bar must use justify_between for top-bar-controls (ADR 0096)"
    );
    assert!(
        top_bar_fn.contains("justify_start"),
        "render_top_bar must use justify_start for top-bar-status-row"
    );
    assert!(
        top_bar_fn.contains("flex_wrap"),
        "render_top_bar must use flex_wrap"
    );

    let toggle_pos = top_bar_fn
        .find("toggle-right-pane")
        .expect("render_top_bar must contain toggle-right-pane");
    let transport_pos = top_bar_fn
        .find("recording-transport")
        .expect("render_top_bar must contain recording-transport");
    assert!(
        toggle_pos < transport_pos,
        "toggle-right-pane must be constructed inside left_controls before recording-transport"
    );

    assert!(
        center_fn.contains("waveform-buffer-presets"),
        "render_center_pane must contain waveform-buffer-presets"
    );
    assert!(
        center_fn.contains("buffer-preset-"),
        "render_center_pane must contain buffer-preset-* buttons"
    );
    assert!(
        center_fn.contains("flex_shrink_0"),
        "render_center_pane buffer-preset buttons must use flex_shrink_0"
    );
}

#[gpui::test]
fn adr0082_i1_i2_a1_a2_top_bar_alignment_and_waveform_buffer_switch(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("alignment-switch");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let top_bar_bounds = vcx
        .debug_bounds("top-bar")
        .expect("top-bar must be rendered");
    let controls_bounds = vcx
        .debug_bounds("top-bar-controls")
        .expect("top-bar-controls must be rendered");
    let status_row_bounds = vcx
        .debug_bounds("top-bar-status-row")
        .expect("top-bar-status-row must be rendered");
    let settings_bounds = vcx
        .debug_bounds("settings-toggle")
        .expect("settings-toggle must be rendered");
    let toggle_right_bounds = vcx
        .debug_bounds("toggle-right-pane")
        .expect("toggle-right-pane must be rendered");
    let transport_bounds = vcx
        .debug_bounds("recording-transport")
        .expect("recording-transport must be rendered");
    let audio_status_bounds = vcx
        .debug_bounds("audio-status-label")
        .expect("audio-status-label must be rendered");

    // Top bar order: settings-toggle -> toggle-right-pane -> recording-transport
    assert!(
        settings_bounds.right() <= toggle_right_bounds.left(),
        "settings-toggle ({:?}) must sit to the left of toggle-right-pane ({:?})",
        settings_bounds,
        toggle_right_bounds
    );
    assert!(
        toggle_right_bounds.right() <= transport_bounds.left(),
        "toggle-right-pane ({:?}) must sit to the left of recording-transport ({:?})",
        toggle_right_bounds,
        transport_bounds
    );
    assert!(
        (f32::from(controls_bounds.right()) - f32::from(transport_bounds.right())).abs() < 1.0,
        "recording-transport ({:?}) must be right-aligned in top-bar-controls ({:?}) (ADR 0096)",
        transport_bounds,
        controls_bounds
    );

    // Status row is below controls row, and audio-status-label is left-aligned
    assert!(
        status_row_bounds.top() >= controls_bounds.bottom(),
        "top-bar-status-row ({:?}) must sit below top-bar-controls ({:?})",
        status_row_bounds,
        controls_bounds
    );
    assert!(
        (f32::from(audio_status_bounds.left()) - f32::from(status_row_bounds.left())).abs() < 1.0,
        "audio-status-label ({:?}) must be left-aligned in top-bar-status-row ({:?})",
        audio_status_bounds,
        status_row_bounds
    );

    // Toggle right pane state & label
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.state.right_pane_collapsed);
            assert!(app.right_pane_toggle_label().contains("Show Voice"));
        })
        .unwrap();
    click_selector(&mut vcx, "toggle-right-pane");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(!app.state.right_pane_collapsed);
            assert!(app.right_pane_toggle_label().contains("Hide Voice"));
        })
        .unwrap();
    click_selector(&mut vcx, "toggle-right-pane");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.state.right_pane_collapsed);
            assert!(app.right_pane_toggle_label().contains("Show Voice"));
        })
        .unwrap();

    // Waveform2D: buffer presets are inside waveform-toolbar (not top-bar) and above waveform-scroll
    let wf_toolbar_bounds = vcx
        .debug_bounds("waveform-toolbar")
        .expect("waveform-toolbar must be rendered");
    let wf_scroll_bounds = vcx
        .debug_bounds("waveform-scroll")
        .expect("waveform-scroll must be rendered");
    let buf_group_bounds = vcx
        .debug_bounds("waveform-buffer-presets")
        .expect("waveform-buffer-presets must be rendered in Waveform2D");
    assert!(
        buf_group_bounds.top() >= top_bar_bounds.bottom(),
        "waveform-buffer-presets must not be inside top-bar"
    );
    assert!(
        buf_group_bounds.top() >= wf_toolbar_bounds.top()
            && buf_group_bounds.bottom() <= wf_toolbar_bounds.bottom(),
        "waveform-buffer-presets must sit inside waveform-toolbar"
    );
    assert!(
        buf_group_bounds.bottom() <= wf_scroll_bounds.top(),
        "waveform-buffer-presets must sit above waveform-scroll"
    );
    for sel in BUFFER_PRESET_SELECTORS {
        let b = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("missing {sel} in Waveform2D"));
        assert!(
            b.top() >= wf_toolbar_bounds.top() && b.bottom() <= wf_toolbar_bounds.bottom(),
            "{sel} must sit inside waveform-toolbar"
        );
    }

    // Click buffer-preset-64 and buffer-preset-128 -> updates block_size_frames
    window
        .update(&mut vcx, |app, _window, _cx| {
            app.set_sync_buffer_switch_for_test(true);
        })
        .unwrap();
    click_selector(&mut vcx, "buffer-preset-64");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.audio_status.block_size_frames, 64);
        })
        .unwrap();
    click_selector(&mut vcx, "buffer-preset-128");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.audio_status.block_size_frames, 128);
        })
        .unwrap();

    // Split mode: waveform-toolbar and buffer presets sit above waveform-scroll-split
    click_selector(&mut vcx, "mode-split");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Split);
        })
        .unwrap();
    let split_toolbar = vcx
        .debug_bounds("waveform-toolbar")
        .expect("waveform-toolbar must be rendered in Split mode");
    let split_scroll = vcx
        .debug_bounds("waveform-scroll-split")
        .expect("waveform-scroll-split must be rendered in Split mode");
    let split_buf_group = vcx
        .debug_bounds("waveform-buffer-presets")
        .expect("waveform-buffer-presets must be rendered in Split mode");
    assert!(split_toolbar.bottom() <= split_scroll.top());
    assert!(split_buf_group.bottom() <= split_scroll.top());
    for sel in BUFFER_PRESET_SELECTORS {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "missing {sel} in Split mode"
        );
    }

    // NodeEditor mode (toggle Waveform off from Split): waveform-toolbar and buffer presets are hidden
    click_selector(&mut vcx, "mode-wf");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::NodeEditor);
        })
        .unwrap();
    assert!(vcx.debug_bounds("waveform-toolbar").is_none());
    assert!(vcx.debug_bounds("waveform-buffer-presets").is_none());
    for sel in BUFFER_PRESET_SELECTORS {
        assert!(vcx.debug_bounds(sel).is_none());
    }

    // BrowserDemo mode in Waveform2D (toggle Waveform on to Split, then Node Editor off to Waveform2D):
    // waveform-toolbar is shown, but buffer presets are hidden
    click_selector(&mut vcx, "mode-wf");
    click_selector(&mut vcx, "mode-ne");
    window
        .update(&mut vcx, |app, _window, cx| {
            app.trial_banner.target = RuntimeTarget::BrowserDemo;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("waveform-toolbar").is_some());
    assert!(vcx.debug_bounds("waveform-buffer-presets").is_none());
    for sel in BUFFER_PRESET_SELECTORS {
        assert!(vcx.debug_bounds(sel).is_none());
    }
}

#[gpui::test]
fn adr0082_i3_a3_narrow_viewport_top_bar_and_waveform_toolbar_wrap(cx: &mut gpui::TestAppContext) {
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

    let wf_toolbar_bounds = vcx
        .debug_bounds("waveform-toolbar")
        .expect("waveform-toolbar must be rendered");
    let mut wf_tops = Vec::new();
    for selector in [
        "waveform-enabled-only",
        "scope-all",
        "scope-selected",
        "tb-500ms",
        "freeze-toggle",
        "buffer-preset-64",
        "buffer-preset-128",
        "buffer-preset-256",
        "buffer-preset-512",
    ] {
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
            b.left() >= wf_toolbar_bounds.left() && b.right() <= wf_toolbar_bounds.right(),
            "{selector} horizontally overflows waveform-toolbar: {:?} vs {:?}",
            b,
            wf_toolbar_bounds
        );
        assert!(
            b.top() >= wf_toolbar_bounds.top() && b.bottom() <= wf_toolbar_bounds.bottom(),
            "{selector} vertically overflows waveform-toolbar: {:?} vs {:?}",
            b,
            wf_toolbar_bounds
        );
        wf_tops.push(f32::from(b.top()));
    }
    let wf_min = wf_tops.iter().copied().fold(f32::INFINITY, f32::min);
    let wf_max = wf_tops.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        wf_max - wf_min >= PRIMARY_ACTION_MIN_HEIGHT_PX,
        "narrow viewport should wrap waveform-toolbar onto multiple rows (tops: {wf_tops:?})"
    );
}
