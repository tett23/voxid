//! GUI integration tests for root ADR 0219: bottom deck card border clipping,
//! bounded deck-card scrolling, reachable SE pads, and stacked and narrow layouts.
#![cfg(not(target_arch = "wasm32"))]

mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, ScrollDelta, ScrollEvent,
    ScrollSource, TouchPhase, VisualTestContext, point, px, size,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, DECK_HEIGHT_DEFAULT_PX, DECK_HEIGHT_MIN_PX, InputDevice, InputSourceKind,
    OutputDevice, SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid_gui::app::{DECK_OUTER_PADDING_Y_PX, NarrowReflowPane, SidebarTab, VoxidApp};
use voxid_gui::ui::ia::{REGION_DENSITY_BUDGETS, UiRegionId, region_density_budget};
use voxid_gui::ui::tokens::WCAG_TARGET_MIN_PX;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("v0219-{label}-{}-{n}", std::process::id()));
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

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected selector `{selector}` to be rendered"));
    let pt = bounds.center();
    vcx.simulate_event(MouseDownEvent {
        position: pt,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        position: pt,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    vcx.run_until_parked();
}

fn scroll_selector_vertical(vcx: &mut VisualTestContext, selector: &'static str, delta_y: f32) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"));
    scroll_at(vcx, bounds.center(), delta_y);
}

fn scroll_at(vcx: &mut VisualTestContext, position: gpui::Point<Pixels>, delta_y: f32) {
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(delta_y))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    vcx.run_until_parked();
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

fn assert_center_within_vertical(
    child_id: &str,
    child: Bounds<Pixels>,
    container_id: &str,
    container: Bounds<Pixels>,
) {
    let cy = f32::from(child.center().y);
    let top = f32::from(container.top());
    let bottom = f32::from(container.bottom());
    assert!(
        cy >= top - 0.5 && cy <= bottom + 0.5,
        "`{child_id}` center y={cy} must lie inside `{container_id}` [{top}, {bottom}] (child={child:?}, container={container:?})"
    );
}

fn assert_wcag_target_size(id: &str, bounds: Bounds<Pixels>) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    assert!(
        w >= WCAG_TARGET_MIN_PX - 0.5 && h >= WCAG_TARGET_MIN_PX - 0.5,
        "`{id}` must meet WCAG target size >= {WCAG_TARGET_MIN_PX}px (got {w}x{h})"
    );
}

fn assert_no_overlap(a_id: &str, a: Bounds<Pixels>, b_id: &str, b: Bounds<Pixels>) {
    let overlap_x = f32::from(a.left()) < f32::from(b.right()) - 0.5
        && f32::from(b.left()) < f32::from(a.right()) - 0.5;
    let overlap_y = f32::from(a.top()) < f32::from(b.bottom()) - 0.5
        && f32::from(b.top()) < f32::from(a.bottom()) - 0.5;
    assert!(
        !(overlap_x && overlap_y),
        "`{a_id}` ({a:?}) and `{b_id}` ({b:?}) must not overlap"
    );
}

fn inner_deck_height(effective_h: f32) -> f32 {
    effective_h - 2.0 * DECK_OUTER_PADDING_Y_PX - 1.0
}

fn scroll_until_center_visible(
    vcx: &mut VisualTestContext,
    scroll_container: &'static str,
    target_selector: &'static str,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    for _ in 0..64 {
        let container = vcx
            .debug_bounds(scroll_container)
            .unwrap_or_else(|| panic!("missing `{scroll_container}`"));
        let target = vcx
            .debug_bounds(target_selector)
            .unwrap_or_else(|| panic!("missing `{target_selector}`"));
        let cy = f32::from(target.center().y);
        if cy >= f32::from(container.top()) + 2.0 && cy <= f32::from(container.bottom()) - 2.0 {
            return (container, target);
        }
        let delta = if cy > f32::from(container.bottom()) - 2.0 {
            -48.0
        } else {
            48.0
        };
        scroll_selector_vertical(vcx, scroll_container, delta);
    }
    let container = vcx.debug_bounds(scroll_container).unwrap();
    let target = vcx.debug_bounds(target_selector).unwrap();
    (container, target)
}

