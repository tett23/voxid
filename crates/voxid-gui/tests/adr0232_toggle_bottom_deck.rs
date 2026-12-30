//! GUI integration tests for root ADR 0232: the `BGM / SE` toolbar button shows and hides the
//! bottom deck without touching playback.
#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Bounds, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, Pixels, VisualTestContext,
    WindowHandle, px, size,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};
use voxid::engine::SeQueueStatusEntry;
use voxid::ui_state::CenterPaneMode;
use voxid_gui::app::{
    ContextMenuState, DeckPlayingSummary, NarrowReflowPane, SidebarTab, VoxidApp,
};
use voxid_gui::bridge::ConfigReloadOutcome;
use voxid_gui::ui::ia::{UiRegionId, region_density_budget};

static COUNTER: AtomicU64 = AtomicU64::new(0);

const DECK: &str = "bottom-bgm-se-deck";
const DIVIDER: &str = "deck-height-divider";
const TOGGLE: &str = "toggle-bottom-deck";
const STATUS: &str = "deck-playing-status";
const TOOLBAR_BUTTONS: [&str; 5] = [
    "mode-wf",
    "mode-ne",
    "toggle-eq-panel",
    TOGGLE,
    "mode-split",
];

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0232-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_test_wav(path: &Path, frames: usize) {
    let data_bytes = u32::try_from(frames * 8).unwrap();
    let mut bytes = voxid::recording::write_wav_header_bytes(data_bytes).to_vec();
    bytes.extend(std::iter::repeat_n(0.1_f32.to_le_bytes(), frames * 2).flatten());
    fs::write(path, bytes).unwrap();
}

/// One playable BGM track, one foley loop, and one SE pad on `f1`.
fn deck_config(dir: &Path) -> VoxidConfig {
    let wav = dir.join("tone.wav");
    write_test_wav(&wav, 48_000);
    let wav = wav.to_string_lossy().to_string();
    // Long enough to keep sounding for a whole test, even on a loaded machine.
    let se_wav = dir.join("long.wav");
    write_test_wav(&se_wav, 60 * 48_000);
    let mut cfg = VoxidConfig {
        inputs: vec![InputDevice::new("mic", "Mic")],
        outputs: vec![OutputDevice::new("main", "Main")],
        ..VoxidConfig::default()
    };
    deck_support::add_bgm_track(&mut cfg, "bgm-1", "BGM 1", wav.clone());
    deck_support::add_foley_track(&mut cfg, "foley-1", "Foley 1", wav.clone());
    let mut se_in = InputDevice::new("q-main", "SE Main");
    se_in.source_kind = InputSourceKind::SeQueue;
    cfg.inputs.push(se_in);
    cfg.se_queues = vec![SeQueueConfig {
        id: "q-main".to_string(),
        name: "Main SE".to_string(),
        max_queue_len: 8,
    }];
    cfg.se_buttons = vec![SeButtonConfig {
        id: "se-1".to_string(),
        label: "Chime".to_string(),
        queue_id: "q-main".to_string(),
        asset_path: se_wav.to_string_lossy().to_string(),
        shortcut: Some("f1".to_string()),
    }];
    cfg
}

