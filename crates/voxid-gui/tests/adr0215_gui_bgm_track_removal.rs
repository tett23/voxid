//! GUI integration tests for root ADR 0215: BGM track context menu, keyboard delete
//! alternative, playback state synchronization, undo/redo/persistence, and header budget preservation.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    VisualTestContext,
};
use voxid::config::{
    AudioFileSourceConfig, InputDevice, InputSourceKind, LoopAudioRole, OutputDevice, VoxidConfig,
};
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

fn make_bgm_input(id: &str, name: &str, path: &str, enabled: bool) -> InputDevice {
    let mut dev = InputDevice::new(id, name);
    dev.enabled = enabled;
    dev.source_kind = InputSourceKind::LoopAudio;
    dev.audio_file = Some(AudioFileSourceConfig {
        path: path.to_string(),
        auto_play: false,
        role: LoopAudioRole::Bgm,
    });
    dev
}

fn sample_bgm_config(tracks: Vec<InputDevice>, active_track_id: Option<&str>) -> VoxidConfig {
    let mut cfg = VoxidConfig {
        inputs: tracks,
        outputs: vec![OutputDevice::new("main", "Main")],
        ..Default::default()
    };
    cfg.bgm_deck.active_track_id = active_track_id.map(str::to_string);
    cfg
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

#[gpui::test]
fn adr0215_i2_i3_a2_remove_bgm_track_syncs_playback_supports_undo_and_persistence(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("up");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let cfg = sample_bgm_config(
        vec![
            make_bgm_input("bgm-1", "BGM One", "one.wav", true),
            make_bgm_input("bgm-2", "BGM Two", "two.wav", true),
            InputDevice::new("mic-1", "Mic One"),
        ],
        Some("bgm-1"),
    );
    save_config(&cfg_path, &cfg).unwrap();

    // Pure reducer rejects missing ID and output-only ID without mutating config.
    let err_missing = reduce(
        &cfg,
        StateAction::RemoveInput {
            id: "missing".to_string(),
        },
    )
    .expect_err("reduce must reject missing input");
    assert!(err_missing.to_string().contains("missing"));
    let err_output = reduce(
        &cfg,
        StateAction::RemoveInput {
            id: "main".to_string(),
        },
    )
    .expect_err("reduce must reject output-only ID");
    assert!(err_output.to_string().contains("main"));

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
            assert!(!this.remove_bgm_track("missing"));
            assert!(this.last_error.is_some());
            assert_eq!(this.desired_config.inputs.len(), 3);
            assert!(!this.remove_bgm_track("main"));
            assert!(this.last_error.is_some());
            assert_eq!(this.desired_config.inputs.len(), 3);
            assert!(!this.undo_config());

            // 1. Remove active track while 2 BGM tracks exist -> bgm_playing syncs false,
            //    active_track_id cleared, selection moves to remaining track, orphan file_loop_playing removed.
            this.bgm_playing = true;
            this.bgm_selected_track_id = Some("bgm-1".to_string());
            this.file_loop_playing.insert("bgm-1".to_string(), true);
            this.file_loop_playing.insert("bgm-2".to_string(), true);
            assert!(this.remove_bgm_track("bgm-1"));
            assert!(!this.bgm_playing);
            assert_eq!(this.desired_config.bgm_deck.active_track_id, None);
            assert_eq!(this.bgm_selected_track_id.as_deref(), Some("bgm-2"));
            assert!(!this.file_loop_playing.contains_key("bgm-1"));
            assert!(this.file_loop_playing.contains_key("bgm-2"));
            assert!(this.has_pending_save());
            this.flush_pending_save().unwrap();
        })
        .unwrap();

    let persisted = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(persisted.bgm_deck.active_track_id, None);
    assert!(!persisted.inputs.iter().any(|d| d.id == "bgm-1"));
    assert!(persisted.inputs.iter().any(|d| d.id == "bgm-2"));

    // 2. Remove the last remaining BGM track while playing -> bgm_selected_track_id becomes None, bgm_playing == false.
    window
        .update(&mut vcx, |this, _, _| {
            this.bgm_playing = true;
            assert!(this.remove_bgm_track("bgm-2"));
            assert!(!this.bgm_playing);
            assert_eq!(this.bgm_selected_track_id, None);
            assert!(!this.file_loop_playing.contains_key("bgm-2"));

            // 3. Undo restores bgm-2 from bgm_selected_track_id == None and syncs bgm_playing = false.
            this.bgm_playing = true;
            assert!(this.undo_config());
            assert!(!this.bgm_playing);
            assert_eq!(this.bgm_selected_track_id.as_deref(), Some("bgm-2"));

            // 4. Redo removes bgm-2 again and syncs bgm_playing = false.
            this.bgm_playing = true;
            assert!(this.redo_config());
            assert!(!this.bgm_playing);
            assert_eq!(this.bgm_selected_track_id, None);

            // 5. Undo twice restores bgm-1 and bgm_deck.active_track_id == Some("bgm-1").
            assert!(this.undo_config());
            assert!(this.undo_config());
            assert_eq!(
                this.desired_config.bgm_deck.active_track_id.as_deref(),
                Some("bgm-1")
            );
            assert!(this.desired_config.inputs.iter().any(|d| d.id == "bgm-1"));

            // 6. Disabling the active track triggers project_desired_config_into_state, syncing
            //    bgm_playing = false and moving selection to bgm-2.
            this.bgm_playing = true;
            this.bgm_selected_track_id = Some("bgm-1".to_string());
            assert!(this.dispatch_action(StateAction::SetInputEnabled {
                id: "bgm-1".to_string(),
                enabled: false,
            }));
            assert!(!this.bgm_playing);
            assert_eq!(this.bgm_selected_track_id.as_deref(), Some("bgm-2"));

            // Restore enabled state for remove_channel UI check below.
            assert!(this.dispatch_action(StateAction::SetInputEnabled {
                id: "bgm-1".to_string(),
                enabled: true,
            }));
            this.bgm_selected_track_id = Some("bgm-1".to_string());
            this.bgm_playing = true;
        })
        .unwrap();
    vcx.run_until_parked();

    // 7. Removing an input channel via existing consent modal (remove_channel) syncs bgm_playing = false.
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
            assert!(!app.bgm_playing);
        })
        .unwrap();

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
        vec![
            make_bgm_input("bgm-en", "Enabled BGM", "en.wav", true),
            make_bgm_input("bgm-dis", "Disabled BGM", "dis.wav", false),
            make_bgm_input("bgm-del", "Del BGM", "del.wav", true),
            make_bgm_input("bgm-bs", "Bs BGM", "bs.wav", true),
        ],
        Some("bgm-en"),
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
            app.deck_height_px = 260.0;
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

    // 2. Right-click enabled BGM track opens bgm-track-context-menu and deletes only that track.
    click_selector(&mut vcx, "bgm-track-bgm-en", MouseButton::Right);
    assert!(vcx.debug_bounds("bgm-track-context-menu").is_some());
    assert!(vcx.debug_bounds("ctx-bgm-track-remove").is_some());
    window
        .read_with(&vcx, |app, _| {
            assert!(matches!(
                app.active_context_menu(),
                Some(ContextMenuState::BgmTrack { ref track_id, .. }) if track_id == "bgm-en"
            ));
        })
        .unwrap();
    click_selector(&mut vcx, "ctx-bgm-track-remove", MouseButton::Left);
    window
        .read_with(&vcx, |app, _| {
            assert!(!app.desired_config.inputs.iter().any(|d| d.id == "bgm-en"));
            assert!(app.desired_config.inputs.iter().any(|d| d.id == "bgm-dis"));
            assert!(app.active_context_menu().is_none());
        })
        .unwrap();

    // 3. Right-click disabled BGM track also opens bgm-track-context-menu and deletes it.
    click_selector(&mut vcx, "bgm-track-bgm-dis", MouseButton::Right);
    assert!(vcx.debug_bounds("bgm-track-context-menu").is_some());
    click_selector(&mut vcx, "ctx-bgm-track-remove", MouseButton::Left);
    window
        .read_with(&vcx, |app, _| {
            assert!(!app.desired_config.inputs.iter().any(|d| d.id == "bgm-dis"));
            assert_eq!(app.desired_config.inputs.len(), 2);
        })
        .unwrap();

    // 4. SeSearch focused: Backspace only edits search query, never deletes BGM tracks.
    window
        .update(&mut vcx, |app, w, cx| {
            app.se_search_focused = true;
            app.se_search_query = "Del".to_string();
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
            assert_eq!(app.se_search_query, "De");
            assert_eq!(app.desired_config.inputs.len(), 2);
            app.se_search_focused = false;
            app.se_search_query.clear();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 5. Re-add a disabled track to confirm Tab never focuses/deletes it, while enabled tracks
    //    delete on unmodified Delete and Backspace.
    window
        .update(&mut vcx, |app, w, cx| {
            let mut next_cfg = app.desired_config.clone();
            next_cfg.inputs.push(make_bgm_input(
                "bgm-dis-tab",
                "Disabled Tab",
                "d.wav",
                false,
            ));
            if let Some(bridge) = app.bridge_mut() {
                bridge.commit(next_cfg).unwrap();
            }
            app.sync_desired_from_bridge();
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
            let before: Vec<String> = win
                .read_with(vcx, |app, _| {
                    app.desired_config
                        .inputs
                        .iter()
                        .map(|d| d.id.clone())
                        .collect()
                })
                .unwrap();
            vcx.simulate_keystrokes("tab");
            vcx.run_until_parked();
            vcx.simulate_event(KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            });
            vcx.run_until_parked();
            let after: Vec<String> = win
                .read_with(vcx, |app, _| {
                    app.desired_config
                        .inputs
                        .iter()
                        .map(|d| d.id.clone())
                        .collect()
                })
                .unwrap();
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
        .expect("expected an enabled bgm-track-* to be deleted on Delete");
    assert_ne!(deleted_first[0], "bgm-dis-tab");

    window
        .update(&mut vcx, |app, w, cx| {
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let deleted_second = tab_and_delete(&mut vcx, window, "backspace")
        .expect("expected the remaining enabled bgm-track-* to be deleted on Backspace");
    assert_ne!(deleted_second[0], "bgm-dis-tab");
    assert_ne!(deleted_second[0], deleted_first[0]);

    // Only the disabled track remains — Tab + Delete must never remove it.
    window
        .update(&mut vcx, |app, w, cx| {
            let ids: Vec<&str> = app
                .desired_config
                .inputs
                .iter()
                .map(|d| d.id.as_str())
                .collect();
            assert_eq!(ids, vec!["bgm-dis-tab"]);
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(tab_and_delete(&mut vcx, window, "delete").is_none());

    let _ = fs::remove_dir_all(&dir);
}
