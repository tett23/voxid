//! GUI integration tests for root ADR 0223: every asset add path targets a deck and never creates a
//! file input, the picker adds one input per deck, tracks move and undo, and the migration of an old
//! `config.toml` is announced once and backed up before the first save.
#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Bounds, Modifiers, MouseButton, Pixels, VisualTestContext, WindowHandle, point, px, size,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, ChannelGroup, GroupKind, InputDevice, OutputDevice, VoxidConfig,
};
use voxid::edit::TrackDeck;
use voxid::fs::{load_config_with_report, pre_migration_backup_path};
use voxid_gui::app::{DevicePicker, PickerKind, SidebarTab, VoxidApp};
use voxid_gui::bridge::{ConfigReloadOutcome, GuiEngineBridge};

/// Old configuration shared with the core migration tests.
const LEGACY_TOML: &str = include_str!("../../voxid/tests/fixtures/adr0223_file_inputs.toml");
const NOTICE: &str = "Moved file inputs to decks: 3 BGM tracks, 0 foley loops, 3 SE pads";

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0223-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_test_wav(path: &Path) {
    let mut bytes = voxid::recording::write_wav_header_bytes(256).to_vec();
    bytes.extend(std::iter::repeat_n(0.1_f32.to_le_bytes(), 512).flatten());
    fs::write(path, bytes).unwrap();
}

fn asset(id: &str, path: &Path, category: AudioAssetCategory) -> AudioAssetEntry {
    AudioAssetEntry {
        id: id.to_string(),
        name: id.to_string(),
        path: path.to_string_lossy().to_string(),
        category,
        is_manual: true,
    }
}

fn base_config() -> VoxidConfig {
    VoxidConfig {
        inputs: vec![InputDevice::new("mic", "Mic")],
        outputs: vec![OutputDevice::new("main", "Main")],
        groups: vec![ChannelGroup {
            id: "grp-1".to_string(),
            name: "Group 1".to_string(),
            kind: GroupKind::Dca,
            member_ids: vec!["mic".to_string()],
            enabled: true,
            gain_db: 0.0,
            mute: false,
            solo: false,
            monitor: false,
            collapsed: false,
        }],
        ..VoxidConfig::default()
    }
}

fn open_window(
    cx: &mut gpui::TestAppContext,
    cfg_path: &Path,
    rt_dir: &Path,
) -> (WindowHandle<VoxidApp>, VisualTestContext) {
    let window = cx.open_window(size(px(1360.0), px(1200.0)), |_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.to_path_buf(),
            rt_dir.to_path_buf(),
        )
    });
    let vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    (window, vcx)
}

fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected selector `{selector}`"))
}

fn click(vcx: &mut VisualTestContext, selector: &'static str, button: MouseButton) {
    let pt = bounds(vcx, selector).center();
    vcx.simulate_mouse_move(pt, None, Modifiers::none());
    vcx.simulate_mouse_down(pt, button, Modifiers::none());
    vcx.simulate_mouse_up(pt, button, Modifiers::none());
    vcx.run_until_parked();
}