fn open_window(
    cx: &mut gpui::TestAppContext,
    dir: &Path,
    (w, h): (f32, f32),
) -> (WindowHandle<VoxidApp>, VisualTestContext) {
    let (cfg_path, rt_dir) = (dir.join("config.toml"), dir.join("run"));
    let window = cx.open_window(size(px(w), px(h)), |_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    (window, vcx)
}

fn open_with(
    cx: &mut gpui::TestAppContext,
    dir: &Path,
    cfg: &VoxidConfig,
    viewport: (f32, f32),
) -> (WindowHandle<VoxidApp>, VisualTestContext) {
    deck_support::save_files(&dir.join("config.toml"), cfg);
    let (window, mut vcx) = open_window(cx, dir, viewport);
    // The player refuses files that it is still reading.
    update(&mut vcx, window, |app| app.finish_loading_audio_for_test());
    (window, vcx)
}

fn update<R>(
    vcx: &mut VisualTestContext,
    window: WindowHandle<VoxidApp>,
    f: impl FnOnce(&mut VoxidApp) -> R,
) -> R {
    let out = window
        .update(vcx, |app, _, cx| {
            cx.notify();
            f(app)
        })
        .unwrap();
    vcx.run_until_parked();
    out
}

/// Waits until an SE sounds: the audio thread takes the trigger at its next block, after the
/// answer to the trigger.
fn wait_for_se(app: &VoxidApp, context: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let statuses = app
            .bridge_for_test()
            .unwrap()
            .se_queue_status(None)
            .unwrap();
        if statuses.iter().any(|s| s.active + s.queued > 0) {
            return;
        }
        assert!(Instant::now() < deadline, "{context}: {statuses:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected selector `{selector}`"))
}

fn height(vcx: &mut VisualTestContext, selector: &'static str) -> f32 {
    f32::from(bounds(vcx, selector).size.height)
}

fn is_drawn(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    vcx.debug_bounds(selector).is_some()
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let pt = bounds(vcx, selector).center();
    vcx.simulate_click(pt, Modifiers::none());
    vcx.run_until_parked();
}

/// Presses and releases `key`; buttons act on the release.
fn press(vcx: &mut VisualTestContext, key: &'static str) {
    let keystroke = Keystroke::parse(key).unwrap();
    vcx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.simulate_event(KeyUpEvent { keystroke });
    vcx.run_until_parked();
}

fn a11y_tree(vcx: &mut VisualTestContext, window: WindowHandle<VoxidApp>) -> String {
    window
        .update(vcx, |_, window, _| window.debug_a11y_tree_json())
        .unwrap()
        .expect("a11y tree JSON should be available after activation")
}

/// Text of the innermost JSON object around the first occurrence of `needle`.
fn enclosing_object<'a>(json: &'a str, needle: &str) -> &'a str {
    let at = json
        .find(needle)
        .unwrap_or_else(|| panic!("no {needle} in {json}"));
    let edge = |chars: &mut dyn Iterator<Item = (usize, char)>, inward: char, outward: char| {
        let mut depth = 0_usize;
        for (i, c) in chars {
            if c == inward {
                depth += 1;
            } else if c == outward && depth == 0 {
                return i;
            } else if c == outward {
                depth -= 1;
            }
        }
        panic!("unbalanced JSON around {needle}")
    };
    let start = edge(&mut json[..at].char_indices().rev(), '}', '{');
    let end = at + edge(&mut json[at..].char_indices(), '{', '}');
    &json[start..=end]
}

#[gpui::test]
fn adr0232_i1_i2_a1_toggle_hides_deck_and_returns_height(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("height");
    let (window, mut vcx) = open_with(cx, &dir, &deck_config(&dir), (1360.0, 1100.0));
    update(&mut vcx, window, |app| {
        app.layout_mut_for_test()
            .edit_for_test(|c| c.show_eq_panel = false);
        app.state.center_pane_mode = CenterPaneMode::Waveform2D;
    });

    for deck_height in [96.0_f32, 148.0, 320.0] {
        update(&mut vcx, window, |app| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = deck_height)
        });
        let pane_open = height(&mut vcx, "waveform-scroll");
        let deck_open = height(&mut vcx, DECK);
        let divider = height(&mut vcx, DIVIDER);
        assert!((deck_open - deck_height).abs() < 0.5, "{deck_open}");

        click(&mut vcx, TOGGLE);
        assert!(!is_drawn(&mut vcx, DECK) && !is_drawn(&mut vcx, DIVIDER));
        let gained = height(&mut vcx, "waveform-scroll") - pane_open;
        assert!(
            (gained - (deck_open + divider)).abs() < 0.5,
            "gained {gained} at deck height {deck_height}"
        );
        update(&mut vcx, window, |app| {
            assert!(!app.layout().show_bottom_deck());
            assert_eq!(app.layout().deck_height_px(), deck_height);
        });

        click(&mut vcx, TOGGLE);
        assert!(is_drawn(&mut vcx, DIVIDER));
        assert!((height(&mut vcx, DECK) - deck_open).abs() < 0.5);
        assert!((height(&mut vcx, "waveform-scroll") - pane_open).abs() < 0.5);
    }

    // The visibility is saved and restored.
    click(&mut vcx, TOGGLE);
    update(&mut vcx, window, |app| app.flush_pending_save().unwrap());
    let saved = deck_support::saved_files(&dir.join("config.toml"));
    assert!(!saved.ui_layout.show_bottom_deck);
    let other = temp_dir("height-reopen");
    let (_, mut vcx) = open_with(cx, &other, &saved, (1360.0, 1100.0));
    assert!(!is_drawn(&mut vcx, DECK) && is_drawn(&mut vcx, TOGGLE));
}

