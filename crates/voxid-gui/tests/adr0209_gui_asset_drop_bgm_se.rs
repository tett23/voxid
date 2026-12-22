//! GUI integration tests for root ADR 0209: asset drag-and-drop to BGM deck and SE queues,
//! `auto_play = false` persistence, queue pill propagation stop, fallback, Undo/projection sync,
//! invalid/0-frame rejection, and header density / `.hover(` constraints.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext, point, px, size};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, InputDevice, InputSourceKind, OutputDevice, SeQueueConfig, VoxidConfig,
};
use voxid::fs::{load_config, save_config};
use voxid::recording::write_wav_header_bytes;
use voxid_gui::app::{SidebarTab, VoxidApp};
use voxid_gui::ui::ia::{UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0209-{label}-{}-{n}", std::process::id()));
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

fn asset_entry(id: &str, name: &str, path: &Path, category: AudioAssetCategory) -> AudioAssetEntry {
    AudioAssetEntry {
        id: id.to_string(),
        name: name.to_string(),
        path: path.to_string_lossy().to_string(),
        category,
        is_manual: true,
    }
}

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

fn two_queue_config(q_a_enabled: bool, q_b_enabled: bool) -> VoxidConfig {
    let mut cfg = base_config();
    let mut q_a = InputDevice::new("q-a", "Queue A");
    q_a.source_kind = InputSourceKind::SeQueue;
    q_a.enabled = q_a_enabled;
    let mut q_b = InputDevice::new("q-b", "Queue B");
    q_b.source_kind = InputSourceKind::SeQueue;
    q_b.enabled = q_b_enabled;
    cfg.inputs = vec![q_a, q_b];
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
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
            std::time::Instant::now() < deadline,
            "timed out waiting for async SE pad add completion"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn drag_selector_to_selector(
    vcx: &mut VisualTestContext,
    src_selector: &'static str,
    dst_selector: &'static str,
) {
    let src_bounds = vcx
        .debug_bounds(src_selector)
        .unwrap_or_else(|| panic!("expected source selector `{src_selector}`"));
    let dst_bounds = vcx
        .debug_bounds(dst_selector)
        .unwrap_or_else(|| panic!("expected destination selector `{dst_selector}`"));
    // Start on the left label region of the asset row so child action buttons do not intercept.
    let start_pt = point(
        src_bounds.origin.x + px(12.0),
        src_bounds.origin.y + px(10.0),
    );
    let drag_pt = start_pt + point(px(10.0), px(10.0));
    let end_pt = dst_bounds.center();

    vcx.simulate_mouse_move(start_pt, None, Modifiers::none());
    vcx.simulate_mouse_down(start_pt, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(drag_pt, Some(MouseButton::Left), Modifiers::none());
    vcx.simulate_mouse_move(end_pt, Some(MouseButton::Left), Modifiers::none());
    vcx.simulate_mouse_up(end_pt, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0209_i1_i5_a1_a3_drag_drop_asset_to_bgm_deck_adds_track_without_autoplay_and_supports_undo(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("bgm");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let bgm_wav = dir.join("bgm.wav");
    let sfx_wav = dir.join("sfx.wav");
    let rec_wav = dir.join("rec.wav");
    write_test_wav(&bgm_wav);
    write_test_wav(&sfx_wav);
    write_test_wav(&rec_wav);

    save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![
                asset_entry("a-bgm", "Track BGM", &bgm_wav, AudioAssetCategory::Bgm),
                asset_entry("a-sfx", "Chime SFX", &sfx_wav, AudioAssetCategory::Sfx),
                asset_entry("a-rec", "Rain Rec", &rec_wav, AudioAssetCategory::Recorded),
            ];
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. Drop first track (Bgm) onto empty BGM deck card.
    drag_selector_to_selector(&mut vcx, "asset-row-a-bgm", "bgm-deck-card");

    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert_eq!(app.desired_config.inputs.len(), 1);
            assert_eq!(
                app.desired_config.inputs[0].source_kind,
                InputSourceKind::BgmDeck
            );
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 1);
            let dev = &app.desired_config.bgm_deck.tracks[0];
            assert_eq!(app.deck().selected_bgm_track(), Some(dev.id.as_str()));
            assert!(
                !app.deck_playback().is_bgm_playing(),
                "drop into empty deck must not auto-play"
            );
            assert_eq!(app.undo_stack.len(), 1);

            let disk = load_config(&cfg_path).unwrap().unwrap();
            assert_eq!(disk.bgm_deck.tracks.len(), 1);
        })
        .unwrap();

    // 2. Undo first track from empty state: selection resets to None, orphan key removed, pending_save set.
    window
        .update(&mut vcx, |app, _, cx| {
            assert!(app.undo_config());
            assert!(app.desired_config.inputs.is_empty());
            assert_eq!(app.deck().selected_bgm_track(), None);
            assert!(app.bridge().unwrap().pending_save());
            app.flush_pending_save().unwrap();
            assert!(!app.bridge().unwrap().pending_save());
            let disk = load_config(&cfg_path).unwrap().unwrap();
            assert!(disk.inputs.is_empty());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 3. Drop Bgm (1st), Sfx (2nd), and Recorded (3rd) onto BGM deck card.
    drag_selector_to_selector(&mut vcx, "asset-row-a-bgm", "bgm-deck-card");
    let track1_id = window
        .read_with(&vcx, |app, _| {
            app.desired_config.bgm_deck.tracks[0].id.clone()
        })
        .unwrap();

    // Verify existing track stays stopped when adding a second (Sfx) track.
    drag_selector_to_selector(&mut vcx, "asset-row-a-sfx", "bgm-deck-card");
    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 2);
            let dev = &app.desired_config.bgm_deck.tracks[1];
            assert_eq!(app.deck().selected_bgm_track(), Some(dev.id.as_str()));
            assert!(!app.deck_playback().is_bgm_playing());
        })
        .unwrap();

    // Verify Undo with active_track_id == None falls back to the first track.
    window
        .update(&mut vcx, |app, _, cx| {
            assert_eq!(app.desired_config.bgm_deck.active_track_id, None);
            assert!(app.undo_config());
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 1);
            assert_eq!(app.deck().selected_bgm_track(), Some(track1_id.as_str()));
            assert!(app.has_pending_save());
            app.flush_pending_save().unwrap();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Re-add the second (Sfx) track before starting playback on track1.
    drag_selector_to_selector(&mut vcx, "asset-row-a-sfx", "bgm-deck-card");
    let track2_id = window
        .read_with(&vcx, |app, _| {
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 2);
            app.desired_config.bgm_deck.tracks[1].id.clone()
        })
        .unwrap();

    // Verify existing file path is not replaced when adding a third (Recorded) track while playing.
    window
        .update(&mut vcx, |app, _, cx| {
            app.deck_mut_for_test().select_bgm_track(track1_id.clone());
            app.bgm_play();
            assert_eq!(app.last_error, None);
            assert!(app.deck_playback().is_bgm_playing());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    drag_selector_to_selector(&mut vcx, "asset-row-a-rec", "bgm-deck-card");
    let track3_id = window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 3);
            assert_eq!(
                app.desired_config.bgm_deck.tracks[0].path,
                bgm_wav.to_string_lossy(),
                "existing track must not be overwritten"
            );
            let dev = &app.desired_config.bgm_deck.tracks[2];
            assert_eq!(app.deck().selected_bgm_track(), Some(dev.id.as_str()));
            assert!(
                app.deck_playback().is_bgm_playing(),
                "dropping another track while playing must not stop playback"
            );
            assert_eq!(
                app.desired_config.bgm_deck.active_track_id.as_deref(),
                Some(track1_id.as_str()),
                "dropping another track must not invoke bgm_switch_track"
            );
            dev.id.clone()
        })
        .unwrap();

    // 4. Undo 3rd track: active_track_id is track1_id (valid), so selection falls back to track1_id,
    //    orphan key track3_id is removed, pending_save is true, and bgm_play succeeds.
    window
        .update(&mut vcx, |app, _, cx| {
            assert!(app.undo_config());
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 2);
            assert_eq!(app.deck().selected_bgm_track(), Some(track1_id.as_str()));
            assert!(app.bridge().unwrap().pending_save());
            app.bgm_play();
            assert_eq!(app.last_error, None);
            app.flush_pending_save().unwrap();
            let disk = load_config(&cfg_path).unwrap().unwrap();
            assert_eq!(disk.bgm_deck.tracks.len(), 2);
            assert!(disk.bgm_deck.tracks.iter().any(|d| d.id == track2_id));
            assert!(!disk.bgm_deck.tracks.iter().any(|d| d.id == track3_id));
            cx.notify();
        })
        .unwrap();

    // 5. Undo 2nd track when active_track_id is cleared: falls back to first track (track1_id).
    window
        .update(&mut vcx, |app, _, _| {
            assert!(app.undo_config());
            assert_eq!(app.desired_config.bgm_deck.tracks.len(), 1);
            assert_eq!(app.deck().selected_bgm_track(), Some(track1_id.as_str()));
            app.bgm_play();
            assert_eq!(app.last_error, None);
            assert!(app.has_pending_save());
            app.flush_pending_save().unwrap();
            let disk = load_config(&cfg_path).unwrap().unwrap();
            assert_eq!(disk.bgm_deck.tracks.len(), 1);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0209_i2_a2_drag_drop_asset_to_se_queue_pill_targets_queue_without_double_drop(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("sepill");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let sfx_wav = dir.join("ding.wav");
    write_test_wav(&sfx_wav);

    save_config(&cfg_path, &two_queue_config(true, true)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_selected_queue_id = Some("q-a".to_string()));
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![asset_entry(
                "se-ding",
                "Ding",
                &sfx_wav,
                AudioAssetCategory::Sfx,
            )];
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    drag_selector_to_selector(&mut vcx, "asset-row-se-ding", "se-queue-pill-q-b");
    wait_for_se_add_done(&mut vcx, window);

    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert_eq!(
                app.desired_config.se_buttons.len(),
                1,
                "dropping on queue pill must not double-drop onto parent card"
            );
            assert_eq!(app.desired_config.se_buttons[0].queue_id, "q-b");
            assert!(!app.layout().se_panel_collapsed());
            assert_eq!(app.undo_stack.len(), 1);
            let q_b_status = app
                .se_queue_statuses()
                .into_iter()
                .find(|s| s.queue_id == "q-b")
                .expect("q-b status present");
            assert_eq!(q_b_status.active, 0, "drop must not auto-trigger SE");
            assert_eq!(q_b_status.queued, 0, "drop must not auto-trigger SE");
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0209_i3_i5_a2_a3_drag_drop_asset_to_se_card_expands_falls_back_and_supports_undo(
    cx: &mut gpui::TestAppContext,
) {
    // Case A: empty queues + collapsed SE panel.
    let dir = temp_dir("secard-empty");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let sfx_wav = dir.join("pop.wav");
    write_test_wav(&sfx_wav);

    save_config(&cfg_path, &base_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_panel_collapsed = true);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![asset_entry(
                "se-pop",
                "Pop",
                &sfx_wav,
                AudioAssetCategory::Sfx,
            )];
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    drag_selector_to_selector(&mut vcx, "asset-row-se-pop", "se-queues-card");
    wait_for_se_add_done(&mut vcx, window);

    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert!(
                !app.layout().se_panel_collapsed(),
                "drop must expand collapsed SE card"
            );
            assert_eq!(app.desired_config.se_buttons.len(), 1);
            assert_eq!(app.desired_config.se_queues.len(), 1);
            assert_eq!(
                app.desired_config.se_buttons[0].queue_id,
                app.desired_config.se_queues[0].id
            );
            assert!(
                app.se_queue_statuses()
                    .iter()
                    .all(|s| s.active == 0 && s.queued == 0),
                "drop onto empty SE card must not auto-trigger playback"
            );
            let disk = load_config(&cfg_path).unwrap().unwrap();
            assert_eq!(disk.se_buttons.len(), 1);
            assert_eq!(app.undo_stack.len(), 1);

            assert!(app.undo_config());
            assert!(app.desired_config.se_buttons.is_empty());
            assert!(app.desired_config.se_queues.is_empty());
            assert!(app.bridge().unwrap().pending_save());
            app.flush_pending_save().unwrap();
            let disk_after = load_config(&cfg_path).unwrap().unwrap();
            assert!(disk_after.se_buttons.is_empty());
            assert!(disk_after.se_queues.is_empty());
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    // Case B: all queues disabled; drop onto disabled pill bubbles to parent card and falls back.
    let dir2 = temp_dir("secard-disabled");
    let cfg_path2 = dir2.join("config.toml");
    let rt_dir2 = dir2.join("run");
    let sfx_wav2 = dir2.join("hit.wav");
    write_test_wav(&sfx_wav2);

    save_config(&cfg_path2, &two_queue_config(false, false)).unwrap();

    let window2 = cx.open_window(size(px(1360.0), px(1100.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path2.clone(), rt_dir2.clone())
    });
    let mut vcx2 = VisualTestContext::from_window(window2.into(), cx);
    vcx2.run_until_parked();

    window2
        .update(&mut vcx2, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_selected_queue_id = Some("q-a".to_string()));
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![asset_entry(
                "se-hit",
                "Hit",
                &sfx_wav2,
                AudioAssetCategory::Sfx,
            )];
            cx.notify();
        })
        .unwrap();
    vcx2.run_until_parked();

    drag_selector_to_selector(&mut vcx2, "asset-row-se-hit", "se-queue-pill-q-a");
    wait_for_se_add_done(&mut vcx2, window2);

    window2
        .update(&mut vcx2, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert_eq!(app.desired_config.se_buttons.len(), 1);
            let target_qid = &app.desired_config.se_buttons[0].queue_id;
            assert!(
                app.desired_config.is_se_queue_input_enabled(target_qid),
                "disabled-pill drop must fall back to an enabled queue"
            );
            assert!(app.undo_stack.len() == 1);
            assert!(app.undo_config());
            assert!(app.desired_config.se_buttons.is_empty());
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir2);

    // Case C: enabled selected queue is preferred when dropping onto se-queues-card.
    let dir3 = temp_dir("secard-pref");
    let cfg_path3 = dir3.join("config.toml");
    let rt_dir3 = dir3.join("run");
    let sfx_wav3 = dir3.join("bell.wav");
    write_test_wav(&sfx_wav3);

    save_config(&cfg_path3, &two_queue_config(true, true)).unwrap();

    let window3 = cx.open_window(size(px(1360.0), px(1100.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path3.clone(), rt_dir3.clone())
    });
    let mut vcx3 = VisualTestContext::from_window(window3.into(), cx);
    vcx3.run_until_parked();

    window3
        .update(&mut vcx3, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_selected_queue_id = Some("q-b".to_string()));
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_panel_collapsed = true);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![asset_entry(
                "se-bell",
                "Bell",
                &sfx_wav3,
                AudioAssetCategory::Sfx,
            )];
            cx.notify();
        })
        .unwrap();
    vcx3.run_until_parked();

    drag_selector_to_selector(&mut vcx3, "asset-row-se-bell", "se-queues-card");
    wait_for_se_add_done(&mut vcx3, window3);

    window3
        .update(&mut vcx3, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert!(!app.layout().se_panel_collapsed());
            assert_eq!(app.desired_config.se_buttons.len(), 1);
            assert_eq!(app.desired_config.se_buttons[0].queue_id, "q-b");
            assert!(
                app.se_queue_statuses()
                    .iter()
                    .all(|s| s.active == 0 && s.queued == 0),
                "drop onto SE card must not auto-trigger playback"
            );
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir3);
}

