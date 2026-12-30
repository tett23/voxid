//! GUI integration tests for root ADR 0215: BGM track context menu, keyboard delete
//! alternative, playback state synchronization, undo/redo/persistence, and header budget preservation.
#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    VisualTestContext,
};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::edit::TrackDeck;
use voxid::fs::{load_config, save_config};
use voxid_gui::app::{ContextMenuState, VoxidApp};
use voxid_gui::state_actions::{StateAction, reduce};
use voxid_gui::ui::ia::{UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0215-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_bgm_config(tracks: &[(&str, &str, &str)], active_track_id: &str) -> VoxidConfig {
    let mut cfg = VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        ..Default::default()
    };
    for (id, name, path) in tracks {
        deck_support::add_bgm_track(&mut cfg, *id, *name, *path);
    }
    cfg.bgm_deck.active_track_id = Some(active_track_id.to_string());
    cfg
}

fn bgm_ids(app: &VoxidApp) -> Vec<String> {
    deck_support::track_ids(&app.desired_config, TrackDeck::Bgm)
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str, button: MouseButton) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected debug selector `{selector}` to be rendered"));
    let center = bounds.center();
    vcx.simulate_event(MouseDownEvent {
        position: center,
        modifiers: Modifiers::none(),
        button,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        position: center,
        modifiers: Modifiers::none(),
        button,
        click_count: 1,
    });
    vcx.run_until_parked();
}

/// Waits for the daemon without ticks, which would ask it what is playing.
fn finish_background_commit(app: &mut VoxidApp) {
    let bridge = app.bridge_mut_for_test().unwrap();
    bridge.finish_background_commit_for_test().unwrap();
}