#[gpui::test]
fn adr0232_i3_a1_toggle_keeps_playback_and_other_config(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("playback");
    let (window, mut vcx) = open_with(cx, &dir, &deck_config(&dir), (1360.0, 1000.0));
    update(&mut vcx, window, |app| {
        app.bgm_play();
        app.toggle_foley_loop("foley-1");
        assert!(app.trigger_se_button("se-1"));
        wait_for_se(app, "the pad must sound");
        // Sync the saved layout with the app so that only the visibility can differ below.
        app.set_ui_text_scale(1.1);
        assert_eq!(app.last_error, None);
        assert!(
            app.deck_playback().is_bgm_playing() && app.deck_playback().is_foley_playing("foley-1")
        );
    });
    let snapshot = |vcx: &mut VisualTestContext| {
        update(vcx, window, |app| {
            let mut cfg = app.desired_config.clone();
            let shown = cfg.ui_layout.show_bottom_deck;
            assert_eq!(shown, app.layout().show_bottom_deck());
            cfg.ui_layout.show_bottom_deck = true;
            // `queued` may drain into `active` between two reads; the sum of accepted work and the
            // rejected count may not grow.
            let se = app.bridge_for_test().unwrap().se_queue_status(None);
            let se = se.unwrap();
            (
                shown,
                cfg,
                app.deck_playback().is_bgm_playing(),
                app.deck_playback().is_foley_playing("foley-1"),
                app.layout().se_panel_collapsed(),
                se.iter().map(|s| s.rejected).sum::<usize>(),
                se.iter().any(|s| s.active + s.queued > 0),
            )
        })
    };
    let before = snapshot(&mut vcx);
    assert!(before.0 && before.6);
    click(&mut vcx, TOGGLE);
    let closed = snapshot(&mut vcx);
    assert!(!closed.0);
    click(&mut vcx, TOGGLE);
    let reopened = snapshot(&mut vcx);
    assert_eq!(
        (&before.1, before.2, &before.3, before.4, before.5, before.6),
        (&closed.1, closed.2, &closed.3, closed.4, closed.5, closed.6)
    );
    assert_eq!(before, reopened);
}

