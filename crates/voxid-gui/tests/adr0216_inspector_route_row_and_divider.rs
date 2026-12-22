//! Integration tests for root ADR 0216: Inspector route row single-line fit at 1.0x,
//! left-aligned stacked wrap resilience, and pane divider chrome continuity
//! (docs/adr/0216-fix-inspector-route-row-wrap-and-divider-chrome.md).

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Styled, VisualTestContext, Window,
    div, px, size,
};
use voxid::config::{InputDevice, MixerSend, OutputDevice, SendTap, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{CenterPaneMode, IoDirection, SelectionTarget};
use voxid_gui::app::{NarrowReflowPane, VoxidApp};
use voxid_gui::ui::accessibility::TextSpacingSpec;
use voxid_gui::ui::catalog::UiCatalogView;
use voxid_gui::ui::controls::{
    AlignedRouteSlots, ROUTE_LABEL_MIN_W_PX, aligned_route_row_responsive, route_column_toggle,
    route_column_widths_px,
};
use voxid_gui::ui::tokens::{BASE_REM_SIZE_PX, WCAG_TARGET_MIN_PX};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx216-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn shutdown_app(app: &gpui::Entity<VoxidApp>, cx: &mut gpui::TestAppContext, dir: &PathBuf) {
    app.update(cx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(dir);
}

fn sample_route_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("in-1", "Mic 1");
    mic.enabled = true;
    cfg.inputs.push(mic);
    cfg.outputs
        .push(OutputDevice::new("out-long", "FOSTEX USB AUDIO HP-A4"));
    cfg.outputs
        .push(OutputDevice::new("out-virt", "Virtual Out 1"));
    cfg.sends.push(MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-long".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.normalized()
}

struct NarrowRouteHarness {
    avail_w: f32,
}

impl gpui::Render for NarrowRouteHarness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let widths = route_column_widths_px(BASE_REM_SIZE_PX, None);
        div()
            .id("harness-container")
            .debug_selector(|| "harness-container".to_string())
            .w(px(self.avail_w))
            .flex()
            .flex_col()
            .gap_1()
            .child(aligned_route_row_responsive(
                "h-row-conn",
                div()
                    .id("h-label-conn")
                    .debug_selector(|| "h-label-conn".to_string())
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .child("FOSTEX USB AUDIO HP-A4"),
                "h-ctrl-conn",
                AlignedRouteSlots {
                    toggle: route_column_toggle("h-on", "ON", true, widths.toggle_w)
                        .into_any_element(),
                    tap: Some(
                        route_column_toggle("h-tap", "Post", false, widths.tap_w)
                            .into_any_element(),
                    ),
                    step_down: Some(
                        route_column_toggle("h-m", "-3", false, widths.step_w).into_any_element(),
                    ),
                    step_up: Some(
                        route_column_toggle("h-p", "+3", false, widths.step_w).into_any_element(),
                    ),
                },
                widths,
                Some(self.avail_w),
            ))
            .child(aligned_route_row_responsive(
                "h-row-disc",
                div()
                    .id("h-label-disc")
                    .debug_selector(|| "h-label-disc".to_string())
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .child("Virtual Out 1"),
                "h-ctrl-disc",
                AlignedRouteSlots {
                    toggle: route_column_toggle("h-off", "OFF", false, widths.toggle_w)
                        .into_any_element(),
                    tap: None,
                    step_down: None,
                    step_up: None,
                },
                widths,
                Some(self.avail_w),
            ))
    }
}

