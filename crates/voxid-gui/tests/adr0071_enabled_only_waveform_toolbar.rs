//! Integration tests for ADR 0071: Enabled Only toggle moved above waveform and unified with WaveformScope
//! (docs/adr/0071-move-enabled-only-toggle-above-waveform.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, ChannelId, SelectionTarget, WaveformScope};
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::tokens::{PRIMARY_ACTION_MIN_HEIGHT_PX, WCAG_TARGET_MIN_PX};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0071-gui-{label}-{}-{n}",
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
fn adr0071_i1_i2_structural_toolbar_and_sidebar_separation() {
    let sidebar_rs = include_str!("../src/app/views/sidebar.rs");
    let waveform_rs = include_str!("../src/app/views/waveform.rs");
    let sidebar_fn = extract_fn_body(sidebar_rs, "pub(in crate::app) fn render_sidebar(");
    let center_fn = extract_fn_body(waveform_rs, "pub(in crate::app) fn render_center_pane(");

    assert!(
        !sidebar_fn.contains("filter-enabled"),
        "render_sidebar must not contain filter-enabled button"
    );
    assert!(
        !center_fn.contains("scope-enabled"),
        "render_center_pane must not contain duplicate scope-enabled button"
    );
    assert!(
        center_fn.contains("waveform-enabled-only"),
        "render_center_pane must contain waveform-enabled-only button"
    );
    assert!(
        center_fn.contains("flex_wrap"),
        "render_center_pane toolbars must use flex_wrap"
    );
    assert!(
        center_fn.contains("flex_shrink_0"),
        "render_center_pane toolbar buttons must use flex_shrink_0"
    );
}