#[gpui::test]
fn adr0232_i5_a1_playing_status_lists_sounding_decks(cx: &mut gpui::TestAppContext) {
    for (bgm, foley, se, expected) in [
        (false, false, false, None),
        (true, false, false, Some("Playing: BGM")),
        (false, true, false, Some("Playing: Foley")),
        (false, false, true, Some("Playing: SE")),
        (true, true, false, Some("Playing: BGM, Foley")),
        (true, false, true, Some("Playing: BGM, SE")),
        (false, true, true, Some("Playing: Foley, SE")),
        (true, true, true, Some("Playing: BGM, Foley, SE")),
    ] {
        let summary = DeckPlayingSummary { bgm, foley, se };
        assert_eq!(summary.label().as_deref(), expected);
    }
    let queue = |active, queued| SeQueueStatusEntry {
        queue_id: "q".to_string(),
        name: "Q".to_string(),
        active,
        queued,
        capacity: 8,
        rejected: 3,
    };
    for (queues, expected) in [
        (vec![], false),
        (vec![queue(0, 0)], false),
        (vec![queue(0, 1)], true),
        (vec![queue(1, 0)], true),
        (vec![queue(0, 0), queue(1, 2)], true),
    ] {
        assert_eq!(DeckPlayingSummary::se_is_sounding(&queues), expected);
    }

    let dir = temp_dir("status");
    let (window, mut vcx) = open_with(cx, &dir, &deck_config(&dir), (1360.0, 1000.0));
    vcx.simulate_accessibility_activation();
    vcx.run_until_parked();
    click(&mut vcx, TOGGLE);
    assert!(!is_drawn(&mut vcx, STATUS), "nothing is playing");

    update(&mut vcx, window, |app| {
        app.bgm_play();
        app.toggle_foley_loop("foley-1");
    });
    let status = bounds(&mut vcx, STATUS);
    let toolbar = bounds(&mut vcx, "center-toolbar");
    assert!(status.left() >= bounds(&mut vcx, "mode-split").right());
    assert!(toolbar.right() - status.right() < px(20.0), "right end");
    let tree = a11y_tree(&mut vcx, window);
    assert!(tree.contains("Playing: BGM, Foley"), "{tree}");

    // Text and buttons stay inside the toolbar and apart at every width and scale.
    for scale in [1.0_f32, 2.0] {
        for width in [640.0_f32, 920.0, 1360.0] {
            vcx.simulate_resize(size(px(width), px(1000.0)));
            update(&mut vcx, window, |app| app.set_ui_text_scale(scale));
            let toolbar = bounds(&mut vcx, "center-toolbar");
            let items: Vec<_> = TOOLBAR_BUTTONS
                .into_iter()
                .chain([STATUS])
                .map(|id| (id, bounds(&mut vcx, id)))
                .collect();
            for (i, (id, b)) in items.iter().enumerate() {
                assert!(
                    b.left() >= toolbar.left()
                        && b.right() <= toolbar.right()
                        && b.top() >= toolbar.top()
                        && b.bottom() <= toolbar.bottom(),
                    "{id} {b:?} leaves {toolbar:?} at {width} x{scale}"
                );
                for (other, o) in &items[i + 1..] {
                    assert!(!b.intersects(o), "{id} meets {other} at {width} x{scale}");
                }
            }
        }
    }

    click(&mut vcx, TOGGLE);
    assert!(is_drawn(&mut vcx, DECK));
    assert!(!is_drawn(&mut vcx, STATUS), "the open deck shows PLAYING");
}

#[gpui::test]
fn adr0232_i6_a1_closing_releases_search_focus_and_menus(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("focus");
    let (window, mut vcx) = open_with(cx, &dir, &deck_config(&dir), (1360.0, 1000.0));

    for by_reload in [false, true] {
        update(&mut vcx, window, |app| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.show_bottom_deck = true);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = 320.0);
            app.clear_se_queue("q-main");
        });
        click(&mut vcx, "se-search-box");
        update(&mut vcx, window, |app| {
            assert!(app.deck().is_se_search_focused());
            assert!(app.open_context_menu(ContextMenuState::Overflow {
                menu_id: "se-queues-more-menu",
                x: 40.0,
                y: 200.0,
            }));
        });
        if by_reload {
            update(&mut vcx, window, |app| {
                let mut next = app.desired_config.clone();
                next.ui_layout.show_bottom_deck = false;
                assert_eq!(
                    app.apply_external_config_str_for_test(&next.to_toml_string().unwrap()),
                    ConfigReloadOutcome::Applied {
                        ui_layout_changed: true
                    }
                );
                assert!(!app.layout().show_bottom_deck() && !app.deck().is_se_search_focused());
                assert_eq!(app.active_context_menu(), None);
            });
        } else {
            click(&mut vcx, TOGGLE);
        }
        update(&mut vcx, window, |app| {
            assert!(!app.layout().show_bottom_deck() && !app.deck().is_se_search_focused());
            assert_eq!(app.active_context_menu(), None);
        });
        assert!(!is_drawn(&mut vcx, DECK));

        press(&mut vcx, "f1");
        update(&mut vcx, window, |app| {
            assert_eq!(app.deck().se_search_text(), "");
            wait_for_se(
                app,
                &format!("the shortcut must sound (by_reload = {by_reload})"),
            );
        });
        // Bring the saved layout back to open for the next round.
        click(&mut vcx, TOGGLE);
    }
}