#[gpui::test]
fn adr0209_i4_a3_invalid_and_zero_frame_asset_drop_sets_last_error_without_mutation(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("invalid");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let zero_wav = dir.join("zero.wav");
    let corrupt_wav = dir.join("corrupt.wav");
    fs::write(&zero_wav, write_wav_header_bytes(0)).unwrap();
    fs::write(&corrupt_wav, b"not a wav file").unwrap();

    save_config(&cfg_path, &two_queue_config(true, true)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_panel_collapsed = false);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![
                asset_entry("a-zero", "Zero", &zero_wav, AudioAssetCategory::Sfx),
                asset_entry("a-bad", "Corrupt", &corrupt_wav, AudioAssetCategory::Bgm),
            ];
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let baseline = window
        .read_with(&vcx, |app, _| app.desired_config.clone())
        .unwrap();

    for (src, dst, expect_zero) in [
        ("asset-row-a-zero", "bgm-deck-card", true),
        ("asset-row-a-zero", "se-queues-card", true),
        ("asset-row-a-zero", "se-queue-pill-q-b", true),
        ("asset-row-a-bad", "bgm-deck-card", false),
        ("asset-row-a-bad", "se-queues-card", false),
        ("asset-row-a-bad", "se-queue-pill-q-a", false),
    ] {
        window
            .update(&mut vcx, |app, _, cx| {
                app.last_error = None;
                cx.notify();
            })
            .unwrap();
        drag_selector_to_selector(&mut vcx, src, dst);
        wait_for_se_add_done(&mut vcx, window);
        window
            .update(&mut vcx, |app, _, _| {
                let err = app
                    .last_error
                    .as_deref()
                    .unwrap_or_else(|| panic!("{src} -> {dst} must set last_error"));
                if expect_zero {
                    assert!(
                        err.to_ascii_lowercase().contains("0 frames"),
                        "expected 0-frame error for {src} -> {dst}, got: {err}"
                    );
                }
                assert_eq!(
                    app.desired_config, baseline,
                    "{src} -> {dst} mutated config"
                );
                assert_eq!(app.deck().selected_bgm_track(), None);
                assert!(!app.deck_playback().is_bgm_playing());
                assert!(app.undo_stack.is_empty());
            })
            .unwrap();
    }

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0209_i6_a4_deck_drop_preserves_header_density_and_hover_constraints(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("density");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &two_queue_config(true, true)).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let bgm_header_candidates = [
        "bgm-deck-play",
        "bgm-mode-instant",
        "bgm-mode-fade",
        "bgm-fade-dec",
        "bgm-fade-inc",
        "bgm-deck-add",
        "bgm-deck-stop",
    ];
    let se_header_candidates = [
        "se-panel-collapse",
        "se-queues-more-trigger",
        "se-bridge-status",
        "se-deck-add-queue",
    ];

    let visible_bgm = bgm_header_candidates
        .iter()
        .filter(|sel| vcx.debug_bounds(sel).is_some())
        .count();
    let visible_se = se_header_candidates
        .iter()
        .filter(|sel| vcx.debug_bounds(sel).is_some())
        .count();

    assert!(
        visible_bgm <= region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls,
        "BgmDeckHeader exceeded budget: {visible_bgm}"
    );
    assert!(
        visible_se <= region_density_budget(UiRegionId::SeQueuesHeader).max_always_visible_controls,
        "SeQueuesHeader exceeded budget: {visible_se}"
    );

    let bgm_se_rs = include_str!("../src/app/views/bgm_se.rs");
    assert_eq!(
        bgm_se_rs.matches(".hover(").count(),
        0,
        "bgm_se.rs must not call .hover( directly"
    );

    let _ = fs::remove_dir_all(&dir);
}
