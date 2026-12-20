//! Integration tests for ADR 0047: Prominent Foley REC Button and Recorded Category
//! (docs/adr/0047-prominent-foley-rec-button-and-recorded-category.md).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{InputDevice, OutputDevice, RecordingTarget, VoxidConfig};
use voxid::fs::save_config;
use voxid::web_trial::RuntimeTarget;
use voxid_gui::app::{
    RecordingToggleStyle, SidebarTab, VoxidApp, recording_target_summary,
    recording_toggle_presentation,
};
use voxid_gui::icons::IconKind;
use voxid_gui::ui::tokens::{ACCENT_RED, BG_REC_ACTIVE_HOVER};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0047-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config(rec_dir: &Path) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.recording.output_dir = Some(rec_dir.display().to_string());
    cfg.recording.target = RecordingTarget::Input {
        id: "mic-1".to_string(),
    };
    cfg
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let center = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to be rendered"))
        .center();
    vcx.simulate_mouse_move(center, None, gpui::Modifiers::default());
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position: center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    });
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0047_i1_a1_recorded_category_labels_unified(cx: &mut gpui::TestAppContext) {
    // Structural check (I1, A1): both asset-cat-rec and manual-cat-rec use "Recorded", never "REC" or "Rec'd".
    let app_rs = include_str!("../src/app/views/assets_sidebar.rs");
    assert!(
        !app_rs.contains("\"Rec'd\""),
        "app.rs must not use abbreviated \"Rec'd\" label"
    );
    let manual_cat_idx = app_rs
        .find("\"manual-cat-rec\"")
        .expect("manual-cat-rec must exist in app.rs");
    let manual_cat_slice = &app_rs[manual_cat_idx..manual_cat_idx + 120];
    assert!(
        manual_cat_slice.contains("\"Recorded\"") && !manual_cat_slice.contains("\"REC\""),
        "manual-cat-rec must display \"Recorded\" instead of \"REC\""
    );

    let dir = temp_dir("i1");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.sidebar_tab = SidebarTab::Assets;
            this.show_manual_asset_form = true;
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(
        vcx.debug_bounds("asset-cat-rec").is_some(),
        "expected asset-cat-rec to be rendered"
    );
    assert!(
        vcx.debug_bounds("manual-cat-rec").is_some(),
        "expected manual-cat-rec to be rendered"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0047_i2_a2_prominent_rec_transport_and_target_link(cx: &mut gpui::TestAppContext) {
    // 1. Presentation state & style checks (I2, ADR 0075)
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
        recording_target_summary(&RecordingTarget::MonitorOutput),
        "Target: Monitor"
    );
    assert_eq!(
        recording_target_summary(&RecordingTarget::Input {
            id: "mic-1".to_string(),
        }),
        "Target: In mic-1"
    );
    assert_eq!(
        recording_target_summary(&RecordingTarget::OutputBus {
            id: "main".to_string(),
        }),
        "Target: Bus main"
    );

    // 2. GPUI layout, click-to-record, target-link-to-settings, and browser demo guard
    let dir = temp_dir("i2");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("recorded");
    save_config(&cfg_path, &sample_config(&rec_dir)).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let transport_bounds = vcx
        .debug_bounds("recording-transport")
        .expect("recording-transport must be rendered");
    let rec_bounds = vcx
        .debug_bounds("recording-toggle")
        .expect("recording-toggle must be rendered");
    let pill_bounds = vcx
        .debug_bounds("profile-cycle")
        .expect("profile-cycle must be rendered");

    // recording-toggle is more prominent than standard pill_button
    assert!(
        rec_bounds.size.height > pill_bounds.size.height,
        "recording-toggle height ({:?}) should exceed standard pill_button ({:?})",
        rec_bounds.size.height,
        pill_bounds.size.height
    );
    assert!(transport_bounds.contains(&rec_bounds.center()));

    // recording-target-link is progressively disclosed inside top-bar-more (ADR 0201).
    assert!(vcx.debug_bounds("recording-target-link").is_none());

    // Click recording-toggle -> starts recording
    click_selector(&mut vcx, "recording-toggle");
    window
        .read_with(&vcx, |this, _cx| {
            assert!(this.state.audio_status.recording_active);
        })
        .unwrap();

    // Click recording-toggle again -> stops recording
    click_selector(&mut vcx, "recording-toggle");
    window
        .read_with(&vcx, |this, _cx| {
            assert!(!this.state.audio_status.recording_active);
        })
        .unwrap();

    // Open top-bar-more and click recording-target-link -> opens Settings panel
    click_selector(&mut vcx, "top-bar-more");
    assert!(vcx.debug_bounds("recording-target-link").is_some());
    click_selector(&mut vcx, "recording-target-link");
    window
        .read_with(&vcx, |this, _cx| {
            assert!(this.show_settings_panel);
        })
        .unwrap();

    // Browser demo mode: recording-toggle yields its slot to demo-audio-toggle (ADR 0201),
    // and calling toggle_recording() directly must still refuse to record.
    window
        .update(&mut vcx, |this, window, cx| {
            this.show_settings_panel = false;
            this.trial_banner.target = RuntimeTarget::BrowserDemo;
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("demo-audio-toggle").is_some());
    assert!(vcx.debug_bounds("recording-toggle").is_none());
    window
        .update(&mut vcx, |this, _window, cx| {
            this.toggle_recording();
            cx.notify();
        })
        .unwrap();
    window
        .read_with(&vcx, |this, _cx| {
            assert!(!this.state.audio_status.recording_active);
            assert!(this.recording_status_notice.is_some());
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
