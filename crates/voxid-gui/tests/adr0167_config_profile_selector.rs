//! GUI tests for root ADR 0167: top bar `Config:` selector, dropdown menu, and Manage modal.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig, WindowBoundsConfig};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0167-gui-{label}-{}-{n}",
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
    cfg.window_bounds = Some(WindowBoundsConfig {
        x: 50.0,
        y: 60.0,
        width: 1200.0,
        height: 760.0,
        display_uuid: None,
    });
    cfg
}

#[gpui::test]
async fn adr0167_i1_a4_top_bar_config_selector_and_manage_modal(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("selector");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // config-profile-selector is housed inside top-bar-more (ADR 0201).
    assert!(vcx.debug_bounds("config-profile-selector").is_none());
    let more_pos = vcx
        .debug_bounds("top-bar-more")
        .expect("top-bar-more must be rendered")
        .center();
    vcx.simulate_click(more_pos, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("config-profile-selector").is_some());

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert_eq!(app.config_profile_label(), "(inline)");
            app.toggle_config_profile_menu();
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("config-profile-menu").is_some());
    assert!(vcx.debug_bounds("config-profile-manage").is_some());

    // Save As -> Switch -> Save -> Duplicate -> Rename -> Delete (guard & fallback-inline).
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.save_config_profile_as("chat", "Chat Setup", false, false, false)
                .unwrap();
            app.switch_config_profile("chat", Some(30.0)).unwrap();
            assert_eq!(app.config_profile_label(), "Chat Setup");
            assert_eq!(
                app.bridge().as_ref().unwrap().config().window_bounds,
                Some(WindowBoundsConfig {
                    x: 50.0,
                    y: 60.0,
                    width: 1200.0,
                    height: 760.0,
                    display_uuid: None,
                })
            );
            app.save_active_config_profile().unwrap();
            app.duplicate_config_profile("chat", "chat-dup", Some("Chat Dup"), false)
                .unwrap();
            app.rename_config_profile("chat", "chat-v2", Some("Chat V2"))
                .unwrap();
            assert_eq!(app.config_profile_label(), "Chat V2");
            assert!(app.delete_config_profile("chat-v2", false).is_err());
            app.delete_config_profile("chat-v2", true).unwrap();
            assert_eq!(app.config_profile_label(), "(inline)");

            app.open_config_profile_manage_modal();
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("config-profile-manage-modal").is_some());
    assert!(vcx.debug_bounds("config-profile-row-chat-dup").is_some());

    let _ = fs::remove_dir_all(&dir);
}