#[gpui::test]
fn adr0216_i1_a1_normal_1x_330px_route_rows_single_line_without_floating_off(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i1");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_route_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    let input_cid = app.update(cx, |this, cx| {
        let cid = this
            .state
            .channels
            .iter()
            .find(|c| c.direction == IoDirection::Input)
            .expect("input channel")
            .id;
        this.select_target(SelectionTarget::Channel(cid));
        this.set_ui_text_scale(1.0);
        cx.notify();
        cid
    });
    vcx.run_until_parked();
    assert_eq!(input_cid.0, 0);

    let scroll = vcx
        .debug_bounds("inspector-scroll")
        .expect("inspector-scroll bounds");
    let label_0 = vcx
        .debug_bounds("in-route-label-0-0")
        .expect("connected label bounds");
    let label_1 = vcx
        .debug_bounds("in-route-label-0-1")
        .expect("disconnected label bounds");
    let toggle_0 = vcx
        .debug_bounds("in-route-0-0")
        .expect("connected toggle bounds");
    let toggle_1 = vcx
        .debug_bounds("in-route-0-1")
        .expect("disconnected toggle bounds");
    let ctrl_0 = vcx
        .debug_bounds("in-route-controls-0-0")
        .expect("connected controls bounds");
    let ctrl_1 = vcx
        .debug_bounds("in-route-controls-0-1")
        .expect("disconnected controls bounds");

    // Both connected and disconnected rows must stay on a single line at 1.0x / 330px sidebar.
    let dy_0 = (f32::from(label_0.center().y) - f32::from(toggle_0.center().y)).abs();
    let dy_1 = (f32::from(label_1.center().y) - f32::from(toggle_1.center().y)).abs();
    // Centers may differ by one device pixel, because GPUI snaps edges to the 0.5 px grid. A row
    // that wraps differs by at least one line.
    assert!(
        dy_0 <= 0.5,
        "connected row wrapped onto 2 lines: dy={dy_0} ({label_0:?} vs {toggle_0:?})"
    );
    assert!(
        dy_1 <= 0.5,
        "disconnected row wrapped onto 2 lines (floating OFF): dy={dy_1} ({label_1:?} vs {toggle_1:?})"
    );

    // Exact X alignment, right-edge alignment, and default non-expanded cluster width (180.0 px).
    let expected_widths = route_column_widths_px(BASE_REM_SIZE_PX, None);
    assert_eq!(expected_widths.total_w, 180.0);
    assert!(
        (f32::from(ctrl_0.size.width) - 180.0).abs() < 1e-3,
        "expected 180.0 px cluster width, got {:?}",
        ctrl_0.size.width
    );
    assert!(
        (f32::from(ctrl_1.size.width) - 180.0).abs() < 1e-3,
        "expected 180.0 px cluster width, got {:?}",
        ctrl_1.size.width
    );
    assert!(
        (f32::from(toggle_0.origin.x) - f32::from(toggle_1.origin.x)).abs() < 1e-3,
        "ON/OFF X mismatch: {toggle_0:?} vs {toggle_1:?}"
    );
    assert!(
        (f32::from(ctrl_0.right()) - f32::from(ctrl_1.right())).abs() < 1e-3,
        "controls right-edge mismatch: {ctrl_0:?} vs {ctrl_1:?}"
    );

    // Non-overlapping and within inspector-scroll.
    assert!(label_0.right() <= ctrl_0.left() + px(1e-3));
    assert!(label_1.right() <= ctrl_1.left() + px(1e-3));
    assert!(ctrl_0.right() <= scroll.right() + px(1e-3));
    assert!(ctrl_1.right() <= scroll.right() + px(1e-3));

    shutdown_app(&app, cx, &dir);
}

