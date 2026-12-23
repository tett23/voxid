//! Integration tests for root ADR 0211: Recorded (foley) default loop playback in GUI
//! (`I2`..`I5`, `A2`..`A3`).
#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;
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
fn adr0211_i2_i4_a2_recorded_add_registers_a_stopped_foley_loop(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("r");
    let rec_wav = dir.join("foley.wav");
    write_test_wav(&rec_wav);

    let mut base_cfg = VoxidConfig::default();
    base_cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &base_cfg).unwrap();

    let rec_entry = AudioAssetEntry {
        id: "asset-rec-1".to_string(),
        name: "Rain Ambience".to_string(),
        path: rec_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Recorded,
        is_manual: false,
    };

    let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    window
        .update(cx, |app, _, _| {
            app.add_asset_to_default_deck(&rec_entry);
            deck_support::finish_deck_adds(app);
            assert_eq!(app.last_error, None);
            app.add_asset_to_default_deck(&rec_entry);
            deck_support::finish_deck_adds(app);
            assert_eq!(app.last_error, None);

            let tracks = app.foley_loop_tracks();
            assert_eq!(tracks.len(), 2);
            assert!(app.deck_playback().foley_playing_count() == 0);
            assert!(!app.is_bgm_deck_enabled());
            assert!(app.bgm_tracks().is_empty());

            let saved =
                VoxidConfig::from_toml_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
            assert_eq!(saved.foley_loops.tracks.len(), 2);
            assert_eq!(saved.inputs.len(), 1);
            assert_eq!(saved.inputs[0].source_kind, InputSourceKind::FoleyLoops);

            // A registered foley loop starts and stops on demand.
            let first = tracks[0].0.clone();
            app.toggle_foley_loop(&first);
            assert_eq!(app.last_error, None);
            assert!(app.deck_playback().is_foley_playing(&first));
            app.toggle_foley_loop(&first);
            assert!(app.deck_playback().foley_playing_count() == 0);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0211_i3_i5_a3_existing_se_pad_and_recorded_se_add_stay_one_shot(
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
        source_kind: InputSourceKind::SeQueue,
        ..InputDevice::new("q-1", "Queue")
    });
    cfg.se_queues.push(SeQueueConfig {
        id: "q-1".to_string(),
        name: "Queue".to_string(),
        max_queue_len: 8,
    });
    let existing = SeButtonConfig {
        id: "se-existing".to_string(),
        label: "Existing Recorded Take".to_string(),
        queue_id: "q-1".to_string(),
        asset_path: existing_wav.to_string_lossy().to_string(),
        shortcut: None,
    };
    cfg.se_buttons.push(existing.clone());
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(gpui::size(gpui::px(1280.0), gpui::px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    window
        .update(cx, |app, _, _| {
            assert!(!app.is_bgm_deck_enabled());

            // Adding a Recorded asset via SE pad path stays a one-shot SeButtonConfig
            let rec_entry = AudioAssetEntry {
                id: "asset-foley-se".to_string(),
                name: "Door Knock".to_string(),
                path: new_foley_wav.to_string_lossy().to_string(),
                category: AudioAssetCategory::Recorded,
                is_manual: false,
            };
            deck_support::add_se_pad(app, &rec_entry);
            assert_eq!(app.last_error, None);

            let after_cfg = app.bridge_mut().unwrap().config();
            assert_eq!(after_cfg.se_queues.len(), 1);
            assert_eq!(after_cfg.se_buttons.len(), 2);
            assert_eq!(after_cfg.se_buttons[0], existing);
            assert_eq!(
                after_cfg.se_buttons[1].asset_path,
                new_foley_wav.to_string_lossy()
            );
            assert_eq!(after_cfg.inputs.len(), 1);
            assert!(after_cfg.foley_loops.tracks.is_empty());

            // Region density budgets stay unchanged (0 new always-visible controls, ADR 0201)
            assert_eq!(REGION_DENSITY_BUDGETS.len(), UiRegionId::ALL.len());
            let expected_limits = [
                (UiRegionId::TopBar, 11, 3, 0),
                (UiRegionId::SidebarHeader, 4, 0, 0),
                (UiRegionId::CenterToolbar, 5, 0, 0),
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
