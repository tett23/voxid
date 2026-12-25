use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase,
    VisualTestContext, point, px, size,
};

use voxid::catalog::{CatalogAppEntry, CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot};
use voxid::config::{InputDevice, InputSoloMode, InputSourceKind, VoxidConfig};
use voxid::driver::{Compatibility, MicrophonePermission, PreflightReport, SystemAudioPermission};
use voxid::fs::save_config;
use voxid_gui::app::{PickerKind, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0103-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Without warnings, whether or not the audio driver of the OS is installed.
fn preflight_without_warnings() -> PreflightReport {
    PreflightReport {
        compatibility: Compatibility::NotApplicable,
        microphone: MicrophonePermission::NotApplicable,
        system_audio: SystemAudioPermission::NotApplicable,
        warnings: Vec::new(),
        virtual_routing_ready: true,
    }
}

fn config_with_many_inputs(count: usize) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    for i in 0..count {
        cfg.inputs.push(InputDevice {
            id: format!("in-{i}"),
            name: format!("Input {i}"),
            enabled: true,
            source_kind: InputSourceKind::Virtual,
            app_selector: None,
            driver_device: None,
            audio_file: None,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: InputSoloMode::Off,
            phase_invert: false,
            delay_ms: 0.0,
            bypass: false,
            channel_mode: Default::default(),
            eq: Default::default(),
            mute_system_output: false,
        });
    }
    cfg
}

fn rich_catalog(item_count: usize) -> CatalogSnapshot {
    CatalogSnapshot {
        capabilities: CatalogCapabilities {
            supports_physical_inputs: true,
            supports_physical_outputs: true,
            supports_application_audio: true,
            supports_system_audio: true,
        },
        physical_inputs: (0..item_count)
            .map(|i| CatalogDeviceEntry {
                uid: format!("in-dev-{i}"),
                name: format!("Physical Input {i}"),
                channels: 2,
                sample_rate_hz: 48_000,
                is_default: i == 0,
            })
            .collect(),
        physical_outputs: (0..item_count)
            .map(|i| CatalogDeviceEntry {
                uid: format!("out-dev-{i}"),
                name: format!("Physical Output {i}"),
                channels: 2,
                sample_rate_hz: 48_000,
                is_default: i == 0,
            })
            .collect(),
        applications: (0..item_count)
            .map(|i| CatalogAppEntry {
                pid: 1000 + i as u32,
                name: format!("App {i}"),
                bundle_id: Some(format!("com.example.app{i}")),
            })
            .collect(),
        system_audio_available: true,
    }
}