#[gpui::test]
fn adr0215_i2_i3_a2_remove_bgm_track_syncs_playback_supports_undo_and_persistence(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("up");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = sample_bgm_config(
        &[
            ("bgm-1", "BGM One", "one.wav"),
            ("bgm-2", "BGM Two", "two.wav"),
        ],
        "bgm-1",
    );
    cfg.inputs.push(InputDevice::new("mic-1", "Mic One"));
    save_config(&cfg_path, &cfg).unwrap();

    // Pure reducer rejects missing ID and an input ID without mutating config.
    for id in ["missing", deck_support::BGM_INPUT] {
        let err = reduce(&cfg, StateAction::RemoveBgmTrack { id: id.to_string() })
            .expect_err("reduce must reject an unknown track");
        assert!(err.to_string().contains(id));
    }

    let window = cx.open_window(
        gpui::size(gpui::px(1360.0), gpui::px(1100.0)),
        |_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
        },
    );
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _, _| {
            // Invalid remove_bgm_track leaves desired_config and undo stack untouched.
            for id in ["missing", deck_support::BGM_INPUT] {
                assert!(!this.remove_bgm_track(id));
                assert!(this.last_error.is_some());
                assert_eq!(bgm_ids(this), ["bgm-1", "bgm-2"]);
            }
            assert!(!this.undo_config());

            // 1. Removing the playing track stops playback, clears active_track_id, and moves
            //    the selection to the remaining track.
            this.bgm_switch_track("bgm-1");
            assert!(this.deck_playback().is_bgm_playing());
            assert!(this.remove_bgm_track("bgm-1"));
            assert!(!this.deck_playback().is_bgm_playing());
            assert_eq!(this.desired_config.bgm_deck.active_track_id, None);
            assert_eq!(this.deck().selected_bgm_track(), Some("bgm-2"));
            assert!(this.has_pending_save());

            // 2. Removing the last track while it plays empties the selection.
            finish_background_commit(this);
            this.bgm_switch_track("bgm-2");
            assert!(this.deck_playback().is_bgm_playing());
            assert!(this.remove_bgm_track("bgm-2"));
            assert!(!this.deck_playback().is_bgm_playing());
            assert_eq!(this.deck().selected_bgm_track(), None);

            // 3. Undo restores the track, stopped and selected; redo removes it again.
            assert!(this.undo_config());
            assert!(!this.deck_playback().is_bgm_playing());
            assert_eq!(this.deck().selected_bgm_track(), Some("bgm-2"));
            assert!(this.redo_config());
            assert!(!this.deck_playback().is_bgm_playing());
            assert_eq!(this.deck().selected_bgm_track(), None);

            // 4. Undoing both removals brings back both tracks.
            assert!(this.undo_config());
            assert!(this.undo_config());
            assert_eq!(bgm_ids(this), ["bgm-1", "bgm-2"]);

            // 5. Removing a track that is not playing keeps playback going.
            finish_background_commit(this);
            this.bgm_switch_track("bgm-1");
            assert!(this.remove_bgm_track("bgm-2"));
            assert!(this.deck_playback().is_bgm_playing());
            assert!(this.undo_config());
            assert!(this.deck_playback().is_bgm_playing());

            // 6. Disabling the deck input stops playback.
            for enabled in [false, true] {
                assert!(this.dispatch_action(StateAction::SetInputEnabled {
                    id: deck_support::BGM_INPUT.to_string(),
                    enabled,
                }));
                assert!(!this.deck_playback().is_bgm_playing());
            }
            finish_background_commit(this);
            this.bgm_switch_track("bgm-1");
            assert!(this.deck_playback().is_bgm_playing());
        })
        .unwrap();
    vcx.run_until_parked();

    // 7. Removing an input channel via existing consent modal (remove_channel) leaves BGM playing.
    let mic_cid = window
        .read_with(&vcx, |app, _| {
            app.state
                .channels
                .iter()
                .find(|c| c.name == "Mic One")
                .expect("Mic One channel should exist")
                .id
        })
        .unwrap();
    window
        .update(&mut vcx, |app, _, cx| {
            app.open_context_menu(ContextMenuState::Channel {
                id: mic_cid,
                x: 120.0,
                y: 120.0,
            });
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    click_selector(&mut vcx, "ctx-ch-delete", MouseButton::Left);
    click_selector(&mut vcx, "consent-confirm-btn", MouseButton::Left);
    window
        .read_with(&vcx, |app, _| {
            assert!(!app.desired_config.inputs.iter().any(|d| d.id == "mic-1"));
            assert!(app.deck_playback().is_bgm_playing());
        })
        .unwrap();

    // 8. The removal reaches config.toml.
    window
        .update(&mut vcx, |app, _, _| {
            assert!(app.remove_bgm_track("bgm-1"));
            finish_background_commit(app);
            app.flush_pending_save().unwrap();
        })
        .unwrap();
    let persisted = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(persisted.bgm_deck.active_track_id, None);
    assert_eq!(
        deck_support::track_ids(&persisted, TrackDeck::Bgm),
        ["bgm-2"]
    );
    assert!(
        persisted
            .inputs
            .iter()
            .any(|d| d.id == deck_support::BGM_INPUT),
        "the deck input stays when a track is removed"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0215_i4_a2_bgm_track_context_menu_and_keyboard_delete_preserve_header_budget(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("ck");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let cfg = sample_bgm_config(
        &[
            ("bgm-en", "Enabled BGM", "en.wav"),
            ("bgm-del", "Del BGM", "del.wav"),
            ("bgm-bs", "Bs BGM", "bs.wav"),
        ],
        "bgm-en",
    );
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(
        gpui::size(gpui::px(1360.0), gpui::px(1100.0)),
        |_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
        },
    );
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

    // 1. BgmDeckHeader stays within its density budget (<= 5 always-visible controls, ADR 0212/0215).
    let header_candidates = [
        "bgm-deck-play",
        "bgm-mode-instant",
        "bgm-mode-fade",
        "bgm-fade-dec",
        "bgm-fade-inc",
    ];
    let visible_header_controls = header_candidates
        .iter()
        .filter(|sel| vcx.debug_bounds(sel).is_some())
        .count();
    assert!(
        visible_header_controls
            <= region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls,
        "BgmDeckHeader exceeded budget: {visible_header_controls}"
    );

    // 2. Right-click on a BGM track opens bgm-track-context-menu and deletes only that track.
    click_selector(&mut vcx, "bgm-track-bgm-en", MouseButton::Right);
    assert!(vcx.debug_bounds("bgm-track-context-menu").is_some());
    assert!(vcx.debug_bounds("ctx-bgm-track-remove").is_some());
    window
        .read_with(&vcx, |app, _| {
            assert!(matches!(
                app.active_context_menu(),
                Some(ContextMenuState::DeckTrack { deck: TrackDeck::Bgm, ref track_id, .. })
                    if track_id == "bgm-en"
            ));
        })
        .unwrap();
    click_selector(&mut vcx, "ctx-bgm-track-remove", MouseButton::Left);
    window
        .read_with(&vcx, |app, _| {
            assert_eq!(bgm_ids(app), ["bgm-del", "bgm-bs"]);
            assert!(app.active_context_menu().is_none());
        })
        .unwrap();

    // 3. SeSearch focused: Backspace only edits search query, never deletes BGM tracks.
    window
        .update(&mut vcx, |app, w, cx| {
            if !app.deck().is_se_search_focused() {
                app.deck_mut_for_test().toggle_se_search();
            }
            app.deck_mut_for_test().type_se_search_text("Del");
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    vcx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse("backspace").unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |app, _, cx| {
            assert_eq!(app.deck().se_search_text(), "De");
            assert_eq!(bgm_ids(app).len(), 2);
            app.deck_mut_for_test().end_se_search();
            app.deck_mut_for_test().clear_se_search_text();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 4. The focused track is deleted on unmodified Delete and Backspace.
    window
        .update(&mut vcx, |app, w, cx| {
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let tab_and_delete = |vcx: &mut VisualTestContext,
                          win: gpui::WindowHandle<VoxidApp>,
                          key: &'static str|
     -> Option<Vec<String>> {
        for _ in 0..120 {
            let before: Vec<String> = win.read_with(vcx, |app, _| bgm_ids(app)).unwrap();
            vcx.simulate_keystrokes("tab");
            vcx.run_until_parked();
            vcx.simulate_event(KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            });
            vcx.run_until_parked();
            let after: Vec<String> = win.read_with(vcx, |app, _| bgm_ids(app)).unwrap();
            if after.len() < before.len() {
                assert_eq!(after.len(), before.len() - 1);
                return Some(
                    before
                        .into_iter()
                        .filter(|id| !after.contains(id))
                        .collect(),
                );
            }
        }
        None
    };

    let deleted_first = tab_and_delete(&mut vcx, window, "delete")
        .expect("expected a bgm-track-* to be deleted on Delete");

    window
        .update(&mut vcx, |app, w, cx| {
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let deleted_second = tab_and_delete(&mut vcx, window, "backspace")
        .expect("expected the remaining bgm-track-* to be deleted on Backspace");
    assert_ne!(deleted_second[0], deleted_first[0]);

    window
        .read_with(&vcx, |app, _| assert!(bgm_ids(app).is_empty()))
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
