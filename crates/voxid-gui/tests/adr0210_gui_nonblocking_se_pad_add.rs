//! GUI integration tests for root ADR 0210: non-blocking background SE pad add,
//! loading tracker continuity, duplicate click dedup, FIFO ordering, Undo sync,
//! 0-frame rejection, and `SeQueuesHeader` density budget.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{VisualTestContext, size};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, AudioFileSourceConfig, InputDevice, InputSourceKind, OutputDevice,
    SeQueueConfig, VoxidConfig,
};
use voxid::fs::save_config;
use voxid::recording::write_wav_header_bytes;
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::ia::{UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0210-gui-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_wav(path: &Path, frames: &[[f32; 2]]) {
    let data_bytes = (frames.len() * 8) as u32;
    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(&write_wav_header_bytes(data_bytes));
    for frame in frames {
        bytes.extend_from_slice(&frame[0].to_le_bytes());
        bytes.extend_from_slice(&frame[1].to_le_bytes());
    }
    fs::write(path, bytes).unwrap();
}

fn asset_entry(id: &str, name: &str, path: &Path) -> AudioAssetEntry {
    AudioAssetEntry {
        id: id.to_string(),
        name: name.to_string(),
        path: path.display().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: true,
    }
}

fn base_config(oneshot_path: &Path) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut q_a = InputDevice::new("q-a", "Queue A");
    q_a.source_kind = InputSourceKind::SeQueue;
    let mut q_b = InputDevice::new("q-b", "Queue B");
    q_b.source_kind = InputSourceKind::SeQueue;
    let mut oneshot = InputDevice::new("os-1", "OneShot 1");
    oneshot.source_kind = InputSourceKind::OneShotAudio;
    oneshot.audio_file = Some(AudioFileSourceConfig {
        path: oneshot_path.display().to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    cfg.inputs = vec![q_a, q_b, oneshot];
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.se_queues = vec![
        SeQueueConfig {
            id: "q-a".to_string(),
            name: "Queue A".to_string(),
            max_queue_len: 8,
        },
        SeQueueConfig {
            id: "q-b".to_string(),
            name: "Queue B".to_string(),
            max_queue_len: 8,
        },
    ];
    cfg
}

fn wait_for_se_add_done(vcx: &mut VisualTestContext, window: gpui::WindowHandle<VoxidApp>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = window
            .update(vcx, |app, _, _cx| {
                let _ = app.tick_loading();
                !app.is_se_add_in_progress()
            })
            .unwrap();
        if done {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for async SE pad add completion"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn adr0210_i5_a4_async_se_pad_add_nonblocking_and_zero_frame_error(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("async-add");
    let wav_a = dir.join("a.wav");
    let wav_b = dir.join("b.wav");
    let wav_os = dir.join("os.wav");
    let wav_zero = dir.join("zero.wav");
    write_wav(&wav_a, &[[0.2, 0.2]; 256]);
    write_wav(&wav_b, &[[0.3, 0.3]; 256]);
    write_wav(&wav_os, &[[0.4, 0.4]; 256]);
    write_wav(&wav_zero, &[]);

    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &base_config(&wav_os)).unwrap();

    let window = cx.open_window(size(px_1280(), px_800()), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("run"))
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1. start_add_asset_as_se_button
    let entry_a = asset_entry("asset-a", "Alpha", &wav_a);
    window
        .update(&mut vcx, |app, _, _cx| {
            app.se_panel_collapsed = true;
            app.start_add_asset_as_se_button(&entry_a);
            assert!(app.is_se_add_in_progress());
            assert!(app.state.loading_tracker.active_count() >= 1);
        })
        .unwrap();
    wait_for_se_add_done(&mut vcx, window);
    window
        .update(&mut vcx, |app, _, _cx| {
            assert!(!app.se_panel_collapsed);
            assert_eq!(app.desired_config.se_buttons.len(), 1);
            assert!(app.last_error.is_none());
            let btn_id = app.desired_config.se_buttons[0].id.clone();
            assert!(app.trigger_se_button(&btn_id));
            assert!(app.undo_config());
            assert!(app.desired_config.se_buttons.is_empty());
        })
        .unwrap();

    // 2. start_add_asset_as_se_button_in_queue
    let entry_b = asset_entry("asset-b", "Bravo", &wav_b);
    window
        .update(&mut vcx, |app, _, _cx| {
            app.start_add_asset_as_se_button_in_queue(&entry_b, Some("q-b".to_string()));
            assert!(app.is_se_add_in_progress());
            assert!(app.state.loading_tracker.active_count() >= 1);
        })
        .unwrap();
    wait_for_se_add_done(&mut vcx, window);
    window
        .update(&mut vcx, |app, _, _cx| {
            assert_eq!(app.desired_config.se_buttons.len(), 1);
            assert_eq!(app.desired_config.se_buttons[0].queue_id, "q-b");
            assert!(app.last_error.is_none());
        })
        .unwrap();

    // 3. start_add_oneshot_input_as_se_button
    window
        .update(&mut vcx, |app, _, _cx| {
            app.start_add_oneshot_input_as_se_button("os-1");
            assert!(app.is_se_add_in_progress());
            assert!(app.state.loading_tracker.active_count() >= 1);
        })
        .unwrap();
    wait_for_se_add_done(&mut vcx, window);
    window
        .update(&mut vcx, |app, _, _cx| {
            assert_eq!(app.desired_config.se_buttons.len(), 2);
            assert!(app.last_error.is_none());
        })
        .unwrap();

    // 4. 0-frame WAV rejection leaves config and undo stack untouched and sets last_error
    let zero_entry = asset_entry("asset-zero", "Zero", &wav_zero);
    let (buttons_before, undo_before) = window
        .update(&mut vcx, |app, _, _cx| {
            (app.desired_config.se_buttons.clone(), app.undo_stack.len())
        })
        .unwrap();
    window
        .update(&mut vcx, |app, _, _cx| {
            app.start_add_asset_as_se_button(&zero_entry);
            assert!(app.is_se_add_in_progress());
        })
        .unwrap();
    wait_for_se_add_done(&mut vcx, window);
    window
        .update(&mut vcx, |app, _, _cx| {
            assert!(
                app.last_error
                    .as_deref()
                    .is_some_and(|e| e.to_ascii_lowercase().contains("0 frames")),
                "expected 0 frames error, got {:?}",
                app.last_error
            );
            assert_eq!(app.desired_config.se_buttons, buttons_before);
            assert_eq!(app.undo_stack.len(), undo_before);
            assert_eq!(app.state.loading_tracker.active_count(), 0);
        })
        .unwrap();
}

#[gpui::test]
fn adr0210_i5_a5_duplicate_click_dedup_fifo_order_and_header_budget(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("dedup-fifo");
    let wav_same = dir.join("same.wav");
    let wav_other1 = dir.join("other1.wav");
    let wav_other2 = dir.join("other2.wav");
    let wav_os = dir.join("os.wav");
    write_wav(&wav_same, &[[0.2, 0.2]; 256]);
    write_wav(&wav_other1, &[[0.25, 0.25]; 256]);
    write_wav(&wav_other2, &[[0.3, 0.3]; 256]);
    write_wav(&wav_os, &[[0.4, 0.4]; 256]);

    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &base_config(&wav_os)).unwrap();

    let window = cx.open_window(size(px_1280(), px_800()), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("run"))
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let same_entry = asset_entry("same", "Hit", &wav_same);
    let other1 = asset_entry("other1", "Hit", &wav_other1);
    let other2 = asset_entry("other2", "Zed", &wav_other2);

    window
        .update(&mut vcx, |app, _, _cx| {
            // Duplicate rapid clicks on the same path must be deduplicated.
            app.start_add_asset_as_se_button(&same_entry);
            app.start_add_asset_as_se_button(&same_entry);
            // Distinct paths with same display name + another distinct path queue in FIFO order.
            app.start_add_asset_as_se_button(&other1);
            app.start_add_asset_as_se_button(&other2);
            assert!(app.is_se_add_in_progress());
            assert_eq!(app.state.loading_tracker.active_count(), 1);
        })
        .unwrap();
    wait_for_se_add_done(&mut vcx, window);
    window
        .update(&mut vcx, |app, _, _cx| {
            assert_eq!(app.state.loading_tracker.active_count(), 0);
            // 3 unique additions (same_entry deduplicated once).
            assert_eq!(app.desired_config.se_buttons.len(), 3);
            let ids: Vec<&str> = app
                .desired_config
                .se_buttons
                .iter()
                .map(|b| b.id.as_str())
                .collect();
            let mut sorted = ids.clone();
            sorted.sort();
            assert_eq!(
                ids, sorted,
                "se_buttons must be lexicographically normalized"
            );

            // Same display name ("Hit") gets deterministic FIFO unique IDs mapped to paths in order.
            let hit_buttons: Vec<_> = app
                .desired_config
                .se_buttons
                .iter()
                .filter(|b| b.label == "Hit")
                .collect();
            assert_eq!(hit_buttons.len(), 2);
            assert_eq!(hit_buttons[0].asset_path, wav_same.display().to_string());
            assert_eq!(hit_buttons[1].asset_path, wav_other1.display().to_string());
        })
        .unwrap();

    assert!(
        region_density_budget(UiRegionId::SeQueuesHeader).max_always_visible_controls <= 2,
        "SeQueuesHeader always-visible control budget must remain <= 2"
    );
}

fn px_1280() -> gpui::Pixels {
    gpui::px(1280.0)
}

fn px_800() -> gpui::Pixels {
    gpui::px(800.0)
}