#[gpui::test]
fn adr0071_i1_i2_i3_a1_a2_a3_waveform_enabled_only_placement_and_toggle(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("placement-toggle");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    let mut mic1 = InputDevice::new("in-1", "Mic 1");
    mic1.enabled = true;
    let mut mic2 = InputDevice::new("in-2", "Mic 2");
    mic2.enabled = false;
    cfg.inputs.push(mic1);
    cfg.inputs.push(mic2);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Verify Waveform2D mode: waveform-toolbar and waveform-enabled-only sit above waveform-scroll
    assert!(vcx.debug_bounds("filter-enabled").is_none());
    assert!(vcx.debug_bounds("scope-enabled").is_none());
    let wf_toolbar_bounds = vcx
        .debug_bounds("waveform-toolbar")
        .expect("waveform-toolbar must be rendered in Waveform2D mode");
    let enabled_btn_bounds = vcx
        .debug_bounds("waveform-enabled-only")
        .expect("waveform-enabled-only must be rendered in Waveform2D mode");
    let wf_scroll_bounds = vcx
        .debug_bounds("waveform-scroll")
        .expect("waveform-scroll must be rendered in Waveform2D mode");
    assert!(
        wf_toolbar_bounds.bottom() <= wf_scroll_bounds.top(),
        "waveform-toolbar bottom ({:?}) must be <= waveform-scroll top ({:?})",
        wf_toolbar_bounds.bottom(),
        wf_scroll_bounds.top()
    );
    assert!(
        enabled_btn_bounds.bottom() <= wf_scroll_bounds.top(),
        "waveform-enabled-only must sit above waveform-scroll"
    );

    // Initial state: WaveformScope::All -> 3 channels (2 inputs + 1 output), 2 enabled (Mic 1 + Main)
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.waveform_scope, WaveformScope::All);
            assert!(!app.state.sidebar_filter.enabled_only);
            assert_eq!(app.state.visible_waveform_channels().len(), 3);
            assert_eq!(app.state.filtered_channels().len(), 3);
        })
        .unwrap();

    // Click waveform-enabled-only -> switches to EnabledOnly (2 enabled channels), sidebar stays 3
    click_selector(&mut vcx, "waveform-enabled-only");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.waveform_scope, WaveformScope::EnabledOnly);
            assert!(app.state.is_waveform_enabled_only());
            assert!(!app.state.sidebar_filter.enabled_only);
            assert_eq!(app.state.visible_waveform_channels().len(), 2);
            assert_eq!(app.state.filtered_channels().len(), 3);
        })
        .unwrap();

    // Click waveform-enabled-only again -> returns to All (3 channels)
    click_selector(&mut vcx, "waveform-enabled-only");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.waveform_scope, WaveformScope::All);
            assert!(!app.state.is_waveform_enabled_only());
            assert_eq!(app.state.visible_waveform_channels().len(), 3);
        })
        .unwrap();

    // Switch to SelectedOnly, then click waveform-enabled-only -> transitions to EnabledOnly
    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.selected_target = Some(SelectionTarget::Channel(ChannelId(0)));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    click_selector(&mut vcx, "scope-selected");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.waveform_scope, WaveformScope::SelectedOnly);
        })
        .unwrap();
    click_selector(&mut vcx, "waveform-enabled-only");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.waveform_scope, WaveformScope::EnabledOnly);
        })
        .unwrap();

    // Switch to Split mode -> waveform-toolbar sits directly above waveform-scroll-split
    click_selector(&mut vcx, "mode-split");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::Split);
        })
        .unwrap();
    assert!(vcx.debug_bounds("filter-enabled").is_none());
    assert!(vcx.debug_bounds("scope-enabled").is_none());
    let split_toolbar_bounds = vcx
        .debug_bounds("waveform-toolbar")
        .expect("waveform-toolbar must be rendered in Split mode");
    let split_scroll_bounds = vcx
        .debug_bounds("waveform-scroll-split")
        .expect("waveform-scroll-split must be rendered in Split mode");
    assert!(
        split_toolbar_bounds.bottom() <= split_scroll_bounds.top(),
        "waveform-toolbar bottom ({:?}) must be <= waveform-scroll-split top ({:?})",
        split_toolbar_bounds.bottom(),
        split_scroll_bounds.top()
    );

    // Switch to NodeEditor mode by toggling Waveform off from Split -> waveform-toolbar is hidden
    click_selector(&mut vcx, "mode-wf");
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.center_pane_mode, CenterPaneMode::NodeEditor);
        })
        .unwrap();
    assert!(vcx.debug_bounds("waveform-toolbar").is_none());
    assert!(vcx.debug_bounds("waveform-enabled-only").is_none());
}

#[gpui::test]
fn adr0071_i4_a4_narrow_viewport_wrapping_and_target_size(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("narrow-wrap");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    // Sidebar is 330 px wide; 680 px window gives ~350 px center pane width (< 540 px) -> wraps.
    let window = cx.open_window(size(px(680.0), px(720.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let toolbar_bounds = vcx
        .debug_bounds("waveform-toolbar")
        .expect("waveform-toolbar must be rendered");

    let mut row_tops = Vec::new();
    for selector in [
        "waveform-enabled-only",
        "scope-all",
        "scope-selected",
        "tb-500ms",
        "freeze-toggle",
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
            b.left() >= toolbar_bounds.left() && b.right() <= toolbar_bounds.right(),
            "{selector} horizontally overflows waveform-toolbar: {:?} vs {:?}",
            b,
            toolbar_bounds
        );
        assert!(
            b.top() >= toolbar_bounds.top() && b.bottom() <= toolbar_bounds.bottom(),
            "{selector} vertically overflows waveform-toolbar: {:?} vs {:?}",
            b,
            toolbar_bounds
        );
        row_tops.push(f32::from(b.top()));
    }

    let min_top = row_tops.iter().copied().fold(f32::INFINITY, f32::min);
    let max_top = row_tops.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_top - min_top >= PRIMARY_ACTION_MIN_HEIGHT_PX,
        "narrow viewport should wrap buttons onto multiple rows (tops: {row_tops:?})"
    );
}
