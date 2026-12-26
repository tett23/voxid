//! root ADR 0240: behavior of the asset library and the decks that moving their state out of
//! `VoxidApp` must keep.

#![cfg(not(target_family = "wasm"))]

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, TestAppContext, VisualTestContext, WindowHandle, px, size,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};
use voxid::fs::save_config;
use voxid::recording::write_wav_header_bytes;
use voxid_gui::app::{DeckAddTarget, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx240l-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Two SE queues with 60 buttons each, so that the SE card is paged.
fn config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    for queue in ["q-a", "q-b"] {
        let mut input = InputDevice::new(queue, queue);
        input.source_kind = InputSourceKind::SeQueue;
        cfg.inputs.push(input);
        cfg.se_queues.push(SeQueueConfig {
            id: queue.to_string(),
            name: queue.to_string(),
            max_queue_len: 8,
        });
        cfg.se_buttons.extend((0..60).map(|i| SeButtonConfig {
            id: format!("{queue}-se-{i:02}"),
            label: format!("Pad {i:02}"),
            queue_id: queue.to_string(),
            asset_path: "missing.wav".to_string(),
            shortcut: None,
        }));
    }
    cfg
}

fn new_app(cx: &mut TestAppContext, dir: &Path, cfg: &VoxidConfig) -> Entity<VoxidApp> {
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, cfg).unwrap();
    cx.new(|cx| {
        let app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.join("rt"));
        assert!(app.bridge().is_some(), "attached: {:?}", app.last_error);
        app
    })
}

fn asset(dir: &Path, name: &str, frames: u32) -> AudioAssetEntry {
    let path = dir.join(format!("{name}.wav"));
    let mut bytes = write_wav_header_bytes(frames * 8).to_vec();
    bytes.extend((0..frames * 2).flat_map(|_| 0.2_f32.to_le_bytes()));
    fs::write(&path, bytes).unwrap();
    AudioAssetEntry {
        id: name.to_string(),
        name: name.to_string(),
        path: path.display().to_string(),
        category: AudioAssetCategory::Sfx,
        is_manual: true,
    }
}