fn simulate_scroll_y(vcx: &mut VisualTestContext, position: Point<Pixels>, dy: f32) {
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0103_i1_i2_i3_a1_a2_picker_scroll_does_not_scroll_sidebar(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("picker-scroll");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &config_with_many_inputs(24)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        let mut app =
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone());
        // The banner pushes the picker out of the visible part of the sidebar.
        app.driver_mut_for_test()
            .set_preflight_for_test(preflight_without_warnings());
        app
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let app = window.root(cx).unwrap();

    // Verify InputSource picker scroll isolation.
    app.update(cx, |this, cx| {
        this.open_picker(PickerKind::InputSource);
        this.catalog_snapshot = rich_catalog(20);
        cx.notify();
    });
    vcx.run_until_parked();

    let list_bounds = vcx
        .debug_bounds("picker-scroll-list")
        .expect("picker-scroll-list bounds must exist");
    let search_bounds = vcx
        .debug_bounds("picker-search-bar")
        .expect("picker-search-bar bounds must exist");

    let (sidebar_before, picker_before) = app.read_with(cx, |this, _| {
        (
            this.sidebar_scroll_handle.offset(),
            this.picker_scroll_handle.offset(),
        )
    });

    // Scroll down on picker-scroll-list -> picker scrolls, sidebar does not.
    simulate_scroll_y(&mut vcx, list_bounds.center(), -120.0);

    let (sidebar_after_list, picker_after_list) = app.read_with(cx, |this, _| {
        (
            this.sidebar_scroll_handle.offset(),
            this.picker_scroll_handle.offset(),
        )
    });
    assert_eq!(
        sidebar_after_list, sidebar_before,
        "sidebar-scroll must not move when scrolling picker-scroll-list (I1, A1)"
    );
    assert!(
        picker_after_list.y < picker_before.y,
        "picker-scroll-list must scroll down: before={:?}, after={:?} (I2, A1)",
        picker_before,
        picker_after_list
    );

    // Scroll to the bottom edge and continue scrolling -> sidebar still does not move.
    for _ in 0..10 {
        simulate_scroll_y(&mut vcx, list_bounds.center(), -400.0);
    }
    let picker_at_bottom = app.read_with(cx, |this, _| this.picker_scroll_handle.offset());
    simulate_scroll_y(&mut vcx, list_bounds.center(), -200.0);

    let (sidebar_at_edge, picker_after_edge) = app.read_with(cx, |this, _| {
        (
            this.sidebar_scroll_handle.offset(),
            this.picker_scroll_handle.offset(),
        )
    });
    assert_eq!(
        picker_after_edge, picker_at_bottom,
        "picker-scroll-list at bottom edge should not scroll further"
    );
    assert_eq!(
        sidebar_at_edge, sidebar_before,
        "sidebar-scroll must not move when picker-scroll-list is at bottom edge (I3, A2)"
    );

    // Scroll on picker-search-bar (non-scrollable area inside picker) -> sidebar does not move.
    simulate_scroll_y(&mut vcx, search_bounds.center(), -120.0);
    let sidebar_after_search = app.read_with(cx, |this, _| this.sidebar_scroll_handle.offset());
    assert_eq!(
        sidebar_after_search, sidebar_before,
        "sidebar-scroll must not move when scrolling picker-search-bar (I1, A2)"
    );

    // Also verify OutputTarget picker resets picker_scroll_handle and isolates scroll.
    app.update(cx, |this, cx| {
        this.open_picker(PickerKind::OutputTarget);
        this.catalog_snapshot = rich_catalog(20);
        cx.notify();
    });
    vcx.run_until_parked();

    let picker_reset = app.read_with(cx, |this, _| this.picker_scroll_handle.offset());
    assert_eq!(
        picker_reset,
        point(px(0.0), px(0.0)),
        "open_picker must reset picker_scroll_handle offset"
    );

    let out_list_bounds = vcx
        .debug_bounds("picker-scroll-list")
        .expect("picker-scroll-list bounds must exist for OutputTarget");
    simulate_scroll_y(&mut vcx, out_list_bounds.center(), -120.0);

    let (sidebar_after_out, picker_after_out) = app.read_with(cx, |this, _| {
        (
            this.sidebar_scroll_handle.offset(),
            this.picker_scroll_handle.offset(),
        )
    });
    assert_eq!(
        sidebar_after_out, sidebar_before,
        "sidebar-scroll must not move in OutputTarget picker (I1, A1)"
    );
    assert!(
        picker_after_out.y < px(0.0),
        "OutputTarget picker-scroll-list must scroll down (I2, A1)"
    );
}

#[gpui::test]
async fn adr0103_i4_a3_sidebar_scroll_works_after_closing_picker(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("sidebar-after-close");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &config_with_many_inputs(24)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        let mut app =
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone());
        // The banner pushes the picker out of the visible part of the sidebar.
        app.driver_mut_for_test()
            .set_preflight_for_test(preflight_without_warnings());
        app
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let app = window.root(cx).unwrap();

    // Open picker then close it.
    app.update(cx, |this, cx| {
        this.open_picker(PickerKind::InputSource);
        cx.notify();
    });
    vcx.run_until_parked();

    app.update(cx, |this, cx| {
        this.ui.close_picker();
        this.picker_search_query.clear();
        cx.notify();
    });
    vcx.run_until_parked();

    let sidebar_bounds = vcx
        .debug_bounds("sidebar-scroll")
        .expect("sidebar-scroll bounds must exist");
    let sidebar_before = app.read_with(cx, |this, _| this.sidebar_scroll_handle.offset());

    simulate_scroll_y(&mut vcx, sidebar_bounds.center(), -120.0);

    let sidebar_after = app.read_with(cx, |this, _| this.sidebar_scroll_handle.offset());
    assert!(
        sidebar_after.y < sidebar_before.y,
        "sidebar-scroll must scroll after closing picker: before={:?}, after={:?} (I4, A3)",
        sidebar_before,
        sidebar_after
    );
}
