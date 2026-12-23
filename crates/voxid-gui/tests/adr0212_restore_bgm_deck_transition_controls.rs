//! Integration tests for root ADR 0212: remove BGM Deck generic `More` overflow menu
//! and restore transition controls directly onto `bgm-deck-card` (`I1`..`I3`, `A1`..`A2`).

#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ScrollDelta, ScrollEvent, ScrollSource,
    TouchPhase, VisualTestContext, point, px, size,
};
use voxid::config::{
    BgmTransitionMode, DECK_HEIGHT_MIN_PX, InputDevice, InputSourceKind, OutputDevice,
    SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid::fs::save_config;
use voxid_gui::app::{ContextMenuState, VoxidApp};
use voxid_gui::ui::ia::{REGION_DENSITY_BUDGETS, UiRegionId, region_density_budget};
use voxid_gui::ui::tokens::WCAG_TARGET_MIN_PX;

static COUNTER: AtomicU64 = AtomicU64::new(0);

const BGM_DECK_CONTROLS: &[&str] = &[
    "bgm-deck-play",
    "bgm-mode-instant",
    "bgm-mode-fade",
    "bgm-fade-dec",
    "bgm-fade-inc",
];

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0212-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn config_with_bgm_and_se() -> VoxidConfig {
    let mut se_in = InputDevice::new("q-jingle", "Jingles");
    se_in.source_kind = InputSourceKind::SeQueue;

    let mut cfg = VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        inputs: vec![se_in],
        se_queues: vec![SeQueueConfig {
            id: "q-jingle".to_string(),
            name: "Jingles".to_string(),
            max_queue_len: 16,
        }],
        se_buttons: vec![SeButtonConfig {
            id: "se-001".to_string(),
            label: "Chime".to_string(),
            queue_id: "q-jingle".to_string(),
            asset_path: "chime.wav".to_string(),
            shortcut: Some("1".to_string()),
        }],
        ..VoxidConfig::default()
    };
    deck_support::add_bgm_track(&mut cfg, "bgm-1", "Chill Lo-Fi", "bgm1.wav");
    deck_support::add_bgm_track(&mut cfg, "bgm-2", "Battle Theme", "bgm2.wav");
    cfg
}

fn config_without_bgm() -> VoxidConfig {
    VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        inputs: vec![InputDevice::new("mic-1", "Mic 1")],
        ..VoxidConfig::default()
    }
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