fn wait_until(app: &mut VoxidApp, what: &str, done: impl Fn(&VoxidApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(app) {
        assert!(Instant::now() < deadline, "timed out: {what}");
        let _ = app.tick_loading();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn adr0240_restarted_scan_replaces_the_loading_operation(cx: &mut TestAppContext) {
    let dir = temp_dir("scan");
    let app = new_app(cx, &dir, &VoxidConfig::default());
    app.update(cx, |app, _| {
        wait_until(app, "startup work", |app| {
            app.state.loading_tracker.active_count() == 0
        });
        app.start_asset_scan();
        assert!(app.assets().is_scanning());
        app.start_asset_scan();
        assert!(app.assets().is_scanning());
        assert_eq!(app.state.loading_tracker.active_count(), 1);
        wait_until(app, "scan", |app| !app.assets().is_scanning());
        assert_eq!(app.state.loading_tracker.active_count(), 0);
        assert!(!app.poll_asset_scan(), "nothing is left to receive");
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_import_reports_skipped_files_and_clears_the_error(cx: &mut TestAppContext) {
    let dir = temp_dir("import");
    let app = new_app(cx, &dir, &VoxidConfig::default());
    app.update(cx, |app, _| {
        wait_until(app, "startup work", |app| {
            app.state.loading_tracker.active_count() == 0
        });
        app.start_external_asset_import(None, vec![dir.join("absent.wav")]);
        assert!(app.assets().is_importing());
        app.last_error = Some("old".to_string());
        wait_until(app, "import", |app| !app.assets().is_importing());
        let status = app.assets().import_status().unwrap().to_string();
        assert!(status.contains("absent.wav"), "{status}");
        assert_eq!(app.last_error, None);
        assert_eq!(app.state.loading_tracker.active_count(), 0);

        // No paths: nothing starts, and the message of the last import stays.
        app.start_external_asset_import(None, Vec::new());
        assert!(!app.assets().is_importing());
        assert_eq!(app.assets().import_status(), Some(status.as_str()));

        // No engine: the message goes away and no operation is left.
        app.detach_bridge_for_test();
        app.start_external_asset_import(None, vec![dir.join("absent.wav")]);
        assert!(!app.assets().is_importing());
        assert_eq!(app.assets().import_status(), None);
        assert_eq!(app.state.loading_tracker.active_count(), 0);
        assert!(!app.poll_external_asset_import());
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

fn se_pad(queue: Option<&str>) -> DeckAddTarget {
    DeckAddTarget::SePad {
        preferred_queue_id: queue.map(str::to_string),
    }
}

#[gpui::test]
fn adr0240_failed_se_addition_continues_with_the_next_one(cx: &mut TestAppContext) {
    let dir = temp_dir("se-add");
    let mut cfg = config();
    cfg.se_buttons.clear();
    let app = new_app(cx, &dir, &cfg);
    let empty = asset(&dir, "empty", 0);
    let good = asset(&dir, "good", 256);
    app.update(cx, |app, _| {
        wait_until(app, "startup work", |app| {
            app.state.loading_tracker.active_count() == 0
        });
        app.start_add_asset(&empty, se_pad(Some("q-a")));
        app.start_add_asset(&good, se_pad(Some("q-b")));
        // The same file for another queue is not a duplicate.
        app.start_add_asset(&good, se_pad(Some("q-a")));
        app.start_add_asset(&good, se_pad(Some("q-a")));
        assert_eq!(app.state.loading_tracker.active_count(), 1);
        wait_until(app, "additions", |app| !app.is_deck_add_in_progress());
        app.finish_loading_audio_for_test();
        let mut queues: Vec<_> = app
            .desired_config
            .se_buttons
            .iter()
            .map(|button| button.queue_id.as_str())
            .collect();
        queues.sort_unstable();
        assert_eq!(queues, ["q-a", "q-b"]);
        assert_eq!(app.last_error, None, "the last addition succeeded");
        assert_eq!(app.state.loading_tracker.active_count(), 0);

        app.start_add_asset(&empty, se_pad(None));
        wait_until(app, "failing addition", |app| {
            !app.is_deck_add_in_progress()
        });
        assert!(app.last_error.is_some());
        assert_eq!(app.desired_config.se_buttons.len(), 2);
        assert_eq!(app.state.loading_tracker.active_count(), 0);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let position = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("`{selector}` is not rendered"))
        .center();
    vcx.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        position,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();
}

fn press(vcx: &mut VisualTestContext, key: &'static str) {
    let mut keystroke = Keystroke::parse(key).unwrap();
    if key.chars().count() == 1 {
        keystroke.key_char = Some(key.to_string());
    }
    vcx.simulate_event(KeyDownEvent {
        keystroke,
        is_held: false,
        prefer_character_input: false,
    });
    vcx.run_until_parked();
}

/// Search text, whether it has the focus, the page index, and the selected queue.
fn se_view(
    vcx: &VisualTestContext,
    window: WindowHandle<VoxidApp>,
) -> (String, bool, usize, Option<String>) {
    window
        .read_with(vcx, |app, _| {
            (
                app.deck().se_search_text().to_string(),
                app.deck().is_se_search_focused(),
                app.deck().se_page_index(),
                app.layout().se_selected_queue_id().map(str::to_string),
            )
        })
        .unwrap()
}

#[gpui::test]
fn adr0240_se_search_and_queue_selection_return_to_the_first_page(cx: &mut TestAppContext) {
    let dir = temp_dir("se-page");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &config()).unwrap();
    let rt_dir = dir.join("rt");
    let window = cx.open_window(size(px(1600.0), px(1100.0)), |_, cx| {
        let mut app = VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir);
        app.layout_mut_for_test()
            .edit_for_test(|c| c.deck_height_px = 420.0);
        app
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let view = |query: &str, focused, page, queue: Option<&str>| {
        (query.to_string(), focused, page, queue.map(str::to_string))
    };

    click(&mut vcx, "se-page-prev");
    assert_eq!(se_view(&vcx, window), view("", false, 0, None));
    for _ in 0..12 {
        click(&mut vcx, "se-page-next");
    }
    let last = window
        .read_with(&vcx, |app, _| app.visible_se_buttons().2 - 1)
        .unwrap();
    assert!(last > 1);
    assert_eq!(se_view(&vcx, window), view("", false, last, None));
    click(&mut vcx, "se-page-prev");
    assert_eq!(se_view(&vcx, window), view("", false, last - 1, None));

    click(&mut vcx, "se-q-q-b");
    assert_eq!(se_view(&vcx, window), view("", false, 0, Some("q-b")));
    click(&mut vcx, "se-page-next");
    click(&mut vcx, "se-filter-all");
    assert_eq!(se_view(&vcx, window), view("", false, 0, None));

    click(&mut vcx, "se-page-next");
    click(&mut vcx, "se-search-box");
    assert_eq!(se_view(&vcx, window), view("", true, 1, None));
    press(&mut vcx, "p");
    assert_eq!(se_view(&vcx, window), view("p", true, 0, None));
    click(&mut vcx, "se-page-next");
    press(&mut vcx, "cmd-a");
    assert_eq!(se_view(&vcx, window), view("p", true, 1, None));
    press(&mut vcx, "backspace");
    assert_eq!(se_view(&vcx, window), view("", true, 0, None));

    press(&mut vcx, "a");
    click(&mut vcx, "se-page-next");
    click(&mut vcx, "se-search-clear");
    assert_eq!(se_view(&vcx, window), view("", true, 0, None));

    click(&mut vcx, "se-q-q-a");
    press(&mut vcx, "z");
    press(&mut vcx, "z");
    click(&mut vcx, "se-filter-reset");
    assert_eq!(se_view(&vcx, window), view("", true, 0, None));
    click(&mut vcx, "se-search-box");
    assert_eq!(se_view(&vcx, window), view("", false, 0, None));
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0240_bgm_settings_change_only_with_an_engine(cx: &mut TestAppContext) {
    use voxid::config::BgmTransitionMode;

    let dir = temp_dir("bgm");
    let mut cfg = VoxidConfig::default();
    deck_support::add_bgm_track(&mut cfg, "a", "A", "a.wav");
    deck_support::add_bgm_track(&mut cfg, "b", "B", "b.wav");
    let app = new_app(cx, &dir, &cfg);
    app.update(cx, |app, _| {
        app.bgm_switch_track("b");
        app.bgm_switch_track("unknown");
        assert_eq!(app.deck().selected_bgm_track(), Some("b"));
        app.bgm_set_fade_seconds(99.0);
        assert_eq!(app.desired_config.bgm_deck.fade_seconds, 10.0);

        app.detach_bridge_for_test();
        app.bgm_switch_track("a");
        app.bgm_set_transition_mode(BgmTransitionMode::Instant);
        app.bgm_set_fade_seconds(1.0);
        assert_eq!(app.deck().selected_bgm_track(), Some("b"));
        assert_eq!(
            app.desired_config.bgm_deck.transition_mode,
            BgmTransitionMode::Fade
        );
        assert_eq!(app.desired_config.bgm_deck.fade_seconds, 10.0);
    });
    drop(app);
    let _ = fs::remove_dir_all(&dir);
}
