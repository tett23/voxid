//! GUI integration tests for root ADR 0208: SE pad removal context menu, keyboard delete
//! alternative, header budget preservation, undo/persistence, and 0-frame SE asset rejection.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AppContext as _, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    VisualTestContext,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};
use voxid::fs::{load_config, save_config};
use voxid::recording::write_wav_header_bytes;
use voxid_gui::app::{ContextMenuState, SE_COMPACT_LIST_THRESHOLD, VoxidApp};
use voxid_gui::state_actions::{StateAction, reduce};
use voxid_gui::ui::ia::{UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0208-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_se_config(buttons: Vec<SeButtonConfig>, disable_second_queue: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut q_en = InputDevice::new("q-en", "Queue Enabled");
    q_en.source_kind = InputSourceKind::SeQueue;
    let mut q_dis = InputDevice::new("q-dis", "Queue Disabled");
    q_dis.source_kind = InputSourceKind::SeQueue;
    q_dis.enabled = !disable_second_queue;
    cfg.inputs = vec![q_en, q_dis];
    cfg.outputs = vec![OutputDevice::new("main", "Main")];
    cfg.se_queues = vec![
        SeQueueConfig {
            id: "q-en".to_string(),
            name: "Enabled SE".to_string(),
            max_queue_len: 8,
        },
        SeQueueConfig {
            id: "q-dis".to_string(),
            name: "Disabled SE".to_string(),
            max_queue_len: 8,
        },
    ];
    cfg.se_buttons = buttons;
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
fn adr0208_i2_a1_bridge_rejects_zero_frame_se_asset_and_sets_last_error(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("zse");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let zero_wav = dir.join("empty-se.wav");
    fs::write(&zero_wav, write_wav_header_bytes(0)).unwrap();

    save_config(&cfg_path, &sample_se_config(Vec::new(), false)).unwrap();

    let app = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(ctx, cfg_path.clone(), rt_dir.clone())
    });

    let entry = AudioAssetEntry {
        id: "empty-se".to_string(),
        name: "Empty SE".to_string(),
        path: zero_wav.display().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: true,
    };

    app.update(cx, |this, _| {
        let last_err = this.last_error.clone();
        let err = this
            .bridge_mut()
            .unwrap_or_else(|| panic!("expected bridge to initialize, last_error={last_err:?}"))
            .add_se_button_from_asset(&entry, Some("q-en"))
            .expect_err("bridge must reject 0-frame SE asset");
        let msg = err.to_string().to_ascii_lowercase();
        assert!(msg.contains("0 frames"), "unexpected bridge error: {err}");
        assert!(
            this.bridge().unwrap().config().se_buttons.is_empty(),
            "se_buttons must remain unchanged"
        );

        this.add_asset_as_se_button(&entry);
        let last_err = this
            .last_error
            .as_deref()
            .expect("add_asset_as_se_button must populate last_error");
        assert!(
            last_err.to_ascii_lowercase().contains("0 frames"),
            "unexpected last_error: {last_err}"
        );
        assert!(this.desired_config.se_buttons.is_empty());
    });

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0208_i4_a2_remove_se_button_action_supports_undo_and_persistence(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("up");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let cfg = sample_se_config(
        vec![
            SeButtonConfig {
                id: "se-1".to_string(),
                label: "One".to_string(),
                queue_id: "q-en".to_string(),
                asset_path: "one.wav".to_string(),
                shortcut: None,
            },
            SeButtonConfig {
                id: "se-2".to_string(),
                label: "Two".to_string(),
                queue_id: "q-en".to_string(),
                asset_path: "two.wav".to_string(),
                shortcut: None,
            },
        ],
        false,
    );
    save_config(&cfg_path, &cfg).unwrap();

    // Pure reducer rejects missing SE button ID.
    let err = reduce(
        &cfg,
        StateAction::RemoveSeButton {
            id: "missing".to_string(),
        },
    )
    .expect_err("reduce must reject missing SE button");
    assert!(
        err.to_string().contains("missing"),
        "unexpected reducer error: {err}"
    );

    let app = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(ctx, cfg_path.clone(), rt_dir.clone())
    });

    app.update(cx, |this, _| {
        assert!(!this.remove_se_button("non-existent"));
        assert!(this.last_error.is_some());
        assert_eq!(this.desired_config.se_buttons.len(), 2);

        assert!(this.remove_se_button("se-1"));
        assert_eq!(this.desired_config.se_buttons.len(), 1);
        assert_eq!(this.desired_config.se_buttons[0].id, "se-2");
        assert!(
            this.has_pending_save(),
            "remove_se_button must mark config dirty for debounced save"
        );
        this.flush_pending_save().unwrap();
    });

    let persisted = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(persisted.se_buttons.len(), 1);
    assert_eq!(persisted.se_buttons[0].id, "se-2");
    assert_eq!(persisted.se_queues.len(), 2);

    app.update(cx, |this, _| {
        assert!(this.undo_config());
        assert_eq!(this.desired_config.se_buttons.len(), 2);
        assert!(
            this.desired_config
                .se_buttons
                .iter()
                .any(|b| b.id == "se-1")
        );
    });

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0208_i5_a3_se_pad_context_menu_and_keyboard_delete_preserve_header_budget(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("ck");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let cfg = sample_se_config(
        vec![
            SeButtonConfig {
                id: "se-en".to_string(),
                label: "Enabled Pad".to_string(),
                queue_id: "q-en".to_string(),
                asset_path: "en.wav".to_string(),
                shortcut: None,
            },
            SeButtonConfig {
                id: "se-dis".to_string(),
                label: "Disabled Pad".to_string(),
                queue_id: "q-dis".to_string(),
                asset_path: "dis.wav".to_string(),
                shortcut: None,
            },
            SeButtonConfig {
                id: "se-del".to_string(),
                label: "Del Pad".to_string(),
                queue_id: "q-en".to_string(),
                asset_path: "del.wav".to_string(),
                shortcut: None,
            },
            SeButtonConfig {
                id: "se-bs".to_string(),
                label: "Bs Pad".to_string(),
                queue_id: "q-en".to_string(),
                asset_path: "bs.wav".to_string(),
                shortcut: None,
            },
        ],
        true,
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
    // Expand the bottom deck within its allowed [96, 320] range so the 2-queue status row and SE pads are both visible.
    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. SeQueuesHeader stays within its density budget (<= 2 always-visible controls).
    let header_candidates = [
        "se-panel-collapse",
        "se-queues-more-trigger",
        "se-bridge-status",
        "se-deck-add-queue",
    ];
    let visible_header_controls = header_candidates
        .iter()
        .filter(|sel| vcx.debug_bounds(sel).is_some())
        .count();
    assert!(
        visible_header_controls
            <= region_density_budget(UiRegionId::SeQueuesHeader).max_always_visible_controls,
        "SeQueuesHeader exceeded budget: {visible_header_controls}"
    );

    // 2. Right-click enabled pad opens se-pad-context-menu and removes it via ctx-se-pad-remove.
    click_selector(&mut vcx, "se-pad-se-en", MouseButton::Right);
    assert!(
        vcx.debug_bounds("se-pad-context-menu").is_some(),
        "se-pad-context-menu missing; ctx={:?}, overlay={:?}, deck_h={:?}, deck={:?}, card={:?}, list={:?}, pad={:?}, toolbar={:?}, status={:?}, header={:?}",
        window
            .read_with(&vcx, |a, _| a.active_context_menu())
            .unwrap(),
        window
            .read_with(&vcx, |a, _| a.active_overlay_kind())
            .unwrap(),
        window
            .read_with(&vcx, |a, _| a.layout().deck_height_px())
            .unwrap(),
        vcx.debug_bounds("bottom-bgm-se-deck"),
        vcx.debug_bounds("se-queues-card"),
        vcx.debug_bounds("se-pad-list"),
        vcx.debug_bounds("se-pad-se-en"),
        vcx.debug_bounds("se-pads-toolbar"),
        vcx.debug_bounds("se-queues-status-row"),
        vcx.debug_bounds("se-queues-header"),
    );
    assert!(vcx.debug_bounds("ctx-se-pad-remove").is_some());
    window
        .read_with(&vcx, |app, _| {
            assert!(matches!(
                app.active_context_menu(),
                Some(ContextMenuState::SePad { ref button_id, .. }) if button_id == "se-en"
            ));
        })
        .unwrap();
    click_selector(&mut vcx, "ctx-se-pad-remove", MouseButton::Left);
    window
        .read_with(&vcx, |app, _| {
            assert!(
                !app.desired_config
                    .se_buttons
                    .iter()
                    .any(|b| b.id == "se-en")
            );
            assert!(app.active_context_menu().is_none());
        })
        .unwrap();

    // 3. Right-click disabled pad also opens se-pad-context-menu and deletes it.
    click_selector(&mut vcx, "se-pad-se-dis", MouseButton::Right);
    assert!(vcx.debug_bounds("se-pad-context-menu").is_some());
    click_selector(&mut vcx, "ctx-se-pad-remove", MouseButton::Left);
    window
        .read_with(&vcx, |app, _| {
            assert!(
                !app.desired_config
                    .se_buttons
                    .iter()
                    .any(|b| b.id == "se-dis")
            );
        })
        .unwrap();

    // 4. SeSearch focused: Backspace only edits search text, never deletes SE pads.
    click_selector(&mut vcx, "se-search-box", MouseButton::Left);
    window
        .update(&mut vcx, |app, _, cx| {
            if !app.deck().is_se_search_focused() {
                app.deck_mut_for_test().toggle_se_search();
            }
            app.deck_mut_for_test().type_se_search_text("Del");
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
            assert_eq!(app.desired_config.se_buttons.len(), 2);
            app.deck_mut_for_test().end_se_search();
            app.deck_mut_for_test().clear_se_search_text();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 5. Tab-focusing standard-mode SE pads allows Delete and Backspace removal.
    let tab_and_delete = |vcx: &mut VisualTestContext,
                          win: gpui::WindowHandle<VoxidApp>,
                          target_id: &str,
                          key: &'static str| {
        for _ in 0..120 {
            vcx.simulate_keystrokes("tab");
            vcx.run_until_parked();
            let before = win
                .read_with(vcx, |app, _| app.desired_config.se_buttons.len())
                .unwrap();
            vcx.simulate_event(KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            });
            vcx.run_until_parked();
            let (after, still_present) = win
                .read_with(vcx, |app, _| {
                    (
                        app.desired_config.se_buttons.len(),
                        app.desired_config
                            .se_buttons
                            .iter()
                            .any(|b| b.id == target_id),
                    )
                })
                .unwrap();
            if after < before {
                assert!(
                    !still_present,
                    "expected `{target_id}` to be deleted on `{key}`"
                );
                assert_eq!(
                    after,
                    before - 1,
                    "only the single focused SE pad must be deleted"
                );
                return true;
            }
        }
        false
    };

    window
        .update(&mut vcx, |app, w, cx| {
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    // In normalized config order, "se-bs" comes before "se-del".
    assert!(
        tab_and_delete(&mut vcx, window, "se-bs", "delete"),
        "expected standard-mode se-pad-se-bs to be reachable via Tab and deleted with Delete"
    );

    window
        .update(&mut vcx, |app, w, cx| {
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(
        tab_and_delete(&mut vcx, window, "se-del", "backspace"),
        "expected standard-mode se-pad-se-del to be reachable via Tab and deleted with Backspace"
    );
    window
        .read_with(&vcx, |app, _| {
            assert!(app.desired_config.se_buttons.is_empty());
        })
        .unwrap();

    // 6. Compact mode (> 32 buttons): Tab-focused pad deletes on Delete.
    let compact_dir = temp_dir("ckc");
    let compact_cfg_path = compact_dir.join("config.toml");
    let compact_rt_dir = compact_dir.join("run");
    let compact_buttons: Vec<SeButtonConfig> = (0..=SE_COMPACT_LIST_THRESHOLD)
        .map(|i| SeButtonConfig {
            id: format!("c-{i:03}"),
            label: format!("C {i:03}"),
            queue_id: "q-en".to_string(),
            asset_path: format!("c_{i:03}.wav"),
            shortcut: None,
        })
        .collect();
    save_config(&compact_cfg_path, &sample_se_config(compact_buttons, false)).unwrap();
    let compact_window = cx.open_window(
        gpui::size(gpui::px(1360.0), gpui::px(1100.0)),
        |_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(
                cx,
                compact_cfg_path.clone(),
                compact_rt_dir.clone(),
            )
        },
    );
    let mut compact_vcx = VisualTestContext::from_window(compact_window.into(), cx);
    compact_vcx.run_until_parked();
    compact_window
        .update(&mut compact_vcx, |app, w, cx| {
            assert!(app.is_se_compact_mode());
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 260.0);
            w.focus(&app.root_focus, cx);
            cx.notify();
        })
        .unwrap();
    compact_vcx.run_until_parked();
    assert!(
        tab_and_delete(&mut compact_vcx, compact_window, "c-000", "delete"),
        "expected compact-mode se-pad-c-000 to be reachable via Tab and deleted with Delete"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&compact_dir);
}