fn scroll_selector_vertical(vcx: &mut VisualTestContext, selector: &'static str, delta_y: f32) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"));
    vcx.simulate_event(ScrollEvent {
        position: bounds.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(delta_y))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    vcx.run_until_parked();
}

fn assert_bounds_do_not_overlap(
    a_id: &str,
    a: gpui::Bounds<gpui::Pixels>,
    b_id: &str,
    b: gpui::Bounds<gpui::Pixels>,
) {
    let overlap_x = f32::from(a.left()) < f32::from(b.right()) - 0.5
        && f32::from(b.left()) < f32::from(a.right()) - 0.5;
    let overlap_y = f32::from(a.top()) < f32::from(b.bottom()) - 0.5
        && f32::from(b.top()) < f32::from(a.bottom()) - 0.5;
    assert!(
        !(overlap_x && overlap_y),
        "controls `{a_id}` ({a:?}) and `{b_id}` ({b:?}) must not overlap"
    );
}

#[gpui::test]
async fn adr0212_i1_a1_bgm_transition_controls_visible_clickable_and_no_more_menu(
    cx: &mut gpui::TestAppContext,
) {
    let bgm_se_src = include_str!("../src/app/views/bgm_se.rs");
    assert!(
        !bgm_se_src.contains("bgm-more-trigger"),
        "bgm_se.rs must not reference bgm-more-trigger"
    );
    assert!(
        !bgm_se_src.contains("bgm-more-menu"),
        "bgm_se.rs must not reference bgm-more-menu"
    );
    assert!(
        !bgm_se_src.contains("render_bgm_more_menu"),
        "bgm_se.rs must not define render_bgm_more_menu"
    );

    let dir = temp_dir("i1-a1");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &config_with_bgm_and_se()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("r1"))
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // No BGM more trigger or menu is rendered.
    assert!(vcx.debug_bounds("bgm-more-trigger").is_none());
    assert!(vcx.debug_bounds("bgm-more-menu").is_none());

    // Header row and all 5 always-visible controls render in top-to-bottom order.
    let header_bounds = vcx
        .debug_bounds("bgm-deck-header")
        .expect("bgm-deck-header must be visible");
    let track_bounds = vcx
        .debug_bounds("bgm-track-bgm-1")
        .expect("bgm-track-bgm-1 must be visible");
    let summary_bounds = vcx
        .debug_bounds("bgm-deck-track-summary")
        .expect("bgm-deck-track-summary must be visible");

    for sel in BGM_DECK_CONTROLS {
        let ctrl_bounds = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("`{sel}` must be always visible without opening More"));
        assert!(
            f32::from(ctrl_bounds.top()) >= f32::from(header_bounds.bottom()) - 0.5,
            "`{sel}` must sit below bgm-deck-header"
        );
        assert!(
            f32::from(ctrl_bounds.top()) >= f32::from(track_bounds.bottom()) - 0.5,
            "`{sel}` must sit below track row"
        );
        assert!(
            f32::from(ctrl_bounds.bottom()) <= f32::from(summary_bounds.top()) + 0.5,
            "`{sel}` must sit above status row"
        );
    }

    // Default state: Fade, 2.0s. Click directly without opening any popover.
    let (init_mode, init_fade) = window
        .read_with(&vcx, |app, _| {
            (
                app.desired_config.bgm_deck.transition_mode,
                app.desired_config.bgm_deck.fade_seconds,
            )
        })
        .unwrap();
    assert_eq!(init_mode, BgmTransitionMode::Fade);
    assert!((init_fade - 2.0).abs() < 1e-4);

    click_selector(&mut vcx, "bgm-mode-instant");
    assert_eq!(
        window
            .read_with(&vcx, |app, _| app.desired_config.bgm_deck.transition_mode)
            .unwrap(),
        BgmTransitionMode::Instant
    );

    click_selector(&mut vcx, "bgm-mode-fade");
    assert_eq!(
        window
            .read_with(&vcx, |app, _| app.desired_config.bgm_deck.transition_mode)
            .unwrap(),
        BgmTransitionMode::Fade
    );

    click_selector(&mut vcx, "bgm-fade-inc");
    assert!(
        (window
            .read_with(&vcx, |app, _| app.desired_config.bgm_deck.fade_seconds)
            .unwrap()
            - 2.5)
            .abs()
            < 1e-4
    );

    click_selector(&mut vcx, "bgm-fade-dec");
    assert!(
        (window
            .read_with(&vcx, |app, _| app.desired_config.bgm_deck.fade_seconds)
            .unwrap()
            - 2.0)
            .abs()
            < 1e-4
    );

    // `se-queues-more-trigger` continues to exist and open `se-queues-more-menu`.
    assert!(vcx.debug_bounds("se-queues-more-trigger").is_some());
    click_selector(&mut vcx, "se-queues-more-trigger");
    assert!(matches!(
        window
            .read_with(&vcx, |app, _| app.active_context_menu())
            .unwrap(),
        Some(ContextMenuState::Overflow {
            menu_id: "se-queues-more-menu",
            ..
        })
    ));
    assert!(vcx.debug_bounds("se-queues-more-menu").is_some());

    // Disabled state (no BGM deck input): all 5 controls remain visible and disabled, clicks are no-ops.
    let disabled_cfg_path = dir.join("config-disabled.toml");
    save_config(&disabled_cfg_path, &config_without_bgm()).unwrap();
    let disabled_window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, disabled_cfg_path, dir.join("r2"))
    });
    let mut disabled_vcx = VisualTestContext::from_window(disabled_window.into(), cx);
    disabled_vcx.run_until_parked();

    assert!(disabled_vcx.debug_bounds("bgm-more-trigger").is_none());
    assert!(disabled_vcx.debug_bounds("bgm-more-menu").is_none());
    assert!(
        disabled_vcx
            .debug_bounds("bgm-deck-disabled-reason")
            .is_some()
    );
    for sel in BGM_DECK_CONTROLS {
        assert!(
            disabled_vcx.debug_bounds(sel).is_some(),
            "`{sel}` must remain visible when BGM Deck is disabled"
        );
    }

    let (before_mode, before_fade) = disabled_window
        .read_with(&disabled_vcx, |app, _| {
            (
                app.desired_config.bgm_deck.transition_mode,
                app.desired_config.bgm_deck.fade_seconds,
            )
        })
        .unwrap();
    click_selector(&mut disabled_vcx, "bgm-mode-instant");
    click_selector(&mut disabled_vcx, "bgm-fade-inc");
    click_selector(&mut disabled_vcx, "bgm-fade-dec");
    let (after_mode, after_fade) = disabled_window
        .read_with(&disabled_vcx, |app, _| {
            (
                app.desired_config.bgm_deck.transition_mode,
                app.desired_config.bgm_deck.fade_seconds,
            )
        })
        .unwrap();
    assert_eq!(after_mode, before_mode);
    assert!((after_fade - before_fade).abs() < 1e-4);

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0212_i2_i3_a2_bgm_deck_budget_5_other_regions_unchanged_and_wcag_targets(
    cx: &mut gpui::TestAppContext,
) {
    assert_eq!(REGION_DENSITY_BUDGETS.len(), UiRegionId::ALL.len());

    let bgm_budget = region_density_budget(UiRegionId::BgmDeckHeader);
    assert_eq!(bgm_budget.max_always_visible_controls, 5);
    assert_eq!(bgm_budget.max_abnormal_bonus, 0);
    assert_eq!(bgm_budget.max_selection_bonus, 0);
    assert_eq!(bgm_budget.overflow_target, "bgm-deck-card");

    let expected_other_regions = [
        (UiRegionId::TopBar, 11, 3, 0, "settings-toggle"),
        (UiRegionId::SidebarHeader, 4, 0, 0, "sidebar-add-menu"),
        (UiRegionId::CenterToolbar, 5, 0, 0, "center-toolbar"),
        (UiRegionId::WaveformToolbar, 8, 0, 0, "waveform-view-menu"),
        (
            UiRegionId::NodeEditorToolbar,
            8,
            0,
            3,
            "add-node-palette-menu",
        ),
        (UiRegionId::SeQueuesHeader, 2, 0, 0, "se-queues-more-menu"),
        (
            UiRegionId::ModalPrimaryActions,
            3,
            1,
            0,
            "degraded-details-toggle",
        ),
    ];
    for (region, max_base, max_abnormal, max_sel, overflow_target) in expected_other_regions {
        let budget = region_density_budget(region);
        assert_eq!(budget.max_always_visible_controls, max_base);
        assert_eq!(budget.max_abnormal_bonus, max_abnormal);
        assert_eq!(budget.max_selection_bonus, max_sel);
        assert_eq!(budget.overflow_target, overflow_target);
    }

    let dir = temp_dir("i2-i3-a2");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &config_with_bgm_and_se()).unwrap();

    // Check 2-column widths (1360, 1280, 960, 920) and 1-column wrap widths (919, 760, 320).
    for (idx, (w, h, expect_two_col)) in [
        (1360.0_f32, 860.0_f32, true),
        (1280.0_f32, 800.0_f32, true),
        (960.0_f32, 640.0_f32, true),
        (920.0_f32, 640.0_f32, true),
        (919.0_f32, 640.0_f32, false),
        (760.0_f32, 800.0_f32, false),
        (320.0_f32, 640.0_f32, false),
    ]
    .into_iter()
    .enumerate()
    {
        let window = cx.open_window(size(px(w), px(h)), |_w, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(
                cx,
                cfg_path.clone(),
                dir.join(format!("vp-{idx}")),
            )
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();
        if vcx.debug_bounds("narrow-tab-deck").is_some() {
            click_selector(&mut vcx, "narrow-tab-deck");
        }

        let bgm_card = vcx
            .debug_bounds("bgm-deck-card")
            .unwrap_or_else(|| panic!("bgm-deck-card missing at {w}x{h}"));
        let se_card = vcx
            .debug_bounds("se-queues-card")
            .unwrap_or_else(|| panic!("se-queues-card missing at {w}x{h}"));
        if expect_two_col {
            assert!(
                f32::from(se_card.left()) > f32::from(bgm_card.left()) + 10.0,
                "expected 2-column layout at {w}x{h}, bgm={bgm_card:?}, se={se_card:?}"
            );
        } else {
            assert!(
                f32::from(se_card.top()) >= f32::from(bgm_card.bottom()) - 1.0,
                "expected stacked 1-column layout at {w}x{h}, bgm={bgm_card:?}, se={se_card:?}"
            );
        }

        let visible_count = BGM_DECK_CONTROLS
            .iter()
            .filter(|sel| vcx.debug_bounds(sel).is_some())
            .count();
        assert!(
            visible_count <= bgm_budget.max_always_visible_controls,
            "BgmDeckHeader visible count {visible_count} exceeded budget at {w}x{h}"
        );
        assert_eq!(
            visible_count, 5,
            "all 5 BGM deck controls must be visible at {w}x{h}"
        );

        let mut collected = Vec::with_capacity(BGM_DECK_CONTROLS.len());
        for sel in BGM_DECK_CONTROLS {
            let b = vcx
                .debug_bounds(sel)
                .unwrap_or_else(|| panic!("missing `{sel}` at {w}x{h}"));
            assert!(
                f32::from(b.size.width) >= WCAG_TARGET_MIN_PX
                    && f32::from(b.size.height) >= WCAG_TARGET_MIN_PX,
                "`{sel}` ({b:?}) below WCAG {WCAG_TARGET_MIN_PX}px at {w}x{h}"
            );
            collected.push((*sel, b));
        }
        for i in 0..collected.len() {
            for j in (i + 1)..collected.len() {
                assert_bounds_do_not_overlap(
                    collected[i].0,
                    collected[i].1,
                    collected[j].0,
                    collected[j].1,
                );
            }
        }
    }

    // Minimum deck height (`deck_height_px = 96.0`): scroll inside `bgm-deck-card` and verify all 5 controls
    // are reachable, >= 24x24, non-overlapping, and clickable.
    let min_h_window = cx.open_window(size(px(1280.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("min-h"))
    });
    let mut min_vcx = VisualTestContext::from_window(min_h_window.into(), cx);
    min_h_window
        .update(&mut min_vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = DECK_HEIGHT_MIN_PX);
            cx.notify();
        })
        .unwrap();
    min_vcx.run_until_parked();

    let deck_bounds = min_vcx
        .debug_bounds("bottom-bgm-se-deck")
        .expect("bottom-bgm-se-deck must render at min height");
    assert!(
        (f32::from(deck_bounds.size.height) - DECK_HEIGHT_MIN_PX).abs() <= 1.0,
        "deck height should be {DECK_HEIGHT_MIN_PX}, got {}",
        f32::from(deck_bounds.size.height)
    );

    scroll_selector_vertical(&mut min_vcx, "bgm-deck-card", -120.0);

    // In the 3-column bottom deck (ADR 0213), bgm-deck-card is ~333 px wide at 1280 px, so
    // bgm_controls wraps across 2 rows; verify every control meets 24x24 and does not overlap
    // in layout coordinates, then confirm each control is reachable by scrolling inside bgm-deck-card.
    let card_bounds = min_vcx
        .debug_bounds("bgm-deck-card")
        .expect("bgm-deck-card must render at min height");
    let mut min_collected = Vec::with_capacity(BGM_DECK_CONTROLS.len());
    for sel in BGM_DECK_CONTROLS {
        let b = min_vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("missing `{sel}` at deck_height_px={DECK_HEIGHT_MIN_PX}"));
        assert!(
            f32::from(b.size.width) >= WCAG_TARGET_MIN_PX
                && f32::from(b.size.height) >= WCAG_TARGET_MIN_PX,
            "`{sel}` ({b:?}) below WCAG {WCAG_TARGET_MIN_PX}px at min deck height"
        );
        min_collected.push((*sel, b));
    }
    for i in 0..min_collected.len() {
        for j in (i + 1)..min_collected.len() {
            assert_bounds_do_not_overlap(
                min_collected[i].0,
                min_collected[i].1,
                min_collected[j].0,
                min_collected[j].1,
            );
        }
    }
    for sel in BGM_DECK_CONTROLS {
        let mut b = min_vcx.debug_bounds(sel).unwrap();
        if f32::from(b.center().y) < f32::from(card_bounds.top()) {
            scroll_selector_vertical(&mut min_vcx, "bgm-deck-card", 40.0);
            b = min_vcx.debug_bounds(sel).unwrap();
        } else if f32::from(b.center().y) > f32::from(card_bounds.bottom()) {
            scroll_selector_vertical(&mut min_vcx, "bgm-deck-card", -40.0);
            b = min_vcx.debug_bounds(sel).unwrap();
        }
        assert!(
            f32::from(b.center().y) >= f32::from(card_bounds.top())
                && f32::from(b.center().y) <= f32::from(card_bounds.bottom()),
            "`{sel}` center ({:?}) must be scrolled inside bgm-deck-card ({card_bounds:?})",
            b.center()
        );
    }

    // Re-center row containing bgm-mode-instant and bgm-fade-inc before clicking.
    let mode_b = min_vcx.debug_bounds("bgm-mode-instant").unwrap();
    if f32::from(mode_b.center().y) < f32::from(card_bounds.top()) {
        scroll_selector_vertical(&mut min_vcx, "bgm-deck-card", 40.0);
    }
    click_selector(&mut min_vcx, "bgm-mode-instant");
    assert_eq!(
        min_h_window
            .read_with(&min_vcx, |app, _| app
                .desired_config
                .bgm_deck
                .transition_mode)
            .unwrap(),
        BgmTransitionMode::Instant
    );
    let inc_b = min_vcx.debug_bounds("bgm-fade-inc").unwrap();
    if f32::from(inc_b.center().y) > f32::from(card_bounds.bottom()) {
        scroll_selector_vertical(&mut min_vcx, "bgm-deck-card", -40.0);
    }
    click_selector(&mut min_vcx, "bgm-fade-inc");
    assert!(
        (min_h_window
            .read_with(&min_vcx, |app, _| app.desired_config.bgm_deck.fade_seconds)
            .unwrap()
            - 2.5)
            .abs()
            < 1e-4
    );

    let _ = fs::remove_dir_all(&dir);
}
