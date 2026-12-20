//! Integration tests for ADR 0076: input picker foley/SE queue options,
//! always-visible bottom SE deck with empty states, and one-click asset/OneShot to SE pad
//! (docs/adr/0076-input-picker-foley-se-queue-and-deck-visibility.md).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, AudioFileSourceConfig, InputDevice, InputSourceKind, OutputDevice,
    SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid::fs::{load_config, save_config};
use voxid_gui::app::{PickerKind, SeDeckContentState, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0076-gui-{label}-{}-{n}",
        std::process::id()
    ));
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
fn adr0076_i1_a1_picker_adds_foley_oneshot_and_se_queue(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i1-a1");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");

    let initial = VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        se_queues: vec![SeQueueConfig {
            id: "q-foley".to_string(),
            name: "Foley Queue".to_string(),
            max_queue_len: 16,
        }],
        ..VoxidConfig::default()
    };
    save_config(&cfg_path, &initial).unwrap();

    let window = cx.add_window(|_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    window
        .update(cx, |app, window, cx| {
            // Query matching in input picker for Foley and SE Queue
            app.active_picker = Some(PickerKind::InputSource);
            app.picker_search_query = "Foley".to_string();
            let labels = app.input_picker_visible_labels();
            assert!(
                labels.iter().any(|l| l.contains("Foley / One-Shot Audio")),
                "Foley query should match OneShotAudio option: {labels:?}"
            );
            assert!(
                labels.iter().any(|l| l.contains("SE Queue (SFX / Foley)")),
                "Foley query should match SE Queue option: {labels:?}"
            );

            // Connect existing unlinked queue `q-foley`
            let bridge = app.bridge_mut().expect("bridge");
            assert_eq!(bridge.unlinked_se_queues().len(), 1);
            let linked_id = bridge
                .add_se_queue_input(Some("q-foley"), Some("Foley Queue"))
                .expect("linking unlinked SE queue should succeed");
            assert_eq!(linked_id, "q-foley");
            assert!(bridge.unlinked_se_queues().is_empty());

            // Create brand-new SE queue
            let new_id = bridge
                .add_se_queue_input(None, None)
                .expect("creating new SE queue should succeed");
            assert_eq!(new_id, "se-queue-2");

            // Add OneShotAudio input via picker helper
            app.add_picked_file_input(
                "Foley One-Shot",
                InputSourceKind::OneShotAudio,
                "assets/sfx.wav",
                false,
            );
            assert!(app.last_error.is_none());

            let _ = (window, cx);
        })
        .unwrap();

    let persisted = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(persisted.se_queues.len(), 2);
    assert!(
        persisted
            .inputs
            .iter()
            .any(|d| d.id == "q-foley" && d.source_kind == InputSourceKind::SeQueue)
    );
    assert!(
        persisted
            .inputs
            .iter()
            .any(|d| d.id == "se-queue-2" && d.source_kind == InputSourceKind::SeQueue)
    );
    assert!(
        persisted
            .inputs
            .iter()
            .any(|d| d.source_kind == InputSourceKind::OneShotAudio)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0076_i2_a2_bottom_se_deck_visibility_and_empty_states(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i2-a2");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");

    // Empty config: no queues, no buttons
    let empty_cfg = VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        ..VoxidConfig::default()
    };
    save_config(&cfg_path, &empty_cfg).unwrap();

    let window = cx.add_window(|_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    cx.run_until_parked();

    window
        .update(cx, |app, _, _| {
            assert_eq!(app.se_deck_empty_state(), SeDeckContentState::NoQueues);
            assert!(app.se_queue_statuses().is_empty());
            assert!(app.oneshot_inputs().is_empty());
        })
        .unwrap();

    // Add OneShotAudio input while still having 0 SE queues and 0 SE buttons
    window
        .update(cx, |app, _, _| {
            app.add_picked_file_input(
                "Foley Mic",
                InputSourceKind::OneShotAudio,
                "assets/foley.wav",
                false,
            );
            assert_eq!(app.se_deck_empty_state(), SeDeckContentState::NoQueues);
            assert_eq!(app.oneshot_inputs().len(), 1);
        })
        .unwrap();
    cx.run_until_parked();

    // Add an SE queue -> NoSeButtons state
    window
        .update(cx, |app, _, _| {
            app.add_se_queue_from_deck();
            assert_eq!(app.se_deck_empty_state(), SeDeckContentState::NoSeButtons);
            assert_eq!(app.se_queue_statuses().len(), 1);
        })
        .unwrap();
    cx.run_until_parked();

    // Add a button and filter with non-matching search query -> NoFilterMatches state
    window
        .update(cx, |app, _, _| {
            let bridge = app.bridge_mut().unwrap();
            let mut next = bridge.config().clone();
            next.se_buttons.push(SeButtonConfig {
                id: "pad-1".to_string(),
                label: "Applause".to_string(),
                queue_id: next.se_queues[0].id.clone(),
                asset_path: "applause.wav".to_string(),
                shortcut: None,
            });
            bridge.apply_structural_config_for_test(next).unwrap();
            assert_eq!(
                app.se_deck_empty_state(),
                SeDeckContentState::ButtonsVisible
            );

            app.se_search_query = "zzzz-nonexistent".to_string();
            assert_eq!(
                app.se_deck_empty_state(),
                SeDeckContentState::NoFilterMatches
            );
        })
        .unwrap();
    cx.run_until_parked();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0076_i3_a3_one_click_foley_asset_to_se_pad_and_immediate_trigger(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i3-a3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let rec_wav = dir.join("foley_rec.wav");
    let sfx_wav = dir.join("sfx_hit.wav");
    let missing_wav = dir.join("missing.wav");
    write_test_wav(&rec_wav);
    write_test_wav(&sfx_wav);

    let mut oneshot = InputDevice::new("in-foley", "Foley OneShot");
    oneshot.source_kind = InputSourceKind::OneShotAudio;
    oneshot.audio_file = Some(AudioFileSourceConfig {
        path: sfx_wav.to_string_lossy().to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });

    let cfg = VoxidConfig {
        inputs: vec![oneshot],
        outputs: vec![OutputDevice::new("main", "Main")],
        ..VoxidConfig::default()
    };
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    let rec_entry = AudioAssetEntry {
        id: "rec-1".to_string(),
        name: "Footstep".to_string(),
        path: rec_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Recorded,
        is_manual: false,
    };
    let sfx_entry = AudioAssetEntry {
        id: "sfx-1".to_string(),
        name: "Hit".to_string(),
        path: sfx_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    };
    let bad_entry = AudioAssetEntry {
        id: "bad-1".to_string(),
        name: "Missing".to_string(),
        path: missing_wav.to_string_lossy().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: false,
    };

    window
        .update(cx, |app, _, _| {
            // 1. Register Recorded foley WAV when se_queues is empty -> auto-creates queue + input + pad
            app.add_asset_as_se_button(&rec_entry);
            assert!(
                app.last_error.is_none(),
                "unexpected error: {:?}",
                app.last_error
            );

            let (btn1_id, q_count, btn_count) = {
                let cfg = app.bridge_mut().unwrap().config();
                (
                    cfg.se_buttons[0].id.clone(),
                    cfg.se_queues.len(),
                    cfg.se_buttons.len(),
                )
            };
            assert_eq!(q_count, 1);
            assert_eq!(btn_count, 1);
            assert!(
                app.trigger_se_button(&btn1_id),
                "newly registered pad should trigger immediately"
            );

            // 2. Register same SFX asset twice -> distinct unique IDs, both exist
            app.add_asset_as_se_button(&sfx_entry);
            app.add_asset_as_se_button(&sfx_entry);
            assert!(app.last_error.is_none());
            {
                let cfg = app.bridge_mut().unwrap().config();
                assert_eq!(cfg.se_buttons.len(), 3);
                assert_ne!(cfg.se_buttons[1].id, cfg.se_buttons[2].id);
            }

            // 3. Register from OneShotAudio input
            app.add_oneshot_input_as_se_button("in-foley");
            assert!(app.last_error.is_none());
            {
                let cfg = app.bridge_mut().unwrap().config();
                assert_eq!(cfg.se_buttons.len(), 4);
            }

            // 4. Invalid/missing WAV -> error set, config unchanged
            app.add_asset_as_se_button(&bad_entry);
            assert!(app.last_error.is_some());
            {
                let cfg = app.bridge_mut().unwrap().config();
                assert_eq!(cfg.se_queues.len(), 1);
                assert_eq!(cfg.se_buttons.len(), 4);
            }
        })
        .unwrap();

    let persisted = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(persisted.se_queues.len(), 1);
    assert_eq!(persisted.se_buttons.len(), 4);
    let _ = fs::remove_dir_all(&dir);
}
