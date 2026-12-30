//! GUI integration tests for ADR 0128: two-pane Settings modal (`Recording` and `Assets`),
//! multiple asset directories per category, persistence to `config.toml`, and catalog rescan (`I1`, `I5`, `A1`–`A5`).

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::config::{AudioAssetCategory, InputDevice, OutputDevice, RecordingTarget, VoxidConfig};
use voxid_gui::app::{AssetTextField, SettingsTab, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0128-gui-{label}-{}-{n}",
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
async fn adr0128_i1_a1_settings_sidebar_switches_between_recording_and_assets(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("nav");
    let cfg_path = dir.join("config.toml");
    deck_support::save_files(&cfg_path, &sample_config());

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            assert!(app.ui.is_settings_shown());
            assert_eq!(app.forms().settings_tab(), SettingsTab::Recording);
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-nav-recording").is_some());
    assert!(vcx.debug_bounds("settings-nav-assets").is_some());
    assert!(vcx.debug_bounds("settings-pane-recording").is_some());
    assert!(vcx.debug_bounds("settings-pane-assets").is_none());

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.set_settings_tab(SettingsTab::Assets);
            assert_eq!(app.forms().settings_tab(), SettingsTab::Assets);
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-pane-assets").is_some());
    assert!(vcx.debug_bounds("settings-pane-recording").is_none());
    assert!(vcx.debug_bounds("settings-assets-cat-bgm").is_some());
    assert!(vcx.debug_bounds("settings-assets-cat-sfx").is_some());
    assert!(vcx.debug_bounds("settings-assets-cat-recorded").is_some());

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.set_settings_tab(SettingsTab::Recording);
            assert_eq!(app.forms().settings_tab(), SettingsTab::Recording);
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("settings-pane-recording").is_some());
    assert!(vcx.debug_bounds("settings-pane-assets").is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0128_a2_recording_tab_persists_target_and_output_dir(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("rec");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("custom-rec");
    deck_support::save_files(&cfg_path, &sample_config());

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.forms_mut_for_test().set_text_for_test(
                AssetTextField::RecordingOutputDir,
                rec_dir.display().to_string(),
            );
            app.forms_mut_for_test()
                .choose_recording_target(RecordingTarget::Input {
                    id: "mic".to_string(),
                });
            app.save_recording_settings();
            assert!(app.forms().recording_settings_error().is_none());
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let saved = deck_support::saved_files(&cfg_path);
    assert_eq!(
        saved.recording.output_dir.as_deref(),
        Some(rec_dir.to_string_lossy().as_ref())
    );
    assert_eq!(
        saved.recording.target,
        RecordingTarget::Input {
            id: "mic".to_string(),
        }
    );

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.reset_recording_dir_default();
            assert!(
                app.forms()
                    .text(AssetTextField::RecordingOutputDir)
                    .is_empty()
            );
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let reset = deck_support::saved_files(&cfg_path);
    assert_eq!(reset.recording.output_dir, None);

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0128_i5_a3_a4_assets_tab_add_remove_persists_and_rescans(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("assets");
    let cfg_path = dir.join("config.toml");
    let bgm_extra_a = dir.join("bgm_extra_a");
    let bgm_extra_b = dir.join("bgm_extra_b");
    // config.toml separates the directories with `/` on every OS.
    let in_config = |dir: &PathBuf| dir.display().to_string().replace('\\', "/");
    fs::create_dir_all(&bgm_extra_a).unwrap();
    fs::create_dir_all(&bgm_extra_b).unwrap();
    fs::write(bgm_extra_a.join("song_a.wav"), b"RIFF0000WAVE").unwrap();
    fs::write(bgm_extra_b.join("song_b.wav"), b"RIFF0000WAVE").unwrap();

    deck_support::save_files(&cfg_path, &sample_config());

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Open settings -> switch to Assets -> add via text input & picker channel -> verify persistence + rescan
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    tx.send(Some(format!("{}/", bgm_extra_b.display())))
        .unwrap();

    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.toggle_settings_panel();
            app.set_settings_tab(SettingsTab::Assets);
            app.set_settings_asset_category(AudioAssetCategory::Bgm);
            app.forms_mut_for_test()
                .start_editing(AssetTextField::AssetLoadDir);
            app.forms_mut_for_test().set_text_for_test(
                AssetTextField::AssetLoadDir,
                bgm_extra_a.display().to_string(),
            );
            let raw = app.forms().text(AssetTextField::AssetLoadDir).to_string();
            app.add_asset_load_dir(&raw);
            assert!(app.forms().asset_settings_error().is_none());
            assert!(app.forms().text(AssetTextField::AssetLoadDir).is_empty());

            // Inject folder picker result and poll it
            app.inject_asset_folder_picker_rx_for_test(rx);
            assert!(app.tick_loading());

            // Invalid input sets error and does not persist
            app.add_asset_load_dir("../bad");
            assert!(app.forms().asset_settings_error().is_some());

            // Catalog should contain both song_a and song_b
            assert!(
                app.assets()
                    .catalog()
                    .entries
                    .iter()
                    .any(|e| e.name == "song_a")
            );
            assert!(
                app.assets()
                    .catalog()
                    .entries
                    .iter()
                    .any(|e| e.name == "song_b")
            );
            app.finish_loading_audio_for_test();
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let saved = deck_support::saved_files(&cfg_path);
    assert_eq!(
        saved.assets.asset_dirs.bgm,
        vec![
            "assets/bgm".to_string(),
            in_config(&bgm_extra_a),
            in_config(&bgm_extra_b),
        ]
    );

    // Remove first extra dir and verify config.toml + catalog update immediately
    vcx.update_window(window.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.remove_asset_load_dir(&in_config(&bgm_extra_a));
            assert!(app.forms().asset_settings_error().is_none());
            assert!(
                !app.assets()
                    .catalog()
                    .entries
                    .iter()
                    .any(|e| e.name == "song_a")
            );
            assert!(
                app.assets()
                    .catalog()
                    .entries
                    .iter()
                    .any(|e| e.name == "song_b")
            );
            app.finish_loading_audio_for_test();
            cx.notify();
        });
    })
    .unwrap();
    vcx.run_until_parked();

    let after_remove = deck_support::saved_files(&cfg_path);
    assert_eq!(
        after_remove.assets.asset_dirs.bgm,
        vec!["assets/bgm".to_string(), in_config(&bgm_extra_b)]
    );

    let _ = fs::remove_dir_all(&dir);
}