#[gpui::test]
fn adr0232_i7_a1_successful_add_reveals_deck(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("reveal");
    let cfg = deck_config(&dir);
    let broken = dir.join("broken.wav");
    fs::write(&broken, b"not audio").unwrap();
    let asset = |id: &str, path: &Path, category| AudioAssetEntry {
        id: id.to_string(),
        name: id.to_string(),
        path: path.to_string_lossy().to_string(),
        category,
        is_manual: true,
    };
    let good = dir.join("tone.wav");
    let (window, mut vcx) = open_with(cx, &dir, &cfg, (1360.0, 1200.0));
    update(&mut vcx, window, |app| {
        app.layout_mut_for_test()
            .select_sidebar_tab(SidebarTab::Assets);
        app.assets_mut_for_test().catalog_mut_for_test().entries = vec![
            asset("bad-bgm", &broken, AudioAssetCategory::Bgm),
            asset("bad-rec", &broken, AudioAssetCategory::Recorded),
            asset("bad-sfx", &broken, AudioAssetCategory::Sfx),
            asset("bgm", &good, AudioAssetCategory::Bgm),
            asset("rec", &good, AudioAssetCategory::Recorded),
            asset("sfx", &good, AudioAssetCategory::Sfx),
        ];
    });
    let close = |vcx: &mut VisualTestContext| {
        update(vcx, window, |app| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.show_bottom_deck = false);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.se_panel_collapsed = true);
            app.last_error = None;
        });
    };
    let wait = |vcx: &mut VisualTestContext| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while update(vcx, window, |app| {
            let _ = app.tick_loading();
            app.is_deck_add_in_progress()
        }) {
            assert!(std::time::Instant::now() < deadline, "SE pad add timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };

    for (button, succeeds, is_se) in [
        ("asset-add-bad-bgm", false, false),
        ("asset-add-bad-rec", false, false),
        ("asset-add-bad-sfx", false, true),
        ("asset-add-se-bad-sfx", false, true),
        ("asset-add-bgm", true, false),
        ("asset-add-rec", true, false),
        ("asset-add-sfx", true, true),
        ("asset-add-se-sfx", true, true),
    ] {
        close(&mut vcx);
        click(&mut vcx, button);
        wait(&mut vcx);
        update(&mut vcx, window, |app| {
            assert_eq!(app.last_error.is_none(), succeeds, "{button}");
            assert_eq!(app.layout().show_bottom_deck(), succeeds, "{button}");
            assert_eq!(
                app.layout().se_panel_collapsed(),
                !(succeeds && is_se),
                "{button}"
            );
            if succeeds {
                assert!(app.desired_config.ui_layout.show_bottom_deck, "{button}");
            }
        });
        assert_eq!(is_drawn(&mut vcx, DECK), succeeds, "{button}");
    }

    // `+ Add SE Queue` on the deck reveals it, while the input picker leaves it closed.
    close(&mut vcx);
    update(&mut vcx, window, |app| {
        app.add_se_queue_from_picker(None, Some("Picked"));
        assert_eq!(app.last_error, None);
        assert!(!app.layout().show_bottom_deck());
        app.add_se_queue_from_deck();
        assert_eq!(app.last_error, None);
        assert!(app.layout().show_bottom_deck() && !app.layout().se_panel_collapsed());
    });
}

#[gpui::test]
fn adr0232_i4_a1_missing_config_file_starts_closed(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("first-run");
    let (window, mut vcx) = open_window(cx, &dir, (1360.0, 1000.0));
    assert!(!is_drawn(&mut vcx, DECK) && !is_drawn(&mut vcx, DIVIDER));
    assert!(is_drawn(&mut vcx, TOGGLE));
    update(&mut vcx, window, |app| {
        assert!(app.bridge_for_test().is_some(), "{:?}", app.last_error);
        assert!(!app.layout().show_bottom_deck());
    });
    assert!(!dir.join("config.toml").exists());

    // An existing file without the key keeps the deck open.
    let dir = temp_dir("existing");
    fs::write(dir.join("config.toml"), "schema_version = 1\n").unwrap();
    let (_, mut vcx) = open_window(cx, &dir, (1360.0, 1000.0));
    assert!(is_drawn(&mut vcx, DECK) && is_drawn(&mut vcx, DIVIDER));
}

#[gpui::test]
fn adr0232_i1_i8_a1_single_pane_tab_ignores_visibility(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("narrow");
    let mut cfg = deck_config(&dir);
    cfg.ui_layout.show_bottom_deck = false;
    let (window, mut vcx) = open_with(cx, &dir, &cfg, (639.0, 1000.0));
    for visible in [false, true] {
        vcx.simulate_resize(size(px(639.0), px(1000.0)));
        update(&mut vcx, window, |app| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.show_bottom_deck = visible);
            app.bgm_play();
            app.layout_mut_for_test()
                .select_narrow_pane(NarrowReflowPane::Workspace);
        });
        assert!(is_drawn(&mut vcx, "center-toolbar"));
        assert!(!is_drawn(&mut vcx, TOGGLE) && !is_drawn(&mut vcx, STATUS));
        click(&mut vcx, "narrow-tab-deck");
        assert!(is_drawn(&mut vcx, DECK));
        update(&mut vcx, window, |app| {
            assert_eq!(app.layout().show_bottom_deck(), visible)
        });

        vcx.simulate_resize(size(px(640.0), px(1000.0)));
        update(&mut vcx, window, |_| {});
        assert_eq!(is_drawn(&mut vcx, DECK), visible);
        assert_eq!(is_drawn(&mut vcx, DIVIDER), visible);
        assert_eq!(is_drawn(&mut vcx, STATUS), !visible);
        assert!(is_drawn(&mut vcx, TOGGLE));
    }
}

