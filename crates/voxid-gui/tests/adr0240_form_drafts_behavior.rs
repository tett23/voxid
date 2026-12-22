//! root ADR 0240 stage 3: moving the form drafts and the config profile form out of `VoxidApp`
//! keeps when they load, survive, and clear.

#![cfg(not(target_family = "wasm"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use gpui::{AppContext, Entity, KeyDownEvent, Keystroke, TestAppContext, VisualTestContext};
use voxid::config::{AudioAssetCategory, InputDevice, OutputDevice, RecordingTarget, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::SidebarTab;
use voxid_gui::app::{AssetTextField, SettingsTab, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx240f-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn new_app(cx: &mut TestAppContext) -> (Entity<VoxidApp>, PathBuf) {
    let dir = temp_dir();
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.recording.output_dir = Some(dir.join("rec").display().to_string());
    cfg.obs_websocket.password = Some("saved".to_string());
    cfg.obs_websocket.crossfade_ms = 25.0;
    save_config(&cfg_path, &cfg).unwrap();
    let rt = dir.join("rt");
    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt));
    (app, dir)
}

#[gpui::test]
fn adr0240_settings_drafts_survive_closing_and_reload_on_open(cx: &mut TestAppContext) {
    let (app, dir) = new_app(cx);
    let saved_dir = dir.join("rec").display().to_string();
    app.update(cx, |app, _| {
        assert_eq!(app.recording_dir_input, saved_dir);
        assert_eq!(app.obs_password_input, "");
        assert_eq!(app.obs_crossfade_ms_input, "30.0");

        app.toggle_settings_panel();
        assert_eq!(app.obs_password_input, "saved");
        assert_eq!(app.obs_crossfade_ms_input, "25.0");
        assert_eq!(app.obs_password_display_masked(), "•••••");

        app.recording_dir_input = "/draft".to_string();
        app.recording_target_draft = RecordingTarget::Input {
            id: "mic".to_string(),
        };
        app.asset_dir_input = "/assets".to_string();
        app.obs_password_input = "draft".to_string();
        app.obs_binding_scene_input = "Chat".to_string();
        app.add_asset_load_dir("../bad");
        assert!(app.asset_settings_error.is_some());
        app.active_asset_text_field = Some(AssetTextField::ObsPassword);

        app.close_settings_panel();
        assert_eq!(app.active_asset_text_field, None);
        assert_eq!(app.recording_dir_input, "/draft");
        assert_eq!(app.obs_password_input, "draft");
        assert!(app.asset_settings_error.is_some());

        app.toggle_settings_panel();
        assert_eq!(app.recording_dir_input, saved_dir);
        assert_eq!(app.recording_target_draft, RecordingTarget::MonitorOutput);
        assert_eq!(app.asset_dir_input, "");
        assert_eq!(app.obs_password_input, "saved");
        assert_eq!(app.asset_settings_error, None);
        // A binding that was not added yet stays.
        assert_eq!(app.obs_binding_scene_input, "Chat");
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_changing_the_tab_ends_settings_editing_only(cx: &mut TestAppContext) {
    let (app, dir) = new_app(cx);
    app.update(cx, |app, _| {
        app.toggle_settings_panel();
        app.active_asset_text_field = Some(AssetTextField::RecordingOutputDir);
        app.set_settings_tab(SettingsTab::Recording);
        assert_eq!(
            app.active_asset_text_field,
            Some(AssetTextField::RecordingOutputDir)
        );
        app.obs_password_input = "draft".to_string();
        app.set_settings_tab(SettingsTab::Obs);
        assert_eq!(app.active_asset_text_field, None);
        assert_eq!(app.active_settings_tab, SettingsTab::Obs);
        assert_eq!(app.obs_password_input, "saved");

        app.active_asset_text_field = Some(AssetTextField::SearchQuery);
        app.set_settings_tab(SettingsTab::Audio);
        app.close_settings_panel();
        assert_eq!(
            app.active_asset_text_field,
            Some(AssetTextField::SearchQuery)
        );
        assert_eq!(app.active_settings_tab, SettingsTab::Audio);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_cancelled_or_lost_folder_pickers_keep_the_drafts(cx: &mut TestAppContext) {
    let (app, dir) = new_app(cx);
    app.update(cx, |app, _| {
        app.recording_dir_input = "/draft".to_string();
        app.asset_dir_input = "/assets".to_string();
        for lost in [false, true] {
            let (rec_tx, rec_rx) = mpsc::channel();
            let (asset_tx, asset_rx) = mpsc::channel();
            app.inject_recording_folder_picker_rx_for_test(rec_rx);
            app.inject_asset_folder_picker_rx_for_test(asset_rx);
            assert!(app.is_recording_folder_picker_in_progress());
            assert!(app.is_asset_folder_picker_in_progress());
            assert_eq!(app.state.loading_tracker.active_count(), 2);
            if !lost {
                rec_tx.send(None).unwrap();
                asset_tx.send(None).unwrap();
            }
            drop((rec_tx, asset_tx));
            assert!(app.tick_loading());
            assert!(!app.is_recording_folder_picker_in_progress());
            assert!(!app.is_asset_folder_picker_in_progress());
            assert_eq!(app.state.loading_tracker.active_count(), 0);
            assert_eq!(app.recording_dir_input, "/draft");
            assert_eq!(app.asset_dir_input, "/assets");
            assert_eq!(app.recording_settings_error, None);
            assert_eq!(app.asset_settings_error, None);
        }
        // A new picker replaces the operation of the one that it supersedes.
        let (_old_tx, old_rx) = mpsc::channel();
        app.inject_recording_folder_picker_rx_for_test(old_rx);
        let (tx, rx) = mpsc::channel();
        app.inject_recording_folder_picker_rx_for_test(rx);
        assert_eq!(app.state.loading_tracker.active_count(), 1);
        tx.send(Some("/picked".to_string())).unwrap();
        assert!(app.tick_loading());
        assert_eq!(app.recording_dir_input, "/picked");
        assert_eq!(app.state.loading_tracker.active_count(), 0);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_obs_results_set_the_error_and_added_bindings_clear_the_drafts(cx: &mut TestAppContext) {
    let (app, dir) = new_app(cx);
    app.update(cx, |app, _| {
        app.toggle_settings_panel();
        // A crossfade that is not a number is refused without an error in the panel.
        app.obs_crossfade_ms_input = "fast".to_string();
        assert_eq!(
            app.save_obs_settings(),
            Err("crossfade_ms must be a valid number".to_string())
        );
        assert_eq!(app.obs_settings_error, None);

        app.obs_crossfade_ms_input = " 40 ".to_string();
        app.obs_url_input = "ws://192.0.2.10:4455".to_string();
        let err = app.save_obs_settings().unwrap_err();
        assert_eq!(app.obs_settings_error, Some(err));
        app.obs_url_input = " ws://127.0.0.1:4455 ".to_string();
        app.obs_password_input.clear();
        app.save_obs_settings().unwrap();
        assert_eq!(app.obs_settings_error, None);
        let obs = &app.bridge().unwrap().config().obs_websocket;
        assert_eq!(obs.url, "ws://127.0.0.1:4455");
        assert_eq!(obs.password, None);
        assert!((obs.crossfade_ms - 40.0).abs() < f32::EPSILON);

        app.obs_binding_scene_input = "Chat".to_string();
        app.obs_binding_snapshot_input = "talk".to_string();
        app.obs_binding_profile_input = "p".to_string();
        app.add_obs_scene_binding("Chat", Some("talk"), None)
            .unwrap();
        assert_eq!(app.obs_binding_scene_input, "");
        assert_eq!(app.obs_binding_snapshot_input, "");
        assert_eq!(app.obs_binding_profile_input, "");
        app.obs_binding_scene_input = "Chat".to_string();
        app.add_obs_scene_binding("Chat", Some("talk"), None)
            .unwrap_err();
        assert_eq!(app.obs_binding_scene_input, "Chat");
        assert!(app.obs_settings_error.is_some());
        app.remove_obs_scene_binding("Chat").unwrap();
        assert_eq!(app.obs_settings_error, None);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_saving_the_recording_drafts_ends_editing_and_reset_clears_them(cx: &mut TestAppContext) {
    let (app, dir) = new_app(cx);
    app.update(cx, |app, _| {
        app.toggle_settings_panel();
        app.recording_target_draft = RecordingTarget::Input {
            id: "gone".to_string(),
        };
        app.active_asset_text_field = Some(AssetTextField::RecordingOutputDir);
        app.reset_recording_dir_default();
        assert_eq!(app.recording_dir_input, "");
        assert_eq!(app.recording_target_draft, RecordingTarget::MonitorOutput);
        assert_eq!(
            app.active_asset_text_field,
            Some(AssetTextField::RecordingOutputDir)
        );

        app.recording_dir_input = dir.join("new").display().to_string();
        app.save_recording_settings();
        assert_eq!(app.recording_settings_error, None);
        assert_eq!(app.active_asset_text_field, None);
        let recording = &app.bridge().unwrap().config().recording;
        assert_eq!(
            recording.output_dir,
            Some(dir.join("new").display().to_string())
        );

        // The draft stays when the config cannot be written.
        let cfg_path = dir.join("config.toml");
        fs::remove_file(&cfg_path).unwrap();
        fs::create_dir(&cfg_path).unwrap();
        app.active_asset_text_field = Some(AssetTextField::RecordingOutputDir);
        app.save_recording_settings();
        assert!(app.recording_settings_error.is_some());
        assert!(app.active_asset_text_field.is_some());
        assert!(!app.recording_dir_input.is_empty());
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_manual_asset_form_closes_only_when_registered(cx: &mut TestAppContext) {
    let dir = temp_dir();
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let rt = dir.join("rt");
    let window = cx.add_window(|_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let press = |vcx: &mut VisualTestContext, key: &str| {
        vcx.simulate_event(KeyDownEvent {
            keystroke: Keystroke {
                key: key.to_string(),
                key_char: (key.len() == 1).then(|| key.to_string()),
                ..Keystroke::default()
            },
            is_held: false,
            prefer_character_input: false,
        });
        vcx.run_until_parked();
    };
    window
        .update(&mut vcx, |app, window, cx| {
            app.sidebar_tab = SidebarTab::Assets;
            app.show_manual_asset_form = true;
            app.manual_asset_name = "Voice".to_string();
            app.manual_asset_category = AudioAssetCategory::Sfx;
            app.active_asset_text_field = Some(AssetTextField::ManualPath);
            window.focus(&app.asset_text_focus, cx);
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    press(&mut vcx, "enter");
    window
        .update(&mut vcx, |app, _, _| {
            assert!(app.last_error.is_some());
            assert!(app.show_manual_asset_form);
            assert_eq!(app.manual_asset_name, "Voice");
            app.manual_asset_path = "a.wa".to_string();
        })
        .unwrap();
    for key in ["x", "backspace", "v", "enter"] {
        press(&mut vcx, key);
    }
    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert!(!app.show_manual_asset_form);
            assert_eq!(app.manual_asset_name, "");
            assert_eq!(app.manual_asset_path, "");
            assert_eq!(app.manual_asset_category, AudioAssetCategory::Sfx);
            assert_eq!(app.active_asset_text_field, None);
            let assets = &app.bridge().unwrap().config().assets;
            assert!(format!("{assets:?}").contains("a.wav"));
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_config_profile_form_keeps_its_drafts_on_failure(cx: &mut TestAppContext) {
    let (app, dir) = new_app(cx);
    app.update(cx, |app, _| {
        app.open_config_profile_manage_modal();
        app.config_profile_id_input = "chat".to_string();
        app.config_profile_name_input = "Chat".to_string();
        app.save_config_profile_as("no/slash", "Bad", false, false, false)
            .unwrap_err();
        assert!(app.config_profile_error.is_some());
        assert_eq!(app.config_profile_error, app.last_error);
        assert_eq!(app.config_profile_id_input, "chat");
        assert_eq!(app.config_profile_name_input, "Chat");

        app.save_config_profile_as("chat", "Chat", false, false, false)
            .unwrap();
        assert_eq!(app.config_profile_error, None);
        assert_eq!(app.last_error, None);
        assert_eq!(app.config_profile_id_input, "");
        assert_eq!(app.config_profile_name_input, "");

        app.config_profile_rename_target = Some("chat".to_string());
        app.rename_config_profile("missing", "other", None)
            .unwrap_err();
        assert_eq!(app.config_profile_rename_target.as_deref(), Some("chat"));
        app.rename_config_profile("chat", "talk", None).unwrap();
        assert_eq!(app.config_profile_rename_target, None);
        assert_eq!(app.config_profile_error, None);

        app.config_profile_rename_target = Some("talk".to_string());
        app.delete_config_profile("missing", false).unwrap_err();
        assert!(app.config_profile_error.is_some());
        app.close_config_profile_manage_modal();
        assert_eq!(app.config_profile_rename_target, None);
        assert_eq!(app.config_profile_error, None);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}