#[gpui::test]
fn adr0219_i1_i2_a1_se_empty_states_clip_within_card_and_scroll_to_all_actions(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("empty");
    let rt_dir = dir.join("run");

    // 1. Default height (148.0 px) at 1280x800 and min height (96.0 px) at 1280x800 & 920x640.
    for (idx, (vw, vh, deck_h)) in [
        (1280.0_f32, 800.0_f32, DECK_HEIGHT_DEFAULT_PX),
        (1280.0_f32, 800.0_f32, DECK_HEIGHT_MIN_PX),
        (920.0_f32, 640.0_f32, DECK_HEIGHT_MIN_PX),
    ]
    .into_iter()
    .enumerate()
    {
        let vp_cfg = dir.join(format!("empty-{idx}.toml"));
        deck_support::save_files(&vp_cfg, &VoxidConfig::default());
        let window = cx.open_window(size(px(vw), px(vh)), |_w, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(
                cx,
                vp_cfg,
                rt_dir.join(format!("vp-{idx}")),
            )
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut vcx, |app, _, cx| {
                app.layout_mut_for_test()
                    .edit_for_test(|c| c.deck_height_px = deck_h);
                app.layout_mut_for_test()
                    .select_sidebar_tab(SidebarTab::Devices);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let expected_max_h = inner_deck_height(deck_h) + 1.0;
        let card = vcx
            .debug_bounds("se-queues-card")
            .expect("se-queues-card must render");
        assert!(
            f32::from(card.size.height) <= expected_max_h,
            "at {vw}x{vh} deck_h={deck_h}: se-queues-card height={} must be <= {expected_max_h}",
            f32::from(card.size.height)
        );
        let grid = vcx
            .debug_bounds("deck-cards-grid")
            .expect("deck-cards-grid must render");
        assert!(
            f32::from(grid.size.height) <= expected_max_h,
            "at {vw}x{vh} deck_h={deck_h}: deck-cards-grid height={} must be <= {expected_max_h}",
            f32::from(grid.size.height)
        );

        let viewport = if deck_h == DECK_HEIGHT_DEFAULT_PX {
            "se-content-scroll"
        } else {
            "se-queues-card"
        };
        let (_, add_btn) = scroll_until_center_visible(&mut vcx, viewport, "se-empty-add-queue");
        let card_after = vcx.debug_bounds("se-queues-card").unwrap();
        let open_btn = vcx
            .debug_bounds("se-empty-open-assets")
            .expect("se-empty-open-assets must render");
        assert_center_within_vertical("se-empty-add-queue", add_btn, "se-queues-card", card_after);
        assert_center_within_vertical(
            "se-empty-open-assets",
            open_btn,
            "se-queues-card",
            card_after,
        );
        assert_wcag_target_size("se-empty-add-queue", add_btn);
        assert_wcag_target_size("se-empty-open-assets", open_btn);
        assert_no_overlap(
            "se-empty-add-queue",
            add_btn,
            "se-empty-open-assets",
            open_btn,
        );

        // Verify clicking se-empty-open-assets switches to Assets tab.
        click_selector(&mut vcx, "se-empty-open-assets");
        let tab = window
            .update(&mut vcx, |app, _, _| app.layout().sidebar_tab())
            .unwrap();
        assert_eq!(tab, SidebarTab::Assets);

        // Verify clicking se-empty-add-queue adds 1 queue.
        click_selector(&mut vcx, "se-empty-add-queue");
        let q_count = window
            .update(&mut vcx, |app, _, _| app.desired_config.se_queues.len())
            .unwrap();
        assert_eq!(q_count, 1, "clicking se-empty-add-queue must add 1 queue");
    }

    // 2. NoSeButtons and NoFilterMatches at min height 96.0 px.
    let mut cfg = VoxidConfig::default();
    let mut q_in = InputDevice::new("q-1", "Main SE");
    q_in.source_kind = InputSourceKind::SeQueue;
    cfg.inputs.push(q_in);
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.se_queues.push(SeQueueConfig {
        id: "q-1".to_string(),
        name: "Main SE".to_string(),
        max_queue_len: 8,
    });
    let no_se_cfg = dir.join("no-se.toml");
    deck_support::save_files(&no_se_cfg, &cfg);

    let w_no_se = cx.open_window(size(px(1280.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, no_se_cfg, rt_dir.join("no-se"))
    });
    let mut vcx = VisualTestContext::from_window(w_no_se.into(), cx);
    w_no_se
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = DECK_HEIGHT_MIN_PX);
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Devices);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let (card_ns, open_ns) =
        scroll_until_center_visible(&mut vcx, "se-queues-card", "se-empty-open-assets");
    assert!(
        f32::from(card_ns.size.height) <= inner_deck_height(DECK_HEIGHT_MIN_PX) + 1.0,
        "NoSeButtons se-queues-card height={} exceeds inner deck height",
        f32::from(card_ns.size.height)
    );
    assert_center_within_vertical("se-empty-open-assets", open_ns, "se-queues-card", card_ns);
    assert_wcag_target_size("se-empty-open-assets", open_ns);
    click_selector(&mut vcx, "se-empty-open-assets");
    assert_eq!(
        w_no_se
            .update(&mut vcx, |app, _, _| app.layout().sidebar_tab())
            .unwrap(),
        SidebarTab::Assets
    );

    // NoFilterMatches
    cfg.se_buttons.push(SeButtonConfig {
        id: "btn-1".to_string(),
        label: "Horn".to_string(),
        queue_id: "q-1".to_string(),
        asset_path: "horn.wav".to_string(),
        shortcut: None,
    });
    let no_match_cfg = dir.join("no-match.toml");
    deck_support::save_files(&no_match_cfg, &cfg);

    let w_nm = cx.open_window(size(px(1280.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            no_match_cfg,
            rt_dir.join("no-match"),
        )
    });
    let mut vcx = VisualTestContext::from_window(w_nm.into(), cx);
    w_nm.update(&mut vcx, |app, _, cx| {
        app.layout_mut_for_test()
            .edit_for_test(|c| c.deck_height_px = DECK_HEIGHT_MIN_PX);
        app.deck_mut_for_test().type_se_search_text("zzz-unmatched");
        cx.notify();
    })
    .unwrap();
    vcx.run_until_parked();

    let (card_nm, reset_nm) =
        scroll_until_center_visible(&mut vcx, "se-queues-card", "se-filter-reset");
    assert_center_within_vertical("se-filter-reset", reset_nm, "se-queues-card", card_nm);
    assert_wcag_target_size("se-filter-reset", reset_nm);
    click_selector(&mut vcx, "se-filter-reset");
    assert!(
        w_nm.update(&mut vcx, |app, _, _| app.deck().se_search_text().is_empty())
            .unwrap()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0219_i1_i2_a1_buttons_visible_bgm_and_foley_cards_scroll_at_min_height(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("buttons");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let wav = dir.join("tone.wav");
    write_test_wav(&wav);

    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));

    // Multiple BGM tracks.
    for i in 1..=3 {
        deck_support::add_bgm_track(
            &mut cfg,
            format!("bgm-{i}"),
            format!("BGM Track {i}"),
            wav.display().to_string(),
        );
    }
    // Multiple Foley tracks.
    for i in 1..=3 {
        deck_support::add_foley_track(
            &mut cfg,
            format!("foley-{i}"),
            format!("Foley Loop {i}"),
            wav.display().to_string(),
        );
    }
    // Multiple SE queues + pads.
    for q in 1..=2 {
        let qid = format!("q-{q}");
        let mut qi = InputDevice::new(&qid, format!("Queue {q}"));
        qi.source_kind = InputSourceKind::SeQueue;
        cfg.inputs.push(qi);
        cfg.se_queues.push(SeQueueConfig {
            id: qid.clone(),
            name: format!("Queue {q}"),
            max_queue_len: 8,
        });
        for p in 1..=3 {
            cfg.se_buttons.push(SeButtonConfig {
                id: format!("p-{q}-{p}"),
                label: format!("Pad {q}-{p}"),
                queue_id: qid.clone(),
                asset_path: wav.display().to_string(),
                shortcut: None,
            });
        }
    }

    deck_support::save_files(&cfg_path, &cfg);

    let window = cx.open_window(size(px(1280.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = DECK_HEIGHT_MIN_PX);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let max_h = inner_deck_height(DECK_HEIGHT_MIN_PX) + 1.0;
    for card_id in ["bgm-deck-card", "foley-loops-card", "se-queues-card"] {
        let cb = vcx
            .debug_bounds(card_id)
            .unwrap_or_else(|| panic!("missing `{card_id}`"));
        assert!(
            f32::from(cb.size.height) <= max_h,
            "`{card_id}` height={} must be <= {max_h}",
            f32::from(cb.size.height)
        );
    }

    // se-pad-list must NOT collapse to 0 px at min height 96.0 px.
    let pad_list = vcx
        .debug_bounds("se-pad-list")
        .expect("se-pad-list must render");
    assert!(
        f32::from(pad_list.size.height) > 0.0,
        "se-pad-list must not collapse to 0 px at min deck height (got {pad_list:?})"
    );

    // Scroll bgm-deck-card to reach bgm-deck-play and click it.
    let (bgm_card, bgm_play) =
        scroll_until_center_visible(&mut vcx, "bgm-deck-card", "bgm-deck-play");
    assert_center_within_vertical("bgm-deck-play", bgm_play, "bgm-deck-card", bgm_card);
    assert_wcag_target_size("bgm-deck-play", bgm_play);
    click_selector(&mut vcx, "bgm-deck-play");

    // Scroll foley-loops-card to reach the last foley-play-foley-3 and click it.
    let (foley_card, foley_play) =
        scroll_until_center_visible(&mut vcx, "foley-loops-card", "foley-play-foley-3");
    assert_center_within_vertical(
        "foley-play-foley-3",
        foley_play,
        "foley-loops-card",
        foley_card,
    );
    assert_wcag_target_size("foley-play-foley-3", foley_play);
    click_selector(&mut vcx, "foley-play-foley-3");
    let foley_playing = window
        .update(&mut vcx, |app, _, _| {
            app.deck_playback().is_foley_playing("foley-3")
        })
        .unwrap();
    assert!(foley_playing, "clicking foley-play-foley-3 must start loop");

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0219_i3_i4_i5_a2_narrow_reflow_single_scroll_stacked_left_and_drop_noninterference(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("modes");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let wav = dir.join("drop.wav");
    write_test_wav(&wav);

    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    for i in 1..=2 {
        deck_support::add_bgm_track(
            &mut cfg,
            format!("bgm-{i}"),
            format!("BGM {i}"),
            wav.display().to_string(),
        );
        deck_support::add_foley_track(
            &mut cfg,
            format!("foley-{i}"),
            format!("Foley {i}"),
            wav.display().to_string(),
        );
    }
    deck_support::save_files(&cfg_path, &cfg);

    // 1. TwoColumnsStackedLeft (1000x800, min height 96.0 px):
    //    deck-left-stacked-col is bounded and scrolls both bgm-deck-card and foley-loops-card.
    let w_mid = cx.open_window(size(px(1000.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.join("mid"))
    });
    let mut vcx = VisualTestContext::from_window(w_mid.into(), cx);
    w_mid
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = DECK_HEIGHT_MIN_PX);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let max_h = inner_deck_height(DECK_HEIGHT_MIN_PX) + 1.0;
    let left_col = vcx
        .debug_bounds("deck-left-stacked-col")
        .expect("deck-left-stacked-col must render at 1000x800");
    assert!(
        f32::from(left_col.size.height) <= max_h,
        "deck-left-stacked-col height={} must be <= {max_h}",
        f32::from(left_col.size.height)
    );
    let bgm_mid = vcx.debug_bounds("bgm-deck-card").unwrap();
    let foley_mid = vcx.debug_bounds("foley-loops-card").unwrap();
    assert!(
        f32::from(foley_mid.top()) >= f32::from(bgm_mid.bottom()) - 1.0,
        "bgm and foley must stack inside deck-left-stacked-col"
    );
    let (left_after, foley_btn) =
        scroll_until_center_visible(&mut vcx, "deck-left-stacked-col", "foley-play-foley-2");
    assert_center_within_vertical(
        "foley-play-foley-2",
        foley_btn,
        "deck-left-stacked-col",
        left_after,
    );
    let se_mid = vcx.debug_bounds("se-queues-card").unwrap();
    assert!(
        f32::from(se_mid.size.height) <= max_h,
        "right-column se-queues-card height={} must be <= {max_h}",
        f32::from(se_mid.size.height)
    );

    // 2. SingleColumn (760x800, !narrow): deck-cards-grid scrolls naturally expanded cards.
    let w_single = cx.open_window(size(px(760.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            rt_dir.join("single"),
        )
    });
    let mut vcx = VisualTestContext::from_window(w_single.into(), cx);
    w_single
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = DECK_HEIGHT_DEFAULT_PX);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let bgm_s = vcx.debug_bounds("bgm-deck-card").unwrap();
    let foley_s = vcx.debug_bounds("foley-loops-card").unwrap();
    let se_s = vcx.debug_bounds("se-queues-card").unwrap();
    assert!(f32::from(foley_s.top()) >= f32::from(bgm_s.bottom()) - 1.0);
    assert!(f32::from(se_s.top()) >= f32::from(foley_s.bottom()) - 1.0);
    assert!(f32::from(se_s.right()) <= 760.0 + 1e-2);
    let (grid_s, add_s) =
        scroll_until_center_visible(&mut vcx, "deck-cards-grid", "se-empty-add-queue");
    assert_center_within_vertical("se-empty-add-queue", add_s, "deck-cards-grid", grid_s);

    // 3. Narrow reflow (320x640, NarrowReflowPane::Deck): bottom-bgm-se-deck alone scrolls.
    let w_narrow = cx.open_window(size(px(320.0), px(640.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            cfg_path.clone(),
            rt_dir.join("narrow"),
        )
    });
    let mut vcx = VisualTestContext::from_window(w_narrow.into(), cx);
    w_narrow
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_narrow_pane(NarrowReflowPane::Deck);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let deck_n = vcx.debug_bounds("bottom-bgm-se-deck").unwrap();
    let bgm_n = vcx.debug_bounds("bgm-deck-card").unwrap();
    let foley_n = vcx.debug_bounds("foley-loops-card").unwrap();
    let se_n = vcx.debug_bounds("se-queues-card").unwrap();
    assert!(f32::from(deck_n.right()) <= 320.0 + 1e-2);
    assert!(f32::from(bgm_n.right()) <= 320.0 + 1e-2);
    assert!(f32::from(foley_n.right()) <= 320.0 + 1e-2);
    assert!(f32::from(se_n.right()) <= 320.0 + 1e-2);
    assert!(f32::from(foley_n.top()) >= f32::from(bgm_n.bottom()) - 1.0);
    assert!(f32::from(se_n.top()) >= f32::from(foley_n.bottom()) - 1.0);
    let (deck_after, open_n) =
        scroll_until_center_visible(&mut vcx, "bottom-bgm-se-deck", "se-empty-open-assets");
    assert_center_within_vertical(
        "se-empty-open-assets",
        open_n,
        "bottom-bgm-se-deck",
        deck_after,
    );

    // 4. DraggedAsset drop still works with `.overflow_y_scroll()` cards.
    let drop_cfg_path = dir.join("drop.toml");
    let mut drop_cfg = VoxidConfig::default();
    drop_cfg.outputs.push(OutputDevice::new("main", "Main"));
    deck_support::save_files(&drop_cfg_path, &drop_cfg);

    let w_drop = cx.open_window(size(px(1360.0), px(900.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, drop_cfg_path, rt_dir.join("drop"))
    });
    let mut vcx = VisualTestContext::from_window(w_drop.into(), cx);
    w_drop
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.deck_height_px = DECK_HEIGHT_DEFAULT_PX);
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.assets_mut_for_test().catalog_mut_for_test().entries = vec![AudioAssetEntry {
                id: "a-drop".to_string(),
                name: "Drop Clip".to_string(),
                path: wav.display().to_string(),
                category: AudioAssetCategory::Sfx,
                is_manual: true,
            }];
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    drag_selector_to_selector(&mut vcx, "asset-row-a-drop", "bgm-deck-card");
    drag_selector_to_selector(&mut vcx, "asset-row-a-drop", "foley-loops-card");
    w_drop
        .update(&mut vcx, |app, _, _| {
            deck_support::finish_deck_adds(app);
            assert_eq!(app.last_error, None);
            assert_eq!(app.bgm_tracks().len(), 1);
            assert_eq!(app.foley_loop_tracks().len(), 1);
        })
        .unwrap();

    // 5. Static contracts: shared card container, hover style, and density budgets.
    let bgm_se_src = include_str!("../src/app/views/bgm_se.rs");
    assert_eq!(
        bgm_se_src.matches("Self::deck_card_container(").count(),
        3,
        "all 3 deck cards must use Self::deck_card_container"
    );
    assert!(
        !bgm_se_src.contains(".hover("),
        "bgm_se.rs must not call .hover( directly"
    );
    assert_eq!(REGION_DENSITY_BUDGETS.len(), 8);
    assert_eq!(UiRegionId::ALL.len(), 8);
    assert_eq!(
        region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls,
        5
    );
    assert_eq!(
        region_density_budget(UiRegionId::SeQueuesHeader).max_always_visible_controls,
        2
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn root_adr0271_i3_i4_a2_a3_registered_rows_scroll_without_moving_headers(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("many-items");
    let wav = dir.join("tone.wav");
    write_test_wav(&wav);
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    let mut queue = InputDevice::new("se", "SE");
    queue.source_kind = InputSourceKind::SeQueue;
    cfg.inputs.push(queue);
    cfg.se_queues.push(SeQueueConfig {
        id: "se".into(),
        name: "SE".into(),
        max_queue_len: 8,
    });
    let long_name = "Long sound name ".repeat(15);
    for i in 1..=30 {
        deck_support::add_bgm_track(
            &mut cfg,
            format!("bgm-{i}"),
            long_name.clone(),
            wav.display().to_string(),
        );
        deck_support::add_foley_track(
            &mut cfg,
            format!("foley-{i}"),
            long_name.clone(),
            wav.display().to_string(),
        );
        cfg.se_buttons.push(SeButtonConfig {
            id: format!("pad-{i}"),
            label: long_name.clone(),
            queue_id: "se".into(),
            asset_path: wav.display().to_string(),
            shortcut: None,
        });
    }
    cfg.ui_layout.deck_height_px = 260.0;
    cfg.ui_layout.se_panel_collapsed = true;
    let config_path = dir.join("config.toml");
    deck_support::save_files(&config_path, &cfg);
    let window = cx.open_window(size(px(1500.0), px(900.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path.clone(), dir.join("run"))
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("se-panel-collapse").is_none());
    assert!(vcx.debug_bounds("se-queues-status-row").is_some());
    let cards = [
        (
            "bgm-deck-card",
            "bgm-deck-header",
            "bgm-track-scroll",
            "bgm-track-bgm-30",
        ),
        (
            "foley-loops-card",
            "foley-loops-header",
            "foley-track-scroll",
            "foley-play-foley-30",
        ),
        (
            "se-queues-card",
            "se-queues-header",
            "se-content-scroll",
            "se-pad-pad-30",
        ),
    ];
    let bgm_control = vcx.debug_bounds("bgm-deck-play").unwrap();
    let se_toolbar = vcx.debug_bounds("se-pads-toolbar").unwrap();
    for (card, header, list, end) in cards {
        let card_before = vcx.debug_bounds(card).unwrap();
        let header_before = vcx.debug_bounds(header).unwrap();
        let (viewport, tail) = scroll_until_center_visible(&mut vcx, list, end);
        assert_center_within_vertical(end, tail, list, viewport);
        assert_eq!(vcx.debug_bounds(card).unwrap(), card_before);
        assert_eq!(vcx.debug_bounds(header).unwrap(), header_before);
        assert!(tail.right() <= card_before.right() + px(1.0));
        click_selector(&mut vcx, end);
    }
    assert_eq!(vcx.debug_bounds("bgm-deck-play").unwrap(), bgm_control);
    assert_eq!(vcx.debug_bounds("se-pads-toolbar").unwrap(), se_toolbar);
    window
        .update(&mut vcx, |app, _, _| {
            assert!(app.deck_playback().is_bgm_playing());
            assert!(app.deck_playback().is_foley_playing("foley-30"));
            assert_eq!(app.last_error, None);
        })
        .unwrap();
    let wide_card_bounds = cards.map(|(card, _, _, _)| vcx.debug_bounds(card).unwrap());
    let mut twenty_cfg = cfg.clone();
    twenty_cfg.bgm_deck.tracks.truncate(20);
    twenty_cfg.foley_loops.tracks.truncate(20);
    twenty_cfg.se_buttons.truncate(20);
    // Each `config.toml` has its `player.toml` next to it.
    let twenty_path = dir.join("twenty-files").join("config.toml");
    fs::create_dir_all(twenty_path.parent().unwrap()).unwrap();
    deck_support::save_files(&twenty_path, &twenty_cfg);
    let twenty = cx.open_window(size(px(1500.0), px(900.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, twenty_path, dir.join("twenty"))
    });
    let mut vcx = VisualTestContext::from_window(twenty.into(), cx);
    vcx.run_until_parked();
    for (((card, _, list, _), before), end) in cards.into_iter().zip(wide_card_bounds).zip([
        "bgm-track-bgm-20",
        "foley-play-foley-20",
        "se-pad-pad-20",
    ]) {
        assert_eq!(vcx.debug_bounds(card).unwrap(), before);
        let (viewport, tail) = scroll_until_center_visible(&mut vcx, list, end);
        assert_center_within_vertical(end, tail, list, viewport);
        click_selector(&mut vcx, end);
    }

    let narrow = cx.open_window(size(px(320.0), px(640.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            config_path.clone(),
            dir.join("narrow"),
        )
    });
    let mut vcx = VisualTestContext::from_window(narrow.into(), cx);
    narrow
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_narrow_pane(NarrowReflowPane::Deck);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let outer = vcx.debug_bounds("bottom-bgm-se-deck").unwrap();
    for (card, header, list, end) in cards {
        // Scroll in the deck padding so the containing deck moves instead of the list.
        for _ in 0..16 {
            let bounds = vcx.debug_bounds(card).unwrap();
            if bounds.bottom() <= outer.bottom() + px(1.0) {
                break;
            }
            scroll_at(
                &mut vcx,
                point(outer.left() + px(2.0), outer.center().y),
                -48.0,
            );
        }
        let header_before = vcx.debug_bounds(header).unwrap();
        let (viewport, tail) = scroll_until_center_visible(&mut vcx, list, end);
        assert_center_within_vertical(end, tail, list, viewport);
        assert_center_within_vertical(end, tail, "bottom-bgm-se-deck", outer);
        assert_eq!(vcx.debug_bounds(header).unwrap(), header_before);
        click_selector(&mut vcx, end);
        if card == "bgm-deck-card" {
            // Once the inner list reaches its end, continuing the same gesture moves the deck.
            let before = vcx.debug_bounds(header).unwrap();
            for _ in 0..4 {
                if vcx.debug_bounds(header).unwrap().top() < before.top() {
                    break;
                }
                scroll_selector_vertical(&mut vcx, list, -48.0);
            }
            assert!(vcx.debug_bounds(header).unwrap().top() < before.top());
        }
    }
    assert!(
        narrow
            .update(&mut vcx, |app, _, _| app
                .deck_playback()
                .is_foley_playing("foley-30"))
            .unwrap()
    );

    for i in 31..=33 {
        cfg.se_buttons.push(SeButtonConfig {
            id: format!("pad-{i}"),
            label: format!("Pad {i}"),
            queue_id: "se".into(),
            asset_path: wav.display().to_string(),
            shortcut: None,
        });
    }
    let paged_config = dir.join("paged.toml");
    deck_support::save_files(&paged_config, &cfg);
    let paged = cx.open_window(size(px(1500.0), px(900.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, paged_config, dir.join("paged"))
    });
    let mut vcx = VisualTestContext::from_window(paged.into(), cx);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("se-pad-pad-33").is_none());
    click_selector(&mut vcx, "se-page-next");
    let (viewport, tail) =
        scroll_until_center_visible(&mut vcx, "se-content-scroll", "se-pad-pad-33");
    assert_center_within_vertical("se-pad-pad-33", tail, "se-content-scroll", viewport);
    click_selector(&mut vcx, "se-pad-pad-33");

    let _ = fs::remove_dir_all(dir);
}