#[gpui::test]
fn adr0232_i9_a1_toolbar_order_and_budget(cx: &mut gpui::TestAppContext) {
    let budget = region_density_budget(UiRegionId::CenterToolbar);
    assert_eq!(budget.max_always_visible_controls, 5);
    assert_eq!(budget.max_abnormal_bonus + budget.max_selection_bonus, 0);

    let dir = temp_dir("order");
    let (_, mut vcx) = open_with(cx, &dir, &deck_config(&dir), (1360.0, 1000.0));
    let lefts = TOOLBAR_BUTTONS.map(|id| f32::from(bounds(&mut vcx, id).left()));
    assert!(lefts.is_sorted(), "{lefts:?}");
}

#[gpui::test]
fn adr0232_i10_a1_toggle_state_is_exposed_to_accessibility(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a11y");
    let (window, mut vcx) = open_with(cx, &dir, &deck_config(&dir), (1360.0, 1000.0));
    vcx.simulate_accessibility_activation();
    vcx.run_until_parked();

    // The click leaves the focus on the button, so Space and Enter work from there.
    for step in ["", "click", "space", "enter"] {
        match step {
            "" => {}
            "click" => click(&mut vcx, TOGGLE),
            key => press(&mut vcx, key),
        }
        let shown = update(&mut vcx, window, |app| app.layout().show_bottom_deck());
        assert_eq!(shown, matches!(step, "" | "space"), "after `{step}`");
        let tree = a11y_tree(&mut vcx, window);
        let node = enclosing_object(&tree, "\"BGM / SE\"").to_lowercase();
        assert!(node.contains("toggled"), "{node}");
        assert_eq!(node.contains("true"), shown, "after `{step}`: {node}");
    }
}
