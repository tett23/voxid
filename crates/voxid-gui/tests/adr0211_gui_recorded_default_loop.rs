//! Integration tests for root ADR 0211: Recorded (foley) default loop playback in GUI
//! (`I2`..`I5`, `A2`..`A3`).
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, AudioFileSourceConfig, InputDevice, InputSourceKind, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, GroupId};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;
use voxid_gui::node_editor::DraggedAsset;
use voxid_gui::ui::ia::{REGION_DENSITY_BUDGETS, UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx211-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_test_wav(path: &Path) {
    let samples: [i16; 200] = [1000; 200];
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&48_000_u32.to_le_bytes());
    out.extend_from_slice(&(48_000_u32 * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(path, out).unwrap();
}

#[gpui::test]
fn adr0211_i2_i4_a2_recorded_add_and_node_drop_default_to_loop_with_ui_sync(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("r");
    let rec_wav = dir.join("foley.wav");
    write_test_wav(&rec_wav);

    let mut base_cfg = VoxidConfig::default();
    base_cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &base_cfg).unwrap();

    // Verify bridge-level add_file_audio_input_from_asset default and explicit Some(false)
    let bridge_rt_dir = dir.join("b");
    let bridge_cfg_path = dir.join("bridge-config.toml");
    save_config(&bridge_cfg_path, &base_cfg).unwrap();
    let mut bridge =
        GuiEngineBridge::startup_for_test(bridge_cfg_path.clone(), bridge_rt_dir).unwrap();
    bridge.add_group("g1", "Foley Group").unwrap();

    let rec_entry = AudioAssetEntry {
        id: "asset-rec-1".to_string(),
        name: "Rain Ambience".to_string(),
        path: rec_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Recorded,
        is_manual: false,
    };

    let bridge_rec_id = bridge
        .add_file_audio_input_from_asset(&rec_entry, Some("g1"), None)
        .unwrap();
    let bridge_oneshot_id = bridge
        .add_file_audio_input_from_asset(&rec_entry, None, Some(false))
        .unwrap();
    let bridge_saved =
        VoxidConfig::from_toml_str(&fs::read_to_string(&bridge_cfg_path).unwrap()).unwrap();
    let bridge_rec_dev = bridge_saved
        .inputs
        .iter()
        .find(|d| d.id == bridge_rec_id)
        .unwrap();
    assert_eq!(bridge_rec_dev.source_kind, InputSourceKind::LoopAudio);
    assert!(bridge_rec_dev.audio_file.as_ref().unwrap().auto_play);
    let bridge_oneshot_dev = bridge_saved
        .inputs
        .iter()
        .find(|d| d.id == bridge_oneshot_id)
        .unwrap();
    assert_eq!(
        bridge_oneshot_dev.source_kind,
        InputSourceKind::OneShotAudio
    );
    assert!(!bridge_oneshot_dev.audio_file.as_ref().unwrap().auto_play);

    // Bridge-level round-trip toggle
    bridge
        .set_file_playback_loop_enabled(&bridge_rec_id, false)
        .unwrap();
    let after_off =
        VoxidConfig::from_toml_str(&fs::read_to_string(&bridge_cfg_path).unwrap()).unwrap();
    let rec_off = after_off
        .inputs
        .iter()
        .find(|d| d.id == bridge_rec_id)
        .unwrap();
    assert_eq!(rec_off.source_kind, InputSourceKind::OneShotAudio);
    assert!(!rec_off.audio_file.as_ref().unwrap().auto_play);

    bridge
        .set_file_playback_loop_enabled(&bridge_rec_id, true)
        .unwrap();
    let after_on =
        VoxidConfig::from_toml_str(&fs::read_to_string(&bridge_cfg_path).unwrap()).unwrap();
    let rec_on = after_on
        .inputs
        .iter()
        .find(|d| d.id == bridge_rec_id)
        .unwrap();
    assert_eq!(rec_on.source_kind, InputSourceKind::LoopAudio);
    assert!(rec_on.audio_file.as_ref().unwrap().auto_play);
    drop(bridge);

    // Verify GUI-level add_asset_to_input (unassigned + group), drop_asset_on_node_editor,
    // file_loop_playing sync, BGM deck enablement, and toggle_file_loop_mode round-trip
    let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    window
        .update(cx, |app, _, _| {
            app.bridge_mut()
                .unwrap()
                .add_group("g1", "Foley Group")
                .unwrap();

            // 1. add_asset_to_input (unassigned)
            app.add_asset_to_input(&rec_entry, None);
            assert_eq!(app.last_error, None);
            let unassigned_id = app
                .bridge_mut()
                .unwrap()
                .config()
                .inputs
                .last()
                .unwrap()
                .id
                .clone();
            assert_eq!(app.file_loop_playing.get(&unassigned_id), Some(&true));
            assert!(!app.is_bgm_deck_enabled());
            assert!(!app.bgm_tracks().iter().any(|(id, _)| id == &unassigned_id));
            assert!(
                app.foley_loop_tracks()
                    .iter()
                    .any(|(id, _, enabled)| id == &unassigned_id && *enabled)
            );
            assert!(
                !app.oneshot_inputs()
                    .iter()
                    .any(|(id, _, _)| id == &unassigned_id)
            );

            // 2. add_asset_to_input (group g1)
            app.add_asset_to_input(&rec_entry, Some(GroupId(0)));
            assert_eq!(app.last_error, None);
            let grouped_id = app
                .bridge_mut()
                .unwrap()
                .config()
                .inputs
                .last()
                .unwrap()
                .id
                .clone();
            assert_eq!(app.file_loop_playing.get(&grouped_id), Some(&true));

            // 3. drop_asset_on_node_editor
            let dragged = DraggedAsset {
                asset_id: rec_entry.id.clone(),
                name: rec_entry.name.clone(),
                path: rec_entry.path.clone(),
                category: AudioAssetCategory::Recorded,
            };
            app.drop_asset_on_node_editor(&dragged, NodePosition { x: 240.0, y: 160.0 });
            assert_eq!(app.last_error, None);
            let dropped_id = app
                .bridge_mut()
                .unwrap()
                .config()
                .inputs
                .last()
                .unwrap()
                .id
                .clone();
            assert_eq!(app.file_loop_playing.get(&dropped_id), Some(&true));

            // Confirm config.toml persisted all three as LoopAudio with auto_play = true
            let saved =
                VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
            for id in [&unassigned_id, &grouped_id, &dropped_id] {
                let dev = saved.inputs.iter().find(|d| &d.id == id).unwrap();
                assert_eq!(dev.source_kind, InputSourceKind::LoopAudio);
                assert!(dev.audio_file.as_ref().unwrap().auto_play);
            }
            let grp = saved.groups.iter().find(|g| g.id == "g1").unwrap();
            assert!(grp.member_ids.contains(&grouped_id));

            // 4. toggle_file_loop_mode round-trip on the unassigned Recorded input
            let cid_pos = saved
                .inputs
                .iter()
                .position(|d| d.id == unassigned_id)
                .unwrap();
            let cid = ChannelId(cid_pos as u32);

            app.toggle_file_loop_mode(cid, false);
            assert_eq!(app.last_error, None);
            assert_eq!(app.file_loop_playing.get(&unassigned_id), Some(&false));
            assert!(
                app.oneshot_inputs()
                    .iter()
                    .any(|(id, _, _)| id == &unassigned_id)
            );
            let saved_off =
                VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
            let dev_off = saved_off
                .inputs
                .iter()
                .find(|d| d.id == unassigned_id)
                .unwrap();
            assert_eq!(dev_off.source_kind, InputSourceKind::OneShotAudio);
            assert!(!dev_off.audio_file.as_ref().unwrap().auto_play);

            app.toggle_file_loop_mode(cid, true);
            assert_eq!(app.last_error, None);
            assert_eq!(app.file_loop_playing.get(&unassigned_id), Some(&true));
            assert!(!app.is_bgm_deck_enabled());
            assert!(
                app.foley_loop_tracks()
                    .iter()
                    .any(|(id, _, enabled)| id == &unassigned_id && *enabled)
            );
            assert!(
                !app.oneshot_inputs()
                    .iter()
                    .any(|(id, _, _)| id == &unassigned_id)
            );
            let saved_on =
                VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
            let dev_on = saved_on
                .inputs
                .iter()
                .find(|d| d.id == unassigned_id)
                .unwrap();
            assert_eq!(dev_on.source_kind, InputSourceKind::LoopAudio);
            assert!(dev_on.audio_file.as_ref().unwrap().auto_play);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0211_i3_i5_a3_existing_oneshot_config_and_se_pad_remain_unchanged(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("r");
    let existing_wav = dir.join("existing_take.wav");
    let new_foley_wav = dir.join("new_foley.wav");
    write_test_wav(&existing_wav);
    write_test_wav(&new_foley_wav);

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        source_kind: InputSourceKind::OneShotAudio,
        audio_file: Some(AudioFileSourceConfig {
            path: existing_wav.to_string_lossy().to_string(),
            auto_play: false,
            role: voxid::config::LoopAudioRole::Bgm,
        }),
        ..InputDevice::new("in-existing-oneshot", "Existing Recorded Take")
    });
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    window
        .update(cx, |app, _, _| {
            // Existing OneShotAudio input must not be migrated to LoopAudio
            let existing = app
                .bridge_mut()
                .unwrap()
                .config()
                .inputs
                .iter()
                .find(|d| d.id == "in-existing-oneshot")
                .unwrap();
            assert_eq!(existing.source_kind, InputSourceKind::OneShotAudio);
            assert!(!existing.audio_file.as_ref().unwrap().auto_play);
            assert!(
                app.oneshot_inputs()
                    .iter()
                    .any(|(id, _, _)| id == "in-existing-oneshot")
            );
            assert!(!app.is_bgm_deck_enabled());

            // Adding a Recorded asset via SE pad path stays a one-shot SeButtonConfig
            let rec_entry = AudioAssetEntry {
                id: "asset-foley-se".to_string(),
                name: "Door Knock".to_string(),
                path: new_foley_wav.to_string_lossy().to_string(),
                category: AudioAssetCategory::Recorded,
                is_manual: false,
            };
            app.add_asset_as_se_button(&rec_entry);
            assert_eq!(app.last_error, None);

            let after_cfg = app.bridge_mut().unwrap().config();
            assert_eq!(after_cfg.se_queues.len(), 1);
            assert_eq!(after_cfg.se_buttons.len(), 1);
            assert_eq!(
                after_cfg.se_buttons[0].asset_path,
                new_foley_wav.to_string_lossy()
            );
            let q_id = &after_cfg.se_queues[0].id;
            assert!(
                after_cfg
                    .inputs
                    .iter()
                    .any(|d| d.source_kind == InputSourceKind::SeQueue && d.id == *q_id)
            );
            let existing_after = after_cfg
                .inputs
                .iter()
                .find(|d| d.id == "in-existing-oneshot")
                .unwrap();
            assert_eq!(existing_after.source_kind, InputSourceKind::OneShotAudio);
            assert!(!existing_after.audio_file.as_ref().unwrap().auto_play);

            // Region density budgets stay unchanged (0 new always-visible controls, ADR 0201)
            assert_eq!(REGION_DENSITY_BUDGETS.len(), UiRegionId::ALL.len());
            let expected_limits = [
                (UiRegionId::TopBar, 11, 3, 0),
                (UiRegionId::SidebarHeader, 4, 0, 0),
                (UiRegionId::CenterToolbar, 4, 0, 0),
                (UiRegionId::WaveformToolbar, 8, 0, 0),
                (UiRegionId::NodeEditorToolbar, 8, 0, 3),
                (UiRegionId::BgmDeckHeader, 5, 0, 0),
                (UiRegionId::SeQueuesHeader, 2, 0, 0),
                (UiRegionId::ModalPrimaryActions, 3, 1, 0),
            ];
            for (region, max_base, max_abnormal, max_sel) in expected_limits {
                let budget = region_density_budget(region);
                assert_eq!(budget.max_always_visible_controls, max_base);
                assert_eq!(budget.max_abnormal_bonus, max_abnormal);
                assert_eq!(budget.max_selection_bonus, max_sel);
            }
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
