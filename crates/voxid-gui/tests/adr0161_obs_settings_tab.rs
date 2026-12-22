//! GUI tests for ADR 0161: Settings modal `OBS` tab (`SettingsTab::Obs`),
//! masked password rendering, non-loopback warning, and scene binding editing.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::{AssetTextField, SettingsTab, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0161-gui-{label}-{}-{n}",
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

#[gpui::test]
async fn adr0161_i2_a4_obs_settings_tab_masks_password_and_edits_bindings(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("obs-tab");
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
            app.set_settings_tab(SettingsTab::Obs);
            assert_eq!(app.forms().settings_tab(), SettingsTab::Obs);
            assert_eq!(app.obs_connection_state_label(), "Disabled");
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-nav-obs").is_some());
    assert!(vcx.debug_bounds("settings-pane-obs").is_some());
    assert!(vcx.debug_bounds("settings-obs-status").is_some());
    assert!(vcx.debug_bounds("settings-obs-remote-warning").is_none());

    // Enter a non-loopback URL and password draft: warning appears and password is masked.
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::ObsUrl, "ws://192.0.2.10:4455".to_string());
            assert!(app.obs_url_is_non_loopback());
            app.forms_mut_for_test().set_text_for_test(
                AssetTextField::ObsPassword,
                "super-secret-value".to_string(),
            );
            let masked = app.obs_password_display_masked();
            assert!(!masked.contains("super-secret-value"));
            assert!(masked.chars().all(|c| c == '•'));
            // Saving insecure remote ws:// without allow_insecure_remote must fail.
            assert!(app.save_obs_settings().is_err());
            assert!(app.forms().obs_settings_error().is_some());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-obs-remote-warning").is_some());

    // Revert to loopback and edit scene bindings.
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.forms_mut_for_test()
                .set_text_for_test(AssetTextField::ObsUrl, "ws://127.0.0.1:4455".to_string());
            app.save_obs_settings().unwrap();
            app.add_obs_scene_binding("Chat", Some("talk"), Some("moe-voice"))
                .unwrap();
            assert!(
                app.add_obs_scene_binding("Chat", Some("dup"), None)
                    .is_err(),
                "duplicate scene binding must be rejected"
            );
            assert_eq!(
                app.bridge()
                    .as_ref()
                    .unwrap()
                    .config()
                    .obs_websocket
                    .scene_bindings
                    .len(),
                1
            );
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-obs-binding-remove-0").is_some());

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.remove_obs_scene_binding("Chat").unwrap();
            assert!(
                app.bridge()
                    .as_ref()
                    .unwrap()
                    .config()
                    .obs_websocket
                    .scene_bindings
                    .is_empty()
            );
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let _ = fs::remove_dir_all(&dir);
}
