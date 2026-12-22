//! GUI integration tests for ADR 0137:
//! - Empty/whitespace `Add` button disabled state and Enter key no-op in `Settings -> Assets` (`I1`–`I3`, `A1`–`A3`)
//! - Horizontal overflow prevention in `Settings` modal (`I4`, `A4`)

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, Bounds, Keystroke, Modifiers, Pixels, VisualTestContext};
use voxid::config::{AudioAssetCategory, InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::{AssetTextField, SettingsTab, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0137-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

fn bounds_of(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"))
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let pos = bounds_of(vcx, selector).center();
    vcx.simulate_click(pos, Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0137_i1_a1_empty_asset_dir_disables_add_button_without_error(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("empty-add");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Assets);
            app.set_settings_asset_category(AudioAssetCategory::Bgm);
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::AssetLoadDir, "");
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    // Clicking disabled Add with empty input must be a no-op with no error.
    click_selector(&mut vcx, "settings-assets-add-path");

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert_eq!(app.forms().asset_settings_error(), None);
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::AssetLoadDir, "   \t  ".to_string());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    // Clicking disabled Add with whitespace-only input must also be a no-op with no error.
    click_selector(&mut vcx, "settings-assets-add-path");

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |app, _| {
            assert_eq!(app.forms().asset_settings_error(), None);
        });
    })
    .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0137_i2_a3_empty_asset_dir_enter_key_is_noop(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("empty-enter");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Assets);
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::AssetLoadDir, "");
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    // Focus the AssetLoadDir field by clicking it, then press Enter with empty input.
    click_selector(&mut vcx, "settings-assets-dir-input");
    vcx.dispatch_keystroke(window.into(), Keystroke::parse("enter").unwrap());
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert_eq!(app.forms().editing(), Some(AssetTextField::AssetLoadDir));
            assert_eq!(app.forms().asset_settings_error(), None);
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::AssetLoadDir, "   ".to_string());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    // Press Enter again with whitespace-only input.
    vcx.dispatch_keystroke(window.into(), Keystroke::parse("enter").unwrap());
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |app, _| {
            assert_eq!(app.forms().asset_settings_error(), None);
        });
    })
    .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0137_i3_a2_non_empty_valid_and_invalid_asset_dir_still_works(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("nonempty-add");
    let cfg_path = dir.join("config.toml");
    let valid_extra = dir.join("extra_bgm");
    fs::create_dir_all(&valid_extra).unwrap();
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Assets);
            app.set_settings_asset_category(AudioAssetCategory::Bgm);
            app.forms_mut_for_test().set_text_for_test(
                AssetTextField::AssetLoadDir,
                valid_extra.display().to_string(),
            );
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    // Non-empty valid path enables Add button and adds the directory on click.
    click_selector(&mut vcx, "settings-assets-add-path");

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert_eq!(app.forms().asset_settings_error(), None);
            assert!(app.forms().text(AssetTextField::AssetLoadDir).is_empty());
            // Non-empty invalid path still sets asset_settings_error when clicked.
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::AssetLoadDir, "../bad".to_string());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "settings-assets-add-path");

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert!(app.forms().asset_settings_error().is_some());
            // Clear error and verify Enter key on non-empty invalid path also sets error.
            app.forms_mut_for_test().finish_asset_dir_removed();
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "settings-assets-dir-input");
    vcx.dispatch_keystroke(window.into(), Keystroke::parse("enter").unwrap());
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.read_with(cx, |app, _| {
            assert!(app.forms().asset_settings_error().is_some());
        });
    })
    .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0137_i4_a4_long_path_and_error_do_not_overflow_settings_modal(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("layout-bounds");
    let cfg_path = dir.join("config.toml");
    let long_segment = "very_long_directory_segment_for_overflow_verification_1234567890";
    let long_path =
        format!("/tmp/{long_segment}/{long_segment}/assets_audio_collection_with_extra_length");
    assert!(long_path.len() > 120);

    let mut cfg = sample_config();
    cfg.assets.asset_dirs.bgm.push(long_path.clone());
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let long_error = format!(
        "invalid configuration: invalid assets.asset_dirs.bgm: {}",
        "long_error_token_".repeat(10)
    );

    // Check Assets tab containment with long path, long input, and long error.
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Assets);
            app.set_settings_asset_category(AudioAssetCategory::Bgm);
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::AssetLoadDir, long_path.clone());
            app.forms_mut_for_test().fail_asset_dirs(long_error.clone());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let modal_bounds = bounds_of(&mut vcx, "settings-panel-modal");
    let modal_right = f32::from(modal_bounds.right());
    let modal_left = f32::from(modal_bounds.left());
    assert!(
        (f32::from(modal_bounds.size.width) - 700.0).abs() <= 1.0,
        "expected modal width ~700px, got {:?}",
        modal_bounds.size.width
    );

    for selector in [
        "settings-pane-assets",
        "settings-assets-cat-bgm",
        "settings-assets-cat-sfx",
        "settings-assets-cat-recorded",
        "settings-assets-dir-remove-0",
        "settings-assets-dir-remove-1",
        "settings-assets-dir-input",
        "settings-assets-add-path",
        "settings-assets-add-folder",
    ] {
        let b = bounds_of(&mut vcx, selector);
        assert!(
            f32::from(b.left()) >= modal_left - 0.5 && f32::from(b.right()) <= modal_right + 0.5,
            "`{selector}` bounds {:?} exceed modal [{modal_left}, {modal_right}]",
            b
        );
    }

    // Check Recording tab containment with long path and long error.
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.set_settings_tab(SettingsTab::Recording);
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::RecordingOutputDir, long_path.clone());
            app.forms_mut_for_test().fail_recording(long_error.clone());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let modal_bounds = bounds_of(&mut vcx, "settings-panel-modal");
    let modal_right = f32::from(modal_bounds.right());
    let modal_left = f32::from(modal_bounds.left());

    for selector in [
        "settings-pane-recording",
        "recording-dir-input",
        "recording-choose-folder",
        "recording-reset-default",
        "recording-save-settings",
    ] {
        let b = bounds_of(&mut vcx, selector);
        assert!(
            f32::from(b.left()) >= modal_left - 0.5 && f32::from(b.right()) <= modal_right + 0.5,
            "`{selector}` bounds {:?} exceed modal [{modal_left}, {modal_right}]",
            b
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