#[gpui::test]
fn adr0216_i2_a2_wcag_text_spacing_and_320px_narrow_resilience(cx: &mut gpui::TestAppContext) {
    let spacing = TextSpacingSpec::wcag_minimum();
    let spaced_widths = route_column_widths_px(BASE_REM_SIZE_PX, Some(spacing));
    assert_eq!(ROUTE_LABEL_MIN_W_PX, 72.0);
    assert_eq!(spaced_widths.total_w, 230.0);
    assert!(
        ROUTE_LABEL_MIN_W_PX + spaced_widths.total_w <= 313.0,
        "spaced threshold {} exceeds 313.0 px",
        ROUTE_LABEL_MIN_W_PX + spaced_widths.total_w
    );

    // 1. UiCatalogView with preview_wcag_spacing = true:
    //    - avail_w = 314.0 -> single row, aligned
    //    - avail_w = 288.0 (preview_narrow_320 = true) -> wrap_stacked, left-aligned, non-clipping
    let cat_win = cx.open_window(size(px(1360.0), px(860.0)), |_window, _cx| {
        UiCatalogView::new()
    });
    let mut cat_vcx = VisualTestContext::from_window(cat_win.into(), cx);
    cat_win
        .update(&mut cat_vcx, |view, _, cx| {
            view.set_preview_text_scale(1.0);
            view.set_preview_wcag_spacing(true);
            view.set_preview_narrow_320(false);
            cx.notify();
        })
        .unwrap();
    cat_vcx.run_until_parked();

    let cat_row_box = cat_vcx
        .debug_bounds("cat-aligned-route-row")
        .expect("cat-aligned-route-row bounds");
    let cat_on = cat_vcx
        .debug_bounds("cat-route-on")
        .expect("cat-route-on bounds");
    let cat_off = cat_vcx
        .debug_bounds("cat-route-off")
        .expect("cat-route-off bounds");
    let cat_cc = cat_vcx
        .debug_bounds("cat-route-controls-connected")
        .expect("cat-route-controls-connected bounds");
    let cat_cd = cat_vcx
        .debug_bounds("cat-route-controls-disconnected")
        .expect("cat-route-controls-disconnected bounds");
    assert!((f32::from(cat_on.origin.x) - f32::from(cat_off.origin.x)).abs() < 1e-3);
    assert!((f32::from(cat_cc.right()) - f32::from(cat_cd.right())).abs() < 1e-3);
    assert!((f32::from(cat_cc.size.width) - 230.0).abs() < 1e-3);
    assert!(cat_cc.right() <= cat_row_box.right() + px(1e-3));
    assert!(cat_cd.right() <= cat_row_box.right() + px(1e-3));

    cat_win
        .update(&mut cat_vcx, |view, _, cx| {
            view.set_preview_narrow_320(true);
            cx.notify();
        })
        .unwrap();
    cat_vcx.run_until_parked();

    let cat_row_box_n = cat_vcx
        .debug_bounds("cat-aligned-route-row")
        .expect("cat-aligned-route-row narrow bounds");
    let cat_on_n = cat_vcx
        .debug_bounds("cat-route-on")
        .expect("cat-route-on narrow bounds");
    let cat_off_n = cat_vcx
        .debug_bounds("cat-route-off")
        .expect("cat-route-off narrow bounds");
    let cat_cc_n = cat_vcx
        .debug_bounds("cat-route-controls-connected")
        .expect("cat-route-controls-connected narrow bounds");
    let cat_cd_n = cat_vcx
        .debug_bounds("cat-route-controls-disconnected")
        .expect("cat-route-controls-disconnected narrow bounds");
    assert!(
        (f32::from(cat_cc_n.origin.x) - f32::from(cat_row_box_n.origin.x)).abs() < 1e-3,
        "stacked catalog controls must be left-aligned: {:?} vs {:?}",
        cat_cc_n,
        cat_row_box_n
    );
    assert!(
        (f32::from(cat_cd_n.origin.x) - f32::from(cat_row_box_n.origin.x)).abs() < 1e-3,
        "stacked catalog disconnected controls must be left-aligned: {:?} vs {:?}",
        cat_cd_n,
        cat_row_box_n
    );
    assert!((f32::from(cat_on_n.origin.x) - f32::from(cat_off_n.origin.x)).abs() < 1e-3);
    assert!((f32::from(cat_cc_n.right()) - f32::from(cat_cd_n.right())).abs() < 1e-3);
    assert!(cat_cc_n.right() <= cat_row_box_n.right() + px(1e-3));
    assert!(cat_cd_n.right() <= cat_row_box_n.right() + px(1e-3));

    // 2. Direct aligned_route_row_responsive at available_w = 220.0 (180.0 <= 220.0 < 252.0, 1.0x).
    let h_win = cx.open_window(size(px(400.0), px(300.0)), |_window, _cx| {
        NarrowRouteHarness { avail_w: 220.0 }
    });
    let mut h_vcx = VisualTestContext::from_window(h_win.into(), cx);
    h_vcx.run_until_parked();

    let h_box = h_vcx.debug_bounds("harness-container").unwrap();
    let h_lbl_c = h_vcx.debug_bounds("h-label-conn").unwrap();
    let h_lbl_d = h_vcx.debug_bounds("h-label-disc").unwrap();
    let h_ctrl_c = h_vcx.debug_bounds("h-ctrl-conn").unwrap();
    let h_ctrl_d = h_vcx.debug_bounds("h-ctrl-disc").unwrap();
    let h_on = h_vcx.debug_bounds("h-on").unwrap();
    let h_off = h_vcx.debug_bounds("h-off").unwrap();

    // Must wrap onto 2 rows, left-aligned, aligned columns, no clipping.
    assert!(h_lbl_c.bottom() <= h_ctrl_c.top() + px(1e-3));
    assert!(h_lbl_d.bottom() <= h_ctrl_d.top() + px(1e-3));
    assert!(
        (f32::from(h_ctrl_c.origin.x) - f32::from(h_box.origin.x)).abs() < 1e-3,
        "stacked harness connected controls must be left-aligned: {h_ctrl_c:?} vs {h_box:?}"
    );
    assert!(
        (f32::from(h_ctrl_d.origin.x) - f32::from(h_box.origin.x)).abs() < 1e-3,
        "stacked harness disconnected controls must be left-aligned: {h_ctrl_d:?} vs {h_box:?}"
    );
    assert!((f32::from(h_on.origin.x) - f32::from(h_off.origin.x)).abs() < 1e-3);
    assert!((f32::from(h_ctrl_c.right()) - f32::from(h_ctrl_d.right())).abs() < 1e-3);
    assert!(h_ctrl_c.right() <= h_box.right() + px(1e-3));
    assert!(h_ctrl_d.right() <= h_box.right() + px(1e-3));

    // 3. VoxidApp at ui_text_scale = 2.0 on 1360x860 and 320x640 reflow:
    //    verify stacked left alignment and column X / right-edge alignment.
    for (label, vw, vh, is_narrow) in [
        ("2x-1360", 1360.0, 860.0, false),
        ("2x-320", 320.0, 640.0, true),
    ] {
        let dir = temp_dir(label);
        let cfg_path = dir.join("config.toml");
        let rt_dir = dir.join("run");
        save_config(&cfg_path, &sample_route_config()).unwrap();

        let window = cx.open_window(size(px(vw), px(vh)), |_window, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        let app = window.root(cx).unwrap();
        vcx.run_until_parked();

        app.update(cx, |this, cx| {
            let cid = this
                .state
                .channels
                .iter()
                .find(|c| c.direction == IoDirection::Input)
                .unwrap()
                .id;
            this.select_target(SelectionTarget::Channel(cid));
            this.set_ui_text_scale(2.0);
            if is_narrow {
                this.layout_mut_for_test()
                    .select_narrow_pane(NarrowReflowPane::Channels);
            }
            cx.notify();
        });
        vcx.run_until_parked();

        let lbl_0 = vcx.debug_bounds("in-route-label-0-0").unwrap();
        let lbl_1 = vcx.debug_bounds("in-route-label-0-1").unwrap();
        let t_0 = vcx.debug_bounds("in-route-0-0").unwrap();
        let t_1 = vcx.debug_bounds("in-route-0-1").unwrap();
        let c_0 = vcx.debug_bounds("in-route-controls-0-0").unwrap();
        let c_1 = vcx.debug_bounds("in-route-controls-0-1").unwrap();

        assert!(
            lbl_0.bottom() <= c_0.top() + px(1e-3),
            "{label}: expected stacked wrap at 2.0x ({lbl_0:?} vs {c_0:?})"
        );
        assert!(
            (f32::from(c_0.origin.x) - f32::from(lbl_0.origin.x)).abs() < 1e-3,
            "{label}: stacked controls not left-aligned with label ({c_0:?} vs {lbl_0:?})"
        );
        assert!(
            (f32::from(c_1.origin.x) - f32::from(lbl_1.origin.x)).abs() < 1e-3,
            "{label}: stacked disconnected controls not left-aligned ({c_1:?} vs {lbl_1:?})"
        );
        assert!((f32::from(t_0.origin.x) - f32::from(t_1.origin.x)).abs() < 1e-3);
        assert!((f32::from(c_0.right()) - f32::from(c_1.right())).abs() < 1e-3);

        shutdown_app(&app, cx, &dir);
    }
}

#[gpui::test]
fn adr0216_i3_a3_divider_preserves_24px_hit_target_without_dark_gap(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i3");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    save_config(&cfg_path, &sample_route_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let app = window.root(cx).unwrap();
    vcx.run_until_parked();

    app.update(cx, |this, cx| {
        this.state.center_pane_mode = CenterPaneMode::Split;
        this.layout_mut_for_test()
            .edit_for_test(|c| c.show_eq_panel = true);
        cx.notify();
    });
    vcx.run_until_parked();

    for id in [
        "split-divider",
        "eq-height-divider",
        "inspector-height-divider",
        "deck-height-divider",
    ] {
        let b = vcx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing debug_bounds for `{id}`"));
        assert!(
            f32::from(b.size.height) >= WCAG_TARGET_MIN_PX - 1e-3,
            "`{id}` height {:?} < {WCAG_TARGET_MIN_PX}",
            b.size.height
        );
    }

    let deck_div = vcx
        .debug_bounds("deck-height-divider")
        .expect("deck-height-divider bounds");
    let deck = vcx
        .debug_bounds("bottom-bgm-se-deck")
        .expect("bottom-bgm-se-deck bounds");
    assert!(
        (f32::from(deck_div.bottom()) - f32::from(deck.top())).abs() <= 1.0,
        "deck-height-divider bottom {:?} != bottom-bgm-se-deck top {:?}",
        deck_div.bottom(),
        deck.top()
    );

    // Structural style checks for divider chrome and non-duplicated border_t_1().
    let inspector_rs = include_str!("../src/app/views/inspector.rs");
    let start = inspector_rs
        .find("pub(in crate::app) fn render_pane_height_divider(")
        .expect("render_pane_height_divider start");
    let end = inspector_rs[start..]
        .find("/// Returns the active states")
        .expect("render_pane_height_divider end");
    let divider_body = &inspector_rs[start..start + end];

    assert!(
        !divider_body.contains(".bg(rgb(BG_WINDOW))"),
        "render_pane_height_divider must not paint a BG_WINDOW dark band"
    );
    assert!(
        divider_body.contains(".group_hover(id, |s| s.bg(rgb(BG_CONTROL_HOVER)))"),
        "render_pane_height_divider must use BG_CONTROL_HOVER on group_hover"
    );
    assert!(divider_body.contains("PaneHeightDragTarget::BottomDeckHeight"));
    assert!(divider_body.contains(".bg(rgb(BG_PANEL))"));
    assert!(divider_body.contains(".border_t_1()"));
    assert!(divider_body.contains(".border_color(rgb(BORDER_SUBTLE))"));
    assert!(divider_body.contains("gpui::Role::Splitter"));
    assert!(divider_body.contains("apply_focus_ring("));
    assert!(divider_body.contains(".min_h(px(WCAG_TARGET_MIN_PX))"));
    assert!(divider_body.contains(".on_key_down("));
    assert_eq!(
        divider_body.matches(".hover(").count(),
        0,
        "render_pane_height_divider must not add direct .hover("
    );

    let bgm_se_rs = include_str!("../src/app/views/bgm_se.rs");
    let deck_start = bgm_se_rs
        .find(".id(\"bottom-bgm-se-deck\")")
        .expect("bottom-bgm-se-deck start");
    let deck_end = bgm_se_rs[deck_start..]
        .find("if narrow {")
        .expect("if narrow branch in render_bottom_bgm_se_deck");
    let deck_common = &bgm_se_rs[deck_start..deck_start + deck_end];
    let deck_narrow_end = bgm_se_rs[deck_start + deck_end..]
        .find("} else {")
        .expect("else branch in render_bottom_bgm_se_deck");
    let deck_narrow = &bgm_se_rs[deck_start + deck_end..deck_start + deck_end + deck_narrow_end];
    let deck_wide_end = bgm_se_rs[deck_start + deck_end + deck_narrow_end..]
        .find('}')
        .expect("end of else branch");
    let deck_wide = &bgm_se_rs[deck_start + deck_end + deck_narrow_end
        ..deck_start + deck_end + deck_narrow_end + deck_wide_end];

    assert!(
        !deck_common.contains(".border_t_1()"),
        "bottom-bgm-se-deck must not unconditionally apply .border_t_1() in ThreePane mode"
    );
    assert!(
        deck_narrow.contains(".border_t_1()"),
        "bottom-bgm-se-deck must keep .border_t_1() in narrow SinglePane mode"
    );
    assert!(
        !deck_wide.contains(".border_t_1()"),
        "bottom-bgm-se-deck must omit duplicate .border_t_1() in ThreePane mode"
    );
    assert_eq!(bgm_se_rs.matches(".hover(").count(), 0);

    shutdown_app(&app, cx, &dir);
}
