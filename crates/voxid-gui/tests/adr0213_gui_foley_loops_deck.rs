//! GUI integration tests for root ADR 0213: independent `foley-loops-card`, drag-and-drop
//! separation from `bgm-deck-card`, concurrent `foley-play-{id}`, moving a track between the
//! decks with Undo/Redo, responsive 3-card layout, and density/`.hover(` budgets.
#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Modifiers, MouseButton, VisualTestContext, point, px, size};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{AudioAssetCategory, InputSourceKind, OutputDevice, VoxidConfig};
use voxid::edit::TrackDeck;
use voxid::fs::save_config;
use voxid::recording::write_wav_header_bytes;
use voxid_gui::app::{
    BottomDeckCardsMode, DECK_THREE_COLUMN_MIN_WIDTH_PX, SidebarTab, VoxidApp,
    plan_bottom_deck_cards_layout,
};
use voxid_gui::ui::ia::{UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0213-{label}-{}-{n}", std::process::id()));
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

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected selector `{selector}`"));
    let pt = bounds.center();
    vcx.simulate_mouse_move(pt, None, Modifiers::none());
    vcx.simulate_mouse_down(pt, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(pt, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0213_i4_a2_drag_drop_to_foley_card_and_recorded_plus_add_without_bgm_pollution(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("drop");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let bgm_wav = dir.join("bgm.wav");
    let sfx_wav = dir.join("sfx.wav");
    let rec_wav = dir.join("rec.wav");
    let zero_wav = dir.join("zero.wav");
    write_test_wav(&bgm_wav);
    write_test_wav(&sfx_wav);
    write_test_wav(&rec_wav);
    fs::write(&zero_wav, write_wav_header_bytes(0)).unwrap();

    deck_support::save_files(&cfg_path, &base_config());

    let window = cx.open_window(size(px(1360.0), px(1200.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let rec_entry = asset_entry("a-rec", "Rain Rec", &rec_wav, AudioAssetCategory::Recorded);
    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![
                asset_entry(
                    "a-zero",
                    "Zero WAV",
                    &zero_wav,
                    AudioAssetCategory::Recorded,
                ),
                asset_entry("a-bgm", "Track BGM", &bgm_wav, AudioAssetCategory::Bgm),
                asset_entry("a-sfx", "Chime SFX", &sfx_wav, AudioAssetCategory::Sfx),
                rec_entry.clone(),
            ];
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. 0-frame WAV dropped onto foley-loops-card leaves state untouched and sets last_error.
    drag_selector_to_selector(&mut vcx, "asset-row-a-zero", "foley-loops-card");
    window
        .update(&mut vcx, |app, _, _| deck_support::finish_deck_adds(app))
        .unwrap();
    window
        .update(&mut vcx, |app, _, cx| {
            assert!(app.last_error.is_some());
            assert!(app.desired_config.inputs.is_empty());
            assert!(app.undo_stack.is_empty());
            assert_eq!(app.deck().selected_bgm_track(), None);
            assert!(!app.deck_playback().is_bgm_playing());
            app.last_error = None;
            cx.notify();
        })
        .unwrap();

    // 2. Dropping Bgm, Sfx, Recorded onto foley-loops-card registers stopped foley loops, and
    //    adds the Foley Loops input once.
    for row in ["asset-row-a-bgm", "asset-row-a-sfx", "asset-row-a-rec"] {
        drag_selector_to_selector(&mut vcx, row, "foley-loops-card");
    }
    window
        .update(&mut vcx, |app, _, _| deck_support::finish_deck_adds(app))
        .unwrap();
    window
        .update(&mut vcx, |app, _, cx| {
            assert_eq!(app.last_error, None);
            assert_eq!(app.desired_config.inputs.len(), 1);
            assert_eq!(
                app.desired_config.inputs[0].source_kind,
                InputSourceKind::FoleyLoops
            );
            assert!(app.deck_playback().foley_playing_count() == 0);
            assert!(!app.is_bgm_deck_enabled());
            assert!(app.bgm_tracks().is_empty());
            assert_eq!(app.foley_loop_tracks().len(), 3);
            assert_eq!(app.deck().selected_bgm_track(), None);
            assert_eq!(app.undo_stack.len(), 3);

            // Undo one drop cleanly.
            assert!(app.undo_config());
            assert_eq!(app.foley_loop_tracks().len(), 2);
            cx.notify();
        })
        .unwrap();

    // 3. Recorded `+` add also registers a foley loop without touching the BGM deck.
    window
        .update(&mut vcx, |app, _, cx| {
            app.add_asset_to_default_deck(&rec_entry);
            deck_support::finish_deck_adds(app);
            assert_eq!(app.last_error, None);
            assert_eq!(app.foley_loop_tracks().len(), 3);
            assert!(!app.is_bgm_deck_enabled());
            assert!(app.bgm_tracks().is_empty());
            cx.notify();
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0213_i3_i5_a2_concurrent_foley_playing_and_move_between_decks_round_trip(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("role-rt");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let wav = dir.join("tone.wav");
    write_test_wav(&wav);
    let path = wav.to_string_lossy().to_string();

    let mut cfg = base_config();
    deck_support::add_foley_track(&mut cfg, "f-1", "Rain", &path);
    deck_support::add_foley_track(&mut cfg, "f-2", "Wind", &path);
    deck_support::add_bgm_track(&mut cfg, "b-1", "BGM One", &path);
    deck_support::add_bgm_track(&mut cfg, "b-2", "BGM Two", &path);
    deck_support::save_files(&cfg_path, &cfg);

    let window = cx.open_window(size(px(1360.0), px(1000.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Toggle both Foley loops ON concurrently via UI buttons.
    click_selector(&mut vcx, "foley-play-f-1");
    click_selector(&mut vcx, "foley-play-f-2");
    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert!(app.deck_playback().is_foley_playing("f-1"));
            assert!(app.deck_playback().is_foley_playing("f-2"));

            // Moving the playing BGM track to the foley deck stops it and leaves it stopped there.
            app.bgm_switch_track("b-1");
            assert!(app.deck_playback().is_bgm_playing());
            assert!(app.move_deck_track(TrackDeck::Bgm, "b-1"));
            assert_eq!(app.last_error, None);
            assert!(!app.deck_playback().is_bgm_playing());
            assert_eq!(app.deck().selected_bgm_track(), Some("b-2"));
            assert_eq!(
                deck_support::track_ids(&app.desired_config, TrackDeck::Bgm),
                ["b-2"]
            );
            assert_eq!(
                deck_support::track_ids(&app.desired_config, TrackDeck::Foley).len(),
                3
            );
            assert_eq!(app.deck_playback().foley_playing_count(), 2);

            // Undo and redo move the track back and forth without stopping the foley loops.
            assert!(app.undo_config());
            assert_eq!(
                deck_support::track_ids(&app.desired_config, TrackDeck::Bgm),
                ["b-1", "b-2"]
            );
            assert!(app.redo_config());
            assert_eq!(
                deck_support::track_ids(&app.desired_config, TrackDeck::Bgm),
                ["b-2"]
            );
            assert_eq!(app.deck_playback().foley_playing_count(), 2);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0213_i6_a2_three_card_responsive_geometry_and_budget_constraints(
    cx: &mut gpui::TestAppContext,
) {
    let p_wide = plan_bottom_deck_cards_layout(1280.0);
    assert_eq!(p_wide.mode, BottomDeckCardsMode::ThreeColumns);
    assert!(p_wide.bgm_card_width_px < p_wide.se_card_width_px);

    let p_mid = plan_bottom_deck_cards_layout(1000.0);
    assert_eq!(p_mid.mode, BottomDeckCardsMode::TwoColumnsStackedLeft);
    const {
        assert!(DECK_THREE_COLUMN_MIN_WIDTH_PX > 1000.0);
    }

    let p_narrow = plan_bottom_deck_cards_layout(760.0);
    assert_eq!(p_narrow.mode, BottomDeckCardsMode::SingleColumn);

    let dir = temp_dir("geom");
    let cfg_path = dir.join("config.toml");
    let wav = dir.join("f.wav");
    write_test_wav(&wav);
    let mut cfg = base_config();
    deck_support::add_foley_track(&mut cfg, "f-1", "Rain", wav.to_string_lossy());
    deck_support::save_files(&cfg_path, &cfg);

    // 1. Wide (1280x800): 3 columns left-to-right.
    let w1 = cx.open_window(size(px(1280.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("r1"))
    });
    let mut v1 = VisualTestContext::from_window(w1.into(), cx);
    v1.run_until_parked();
    let b1 = v1.debug_bounds("bgm-deck-card").unwrap();
    let f1_b = v1.debug_bounds("foley-loops-card").unwrap();
    let s1 = v1.debug_bounds("se-queues-card").unwrap();
    assert!(b1.right() <= f1_b.left());
    assert!(f1_b.right() <= s1.left());
    assert!(f32::from(b1.size.width) < f32::from(s1.size.width));
    for sel in ["foley-select-f-1", "foley-play-f-1"] {
        let tb = v1.debug_bounds(sel).unwrap();
        assert!(f32::from(tb.size.width) >= 24.0 && f32::from(tb.size.height) >= 24.0);
    }

    // 2. Medium (1000x800): left stacked column + right SE card.
    let w2 = cx.open_window(size(px(1000.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("r2"))
    });
    let mut v2 = VisualTestContext::from_window(w2.into(), cx);
    v2.run_until_parked();
    let b2 = v2.debug_bounds("bgm-deck-card").unwrap();
    let f2_b = v2.debug_bounds("foley-loops-card").unwrap();
    let s2 = v2.debug_bounds("se-queues-card").unwrap();
    assert!(b2.bottom() <= f2_b.top());
    assert!(b2.right() <= s2.left());
    assert!(f2_b.right() <= s2.left());

    // 3. Narrow (760x800): single stacked column.
    let w3 = cx.open_window(size(px(760.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("r3"))
    });
    let mut v3 = VisualTestContext::from_window(w3.into(), cx);
    v3.run_until_parked();
    let b3 = v3.debug_bounds("bgm-deck-card").unwrap();
    let f3_b = v3.debug_bounds("foley-loops-card").unwrap();
    let s3 = v3.debug_bounds("se-queues-card").unwrap();
    assert!(b3.bottom() <= f3_b.top());
    assert!(f3_b.bottom() <= s3.top());

    // 4. Reflow (320x640, NarrowReflowPane::Deck): single stacked column within 320 px.
    let w4 = cx.open_window(size(px(320.0), px(640.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("r4"))
    });
    let mut v4 = VisualTestContext::from_window(w4.into(), cx);
    w4.update(&mut v4, |app, _, cx| {
        app.layout_mut_for_test()
            .select_narrow_pane(voxid_gui::app::NarrowReflowPane::Deck);
        cx.notify();
    })
    .unwrap();
    v4.run_until_parked();
    let deck4 = v4.debug_bounds("bottom-bgm-se-deck").unwrap();
    assert!(f32::from(deck4.right()) <= 320.0 + 1e-2);
    let f4_b = v4.debug_bounds("foley-loops-card").unwrap();
    assert!(f32::from(f4_b.right()) <= 320.0 + 1e-2);

    // 5. Budget & `.hover(` invariants unchanged.
    assert_eq!(UiRegionId::ALL.len(), 8);
    assert_eq!(
        region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls,
        5
    );
    assert_eq!(
        region_density_budget(UiRegionId::SeQueuesHeader).max_always_visible_controls,
        2
    );

    let bgm_se_rs = include_str!("../src/app/views/bgm_se.rs");
    assert_eq!(bgm_se_rs.matches(".hover(").count(), 0);

    let _ = fs::remove_dir_all(&dir);
}
