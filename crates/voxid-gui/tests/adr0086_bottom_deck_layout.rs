//! Integration tests for ADR 0086: bottom BGM/SE deck two-column mockup card layout,
//! narrow-width wrapping, Stream Deck Bridge status, always-visible SE search box,
//! collapsible SE panel, and `deck-height-divider` drag preservation.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, VisualTestContext, point,
    px, size,
};
use voxid::config::{
    AudioFileSourceConfig, DECK_HEIGHT_MAX_PX, DECK_HEIGHT_MIN_PX, InputDevice, InputSourceKind,
    LocalBridgeConfig, OutputDevice, SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;
use voxid_gui::ui::tokens::{SE_SEARCH_BOX_MIN_WIDTH_PX, WCAG_TARGET_MIN_PX};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v86-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"));
    let center = bounds.center();
    vcx.simulate_event(MouseDownEvent {
        position: center,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        position: center,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();
}

fn allocate_ephemeral_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().unwrap().port()
}

fn rich_deck_config(se_button_count: usize, bridge_enabled: bool) -> VoxidConfig {
    let mut bgm1 = InputDevice::new("bgm-1", "Chill Lo-Fi");
    bgm1.source_kind = InputSourceKind::LoopAudio;
    bgm1.audio_file = Some(AudioFileSourceConfig {
        path: "bgm1.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    let mut bgm2 = InputDevice::new("bgm-2", "Battle Theme");
    bgm2.source_kind = InputSourceKind::LoopAudio;
    bgm2.audio_file = Some(AudioFileSourceConfig {
        path: "bgm2.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    let mut inputs = vec![bgm1, bgm2];
    let se_queues = vec![
        SeQueueConfig {
            id: "q-jingle".to_string(),
            name: "Jingles".to_string(),
            max_queue_len: 16,
        },
        SeQueueConfig {
            id: "q-react".to_string(),
            name: "Reactions".to_string(),
            max_queue_len: 16,
        },
        SeQueueConfig {
            id: "q-foley".to_string(),
            name: "Foley".to_string(),
            max_queue_len: 16,
        },
    ];
    for q in &se_queues {
        let mut input = InputDevice::new(&q.id, &q.name);
        input.source_kind = InputSourceKind::SeQueue;
        inputs.push(input);
    }
    let mut oneshot = InputDevice::new("os-1", "Clap");
    oneshot.source_kind = InputSourceKind::OneShotAudio;
    oneshot.audio_file = Some(AudioFileSourceConfig {
        path: "foley1.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    inputs.push(oneshot);

    let se_buttons = (0..se_button_count)
        .map(|i| SeButtonConfig {
            id: format!("se-{i:03}"),
            label: format!("SFX {i:03}"),
            queue_id: se_queues[i % se_queues.len()].id.clone(),
            asset_path: format!("sfx_{i:03}.wav"),
            shortcut: if i < 9 {
                Some(format!("{}", i + 1))
            } else {
                None
            },
        })
        .collect();

    VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        inputs,
        se_queues,
        se_buttons,
        local_bridge: LocalBridgeConfig {
            enabled: bridge_enabled,
            port: if bridge_enabled {
                allocate_ephemeral_port()
            } else {
                voxid::config::DEFAULT_LOCAL_BRIDGE_PORT
            },
            auth_token: None,
        },
        ..VoxidConfig::default()
    }
}

#[gpui::test]
fn adr0086_i1_i2_a1_a2_two_column_geometry_and_narrow_wrap_in_gpui(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("wrap");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &rich_deck_config(6, true)).unwrap();

    // 1. Standard desktop width (1280x800): side-by-side two-column `.deck-card` layout
    let std_window = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("r1"))
    });
    let mut vcx = VisualTestContext::from_window(std_window.into(), cx);
    vcx.run_until_parked();
    std_window
        .update(cx, |app, _, _| {
            assert!(
                app.last_error.is_none(),
                "unexpected last_error: {:?}",
                app.last_error
            );
            assert!(
                !app.se_queue_statuses().is_empty(),
                "se_queue_statuses must not be empty"
            );
        })
        .unwrap();

    let deck_bounds = vcx
        .debug_bounds("bottom-bgm-se-deck")
        .expect("bottom-bgm-se-deck must render");
    let bgm_card = vcx
        .debug_bounds("bgm-deck-card")
        .expect("bgm-deck-card must render");
    let se_card = vcx
        .debug_bounds("se-queues-card")
        .expect("se-queues-card must render");
    let _ = vcx
        .debug_bounds("se-queues-header")
        .expect("se-queues-header must render");
    // Stream Deck Bridge technical status is moved to Settings -> Advanced (ADR 0201).
    assert!(vcx.debug_bounds("se-bridge-status").is_none());
    let _ = vcx
        .debug_bounds("se-queues-status-row")
        .expect("se-queues-status-row must render");
    let _ = vcx
        .debug_bounds("se-pads-toolbar")
        .expect("se-pads-toolbar must render");
    let search_box = vcx
        .debug_bounds("se-search-box")
        .expect("se-search-box must always render even when <= 32 buttons");
    let _ = vcx
        .debug_bounds("se-pad-list")
        .expect("se-pad-list must render");
    let _ = vcx
        .debug_bounds("se-oneshot-strip")
        .expect("se-oneshot-strip must render");

    assert!(
        bgm_card.right() <= se_card.left(),
        "bgm-deck-card ({bgm_card:?}) must sit to the left of se-queues-card ({se_card:?}) without overlap"
    );
    assert!(
        f32::from(bgm_card.size.width) < f32::from(se_card.size.width),
        "bgm-deck-card width ({}) must be narrower than se-queues-card width ({}) (1.05:1.65)",
        f32::from(bgm_card.size.width),
        f32::from(se_card.size.width)
    );
    assert!(
        f32::from(se_card.right()) <= f32::from(deck_bounds.right()) + 1.0,
        "se-queues-card must stay inside bottom-bgm-se-deck"
    );
    assert!(
        f32::from(search_box.size.width) >= SE_SEARCH_BOX_MIN_WIDTH_PX,
        "se-search-box width ({}) must be >= {SE_SEARCH_BOX_MIN_WIDTH_PX}",
        f32::from(search_box.size.width)
    );

    for sel in [
        "bgm-deck-play",
        "bgm-mode-instant",
        "bgm-mode-fade",
        "bgm-fade-dec",
        "bgm-fade-inc",
        "se-panel-collapse",
        "se-queues-more-trigger",
        "se-filter-all",
        "se-pad-se-000",
        "se-clr-q-jingle",
        "se-oneshot-trig-os-1",
    ] {
        let b = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("missing debug_bounds for `{sel}`"));
        assert!(
            f32::from(b.size.width) >= WCAG_TARGET_MIN_PX
                && f32::from(b.size.height) >= WCAG_TARGET_MIN_PX,
            "`{sel}` bounds ({b:?}) must meet WCAG 24x24 target size"
        );
    }

    // 2. Narrow width (760x800): wraps into stacked single column (bgm-deck-card above se-queues-card)
    let narrow_window = cx.open_window(size(px(760.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("r2"))
    });
    let mut narrow_vcx = VisualTestContext::from_window(narrow_window.into(), cx);
    narrow_vcx.run_until_parked();

    let narrow_bgm = narrow_vcx
        .debug_bounds("bgm-deck-card")
        .expect("bgm-deck-card must render in narrow window");
    let narrow_se = narrow_vcx
        .debug_bounds("se-queues-card")
        .expect("se-queues-card must render in narrow window");
    let narrow_search = narrow_vcx
        .debug_bounds("se-search-box")
        .expect("se-search-box must render in narrow window");

    assert!(
        narrow_bgm.bottom() <= narrow_se.top(),
        "narrow bgm-deck-card ({narrow_bgm:?}) must stack above se-queues-card ({narrow_se:?})"
    );
    assert!(
        f32::from(narrow_search.size.width) >= SE_SEARCH_BOX_MIN_WIDTH_PX,
        "narrow se-search-box width ({}) must remain >= {SE_SEARCH_BOX_MIN_WIDTH_PX}",
        f32::from(narrow_search.size.width)
    );
}

#[gpui::test]
fn adr0086_i2_i3_a2_a3_empty_compact_collapse_and_divider_drag(cx: &mut gpui::TestAppContext) {
    // 1. Empty configuration
    let empty_dir = temp_dir("empty");
    let empty_cfg_path = empty_dir.join("config.toml");
    save_config(&empty_cfg_path, &VoxidConfig::default()).unwrap();

    let empty_win = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            empty_cfg_path,
            empty_dir.join("run"),
        )
    });
    let mut empty_vcx = VisualTestContext::from_window(empty_win.into(), cx);
    empty_vcx.run_until_parked();

    assert!(empty_vcx.debug_bounds("bgm-deck-disabled-reason").is_some());
    assert!(empty_vcx.debug_bounds("se-deck-disabled-reason").is_some());
    assert!(empty_vcx.debug_bounds("se-deck-empty-no-queue").is_some());
    assert!(empty_vcx.debug_bounds("se-queues-header").is_some());
    assert!(empty_vcx.debug_bounds("se-bridge-status").is_none());
    empty_win
        .update(&mut empty_vcx, |app, _, cx| {
            app.open_settings_panel();
            app.set_settings_tab(voxid_gui::app::SettingsTab::Advanced);
            cx.notify();
        })
        .unwrap();
    empty_vcx.run_until_parked();
    assert!(empty_vcx.debug_bounds("se-bridge-status").is_some());
    empty_win
        .update(&mut empty_vcx, |app, _, cx| {
            app.close_settings_panel();
            cx.notify();
        })
        .unwrap();
    empty_vcx.run_until_parked();
    assert!(empty_vcx.debug_bounds("se-pads-toolbar").is_some());
    assert!(empty_vcx.debug_bounds("se-search-box").is_some());
    assert!(empty_vcx.debug_bounds("se-queues-status-row").is_none());

    // 2. Compact mode (36 buttons), collapse toggle, and deck-height-divider drag
    let compact_dir = temp_dir("compact");
    let compact_cfg_path = compact_dir.join("config.toml");
    save_config(&compact_cfg_path, &rich_deck_config(36, false)).unwrap();

    let compact_win = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            compact_cfg_path,
            compact_dir.join("run"),
        )
    });
    let mut vcx = VisualTestContext::from_window(compact_win.into(), cx);
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("se-search-box").is_some());
    assert!(vcx.debug_bounds("se-page-prev").is_some());
    assert!(vcx.debug_bounds("se-page-next").is_some());
    assert!(vcx.debug_bounds("se-pad-list").is_some());
    assert!(vcx.debug_bounds("se-oneshot-strip").is_some());

    // Collapse SE panel
    click_selector(&mut vcx, "se-panel-collapse");
    assert!(vcx.debug_bounds("se-queues-header").is_some());
    assert!(vcx.debug_bounds("se-queues-status-row").is_none());
    assert!(vcx.debug_bounds("se-pads-toolbar").is_none());
    assert!(vcx.debug_bounds("se-pad-list").is_none());

    // Expand SE panel again
    click_selector(&mut vcx, "se-panel-collapse");
    assert!(vcx.debug_bounds("se-queues-status-row").is_some());
    assert!(vcx.debug_bounds("se-pads-toolbar").is_some());
    assert!(vcx.debug_bounds("se-pad-list").is_some());

    // Drag deck-height-divider upward (increase deck height up to max clamp)
    let divider_before = vcx
        .debug_bounds("deck-height-divider")
        .expect("deck-height-divider must have debug_bounds");
    let drag_start = divider_before.center();
    vcx.simulate_event(MouseDownEvent {
        position: drag_start,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseMoveEvent {
        position: point(drag_start.x, drag_start.y - px(250.0)),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    vcx.simulate_event(MouseUpEvent {
        position: point(drag_start.x, drag_start.y - px(250.0)),
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();

    let deck_tall = vcx
        .debug_bounds("bottom-bgm-se-deck")
        .expect("bottom-bgm-se-deck after drag up");
    let divider_tall = vcx
        .debug_bounds("deck-height-divider")
        .expect("deck-height-divider after drag up");
    assert!(
        (f32::from(deck_tall.size.height) - DECK_HEIGHT_MAX_PX).abs() <= 1.0,
        "dragging up should clamp bottom-bgm-se-deck height to {DECK_HEIGHT_MAX_PX}, got {}",
        f32::from(deck_tall.size.height)
    );
    assert!(
        (f32::from(divider_tall.bottom()) - f32::from(deck_tall.top())).abs() <= 1.0,
        "deck-height-divider must stay directly above bottom-bgm-se-deck"
    );

    // Drag deck-height-divider downward (decrease deck height down to min clamp)
    let drag_down_start = divider_tall.center();
    vcx.simulate_event(MouseDownEvent {
        position: drag_down_start,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseMoveEvent {
        position: point(drag_down_start.x, drag_down_start.y + px(300.0)),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    vcx.simulate_event(MouseUpEvent {
        position: point(drag_down_start.x, drag_down_start.y + px(300.0)),
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();

    let deck_short = vcx
        .debug_bounds("bottom-bgm-se-deck")
        .expect("bottom-bgm-se-deck after drag down");
    assert!(
        (f32::from(deck_short.size.height) - DECK_HEIGHT_MIN_PX).abs() <= 1.0,
        "dragging down should clamp bottom-bgm-se-deck height to {DECK_HEIGHT_MIN_PX}, got {}",
        f32::from(deck_short.size.height)
    );
}