/// Drags an asset row onto `target`, switching to the sidebar tab that shows it while dragging.
fn drag_asset(
    vcx: &mut VisualTestContext,
    window: WindowHandle<VoxidApp>,
    row: &'static str,
    target: &'static str,
    tab: SidebarTab,
) {
    let start = bounds(vcx, row).origin + point(px(12.0), px(10.0));
    vcx.simulate_mouse_move(start, None, Modifiers::none());
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(
        start + point(px(10.0), px(10.0)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    show_tab(vcx, window, tab);
    let end = bounds(vcx, target).center();
    vcx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    show_tab(vcx, window, SidebarTab::Assets);
}

fn show_tab(vcx: &mut VisualTestContext, window: WindowHandle<VoxidApp>, tab: SidebarTab) {
    window
        .update(vcx, |app, _, cx| {
            app.layout_mut_for_test().select_sidebar_tab(tab);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
}

fn wait_for_se_add(vcx: &mut VisualTestContext, window: WindowHandle<VoxidApp>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while window
        .update(vcx, |app, _, cx| {
            let _ = app.tick_loading();
            cx.notify();
            app.is_deck_add_in_progress()
        })
        .unwrap()
    {
        assert!(std::time::Instant::now() < deadline, "SE pad add timed out");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    vcx.run_until_parked();
}

fn snapshot(vcx: &mut VisualTestContext, window: WindowHandle<VoxidApp>) -> VoxidConfig {
    window
        .update(vcx, |app, _, _| {
            assert_eq!(app.last_error, None);
            assert!(!voxid::config::has_file_audio_inputs(
                &app.desired_config.inputs
            ));
            app.desired_config.clone()
        })
        .unwrap()
}

#[gpui::test]
fn adr0223_i5_a2_asset_add_paths_do_not_create_file_inputs(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("add");
    let cfg_path = dir.join("config.toml");
    let wav = dir.join("tone.wav");
    write_test_wav(&wav);
    deck_support::save_files(&cfg_path, &base_config());
    let (window, mut vcx) = open_window(cx, &cfg_path, &dir.join("run"));
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.center_pane_mode = voxid::ui_state::CenterPaneMode::NodeEditor;
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![
                asset("bgm", &wav, AudioAssetCategory::Bgm),
                asset("sfx", &wav, AudioAssetCategory::Sfx),
                asset("rec", &wav, AudioAssetCategory::Recorded),
            ];
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // The sidebar, its groups and channels, and the node editor do not take assets.
    for row in ["asset-row-bgm", "asset-row-sfx", "asset-row-rec"] {
        for (target, tab) in [
            ("sidebar-scroll", SidebarTab::Devices),
            ("group-drop-0", SidebarTab::Devices),
            ("ch-row-0", SidebarTab::Devices),
            ("node-editor-canvas", SidebarTab::Assets),
        ] {
            let before = snapshot(&mut vcx, window);
            drag_asset(&mut vcx, window, row, target, tab);
            assert_eq!(snapshot(&mut vcx, window), before, "{row} on {target}");
        }
    }

    // Each deck card takes every category, and adds its input only once.
    let mut inputs = 1;
    for (card, added) in [
        ("bgm-deck-card", 1),
        ("foley-loops-card", 1),
        ("se-queues-card", 1),
    ] {
        for (n, row) in ["asset-row-bgm", "asset-row-sfx", "asset-row-rec"]
            .into_iter()
            .enumerate()
        {
            if n == 0 {
                inputs += added;
            }
            drag_asset(&mut vcx, window, row, card, SidebarTab::Assets);
            wait_for_se_add(&mut vcx, window);
            assert_eq!(
                snapshot(&mut vcx, window).inputs.len(),
                inputs,
                "{row} on {card}"
            );
        }
    }
    let cfg = snapshot(&mut vcx, window);
    let counts = |cfg: &VoxidConfig| {
        (
            cfg.bgm_deck.tracks.len(),
            cfg.foley_loops.tracks.len(),
            cfg.se_buttons.len(),
        )
    };
    assert_eq!(counts(&cfg), (3, 3, 3));

    // `+` sends each category to its own deck.
    for (add, expected) in [
        ("asset-add-bgm", (4, 3, 3)),
        ("asset-add-rec", (4, 4, 3)),
        ("asset-add-sfx", (4, 4, 4)),
    ] {
        click(&mut vcx, add, MouseButton::Left);
        wait_for_se_add(&mut vcx, window);
        let cfg = snapshot(&mut vcx, window);
        assert_eq!(counts(&cfg), expected, "{add}");
        assert_eq!(cfg.inputs.len(), inputs);
        assert_eq!(cfg.groups[0].member_ids, ["mic"]);
    }
    window
        .update(&mut vcx, |app, _, _| {
            assert!(!app.deck_playback().is_bgm_playing());
            assert!(app.deck_playback().foley_playing_count() == 0);
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0223_i4_picker_adds_each_deck_input_once(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("picker");
    let cfg_path = dir.join("config.toml");
    deck_support::save_files(&cfg_path, &base_config());
    let (window, mut vcx) = open_window(cx, &cfg_path, &dir.join("run"));

    for (selector, label, inputs) in [
        ("pick-bgm-deck", "BGM Deck", 2),
        ("pick-foley-loops", "Foley Loops", 3),
    ] {
        for already_added in [false, true] {
            window
                .update(&mut vcx, |app, _, cx| {
                    app.ui.open_picker(DevicePicker {
                        kind: PickerKind::InputSource,
                        replace_channel: None,
                    });
                    app.picker_search_query = label.to_string();
                    let expected = if already_added {
                        format!("{label} (already added)")
                    } else {
                        label.to_string()
                    };
                    assert_eq!(app.input_picker_visible_labels(), [expected]);
                    cx.notify();
                })
                .unwrap();
            vcx.run_until_parked();
            click(&mut vcx, selector, MouseButton::Left);
            assert_eq!(snapshot(&mut vcx, window).inputs.len(), inputs);
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0223_track_menu_moves_and_removes_tracks_with_undo(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("menu");
    let cfg_path = dir.join("config.toml");
    let mut cfg = base_config();
    deck_support::add_bgm_track(&mut cfg, "b-1", "One", "one.wav");
    deck_support::add_foley_track(&mut cfg, "f-1", "Rain", "rain.wav");
    deck_support::save_files(&cfg_path, &cfg);
    let (window, mut vcx) = open_window(cx, &cfg_path, &dir.join("run"));
    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let ids = |vcx: &mut VisualTestContext| {
        let cfg = snapshot(vcx, window);
        (
            deck_support::track_ids(&cfg, TrackDeck::Bgm).join(","),
            deck_support::track_ids(&cfg, TrackDeck::Foley).join(","),
        )
    };
    let pair = |bgm: &str, foley: &str| (bgm.to_string(), foley.to_string());

    for (track, menu, item, after) in [
        (
            "bgm-track-b-1",
            "bgm-track-context-menu",
            "ctx-bgm-track-move",
            pair("", "f-1,b-1"),
        ),
        (
            "foley-select-f-1",
            "foley-track-context-menu",
            "ctx-foley-track-move",
            pair("b-1,f-1", ""),
        ),
        (
            "foley-select-f-1",
            "foley-track-context-menu",
            "ctx-foley-track-remove",
            pair("b-1", ""),
        ),
    ] {
        click(&mut vcx, track, MouseButton::Right);
        assert!(vcx.debug_bounds(menu).is_some());
        click(&mut vcx, item, MouseButton::Left);
        assert_eq!(ids(&mut vcx), after, "{item}");
        window
            .update(&mut vcx, |app, _, cx| {
                assert!(app.undo_config());
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        assert_eq!(ids(&mut vcx), pair("b-1", "f-1"), "undo of {item}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0223_a1_a4_old_config_is_migrated_announced_once_and_backed_up(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("migrate");
    let cfg_path = dir.join("config.toml");
    let backup = pre_migration_backup_path(&cfg_path);
    fs::write(&cfg_path, LEGACY_TOML).unwrap();

    let (window, mut vcx) = open_window(cx, &cfg_path, &dir.join("run"));
    window
        .update(&mut vcx, |app, _, _| {
            let notice = app.last_error.clone().unwrap_or_default();
            // The files move to the inputs of the decks first, and then to `player.toml`.
            assert!(
                notice.contains("have moved from config.toml to player.toml"),
                "{notice}"
            );

            // A1: the sidebar lists the deck instead of the files.
            let names: Vec<&str> = app
                .desired_config
                .inputs
                .iter()
                .map(|d| d.name.as_str())
                .collect();
            assert!(names.contains(&"BGM Deck"), "{names:?}");
            assert_eq!(names.len(), 6, "{names:?}");
            assert_eq!(app.bgm_tracks().len(), 3);
            assert_eq!(app.deck().selected_bgm_track(), Some("in-11"));

            app.flush_pending_save().unwrap();
        })
        .unwrap();
    assert_eq!(fs::read_to_string(&backup).unwrap(), LEGACY_TOML);
    let (_, report) = load_config_with_report(&cfg_path).unwrap().unwrap();
    assert_eq!(report, None);
    let migrated = deck_support::saved_files(&cfg_path);
    assert_eq!(migrated.bgm_deck.tracks.len(), 3);
    window
        .update(&mut vcx, |_, window, _| window.remove_window())
        .unwrap();
    vcx.run_until_parked();

    // The next start has nothing to announce.
    let (window, mut vcx) = open_window(cx, &cfg_path, &dir.join("run2"));
    window
        .update(&mut vcx, |app, _, _| {
            let shown = app.last_error.clone().unwrap_or_default();
            assert!(!shown.to_lowercase().contains("moved"), "{shown}");
            assert_eq!(app.desired_config, migrated.normalized());
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0223_a4_externally_restored_old_config_is_announced_and_backed_up() {
    let dir = temp_dir("reload");
    let cfg_path = dir.join("config.toml");
    deck_support::save_files(&cfg_path, &base_config());
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), dir.join("run")).unwrap();
    let _ = bridge.take_warnings();

    fs::write(&cfg_path, LEGACY_TOML).unwrap();
    assert!(matches!(
        bridge.apply_external_config_str(LEGACY_TOML),
        ConfigReloadOutcome::Applied { .. }
    ));
    let notices = |bridge: &mut GuiEngineBridge| {
        bridge
            .take_warnings()
            .iter()
            .filter(|w| w.starts_with(NOTICE))
            .count()
    };
    assert_eq!(notices(&mut bridge), 1);
    assert_eq!(notices(&mut bridge), 0);
    bridge.flush_pending_save().unwrap();
    assert_eq!(
        fs::read_to_string(pre_migration_backup_path(&cfg_path)).unwrap(),
        LEGACY_TOML
    );
    assert_eq!(load_config_with_report(&cfg_path).unwrap().unwrap().1, None);
    drop(bridge);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn root_adr0271_a1_foley_mode_control_edits_only_its_track(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("foley-mode");
    let cfg_path = dir.join("config.toml");
    let mut cfg = base_config();
    deck_support::add_foley_track(&mut cfg, "f-1", "Footstep", "step.wav");
    deck_support::add_foley_track(&mut cfg, "f-2", "Rain", "rain.wav");
    deck_support::save_files(&cfg_path, &cfg);
    let (window, mut vcx) = open_window(cx, &cfg_path, &dir.join("run"));
    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 300.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click(&mut vcx, "foley-mode-f-1", MouseButton::Left);
    let mode = |vcx: &mut VisualTestContext| {
        snapshot(vcx, window)
            .foley_loops
            .tracks
            .into_iter()
            .map(|track| track.playback_mode)
            .collect::<Vec<_>>()
    };
    use voxid::config::FoleyPlaybackMode::{Loop, OneShot};
    assert_eq!(mode(&mut vcx), [OneShot, Loop]);
    click(&mut vcx, "foley-mode-f-1", MouseButton::Left);
    assert_eq!(mode(&mut vcx), [Loop, Loop]);
    let _ = fs::remove_dir_all(&dir);
}
