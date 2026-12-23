//! Tests for root ADR 0178 Phase 2b (PR-3): unified overlay frames, modal occlusion,
//! `BACKDROP_MODAL`, and all 8 pointer/scroll event blockers (`I2`).

#![cfg(not(target_arch = "wasm32"))]

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollDelta, ScrollEvent,
    ScrollSource, Styled, TouchPhase, VisualTestContext, Window, div, point, px, size,
};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::file_source::DecodedAudioClip;
use voxid::fs::save_config;
use voxid_gui::app::{
    QuitConfirmationState, QuitGuardReason, QuitRequestSource, QuitTargetMode, VoxidApp,
    WaveformEditorSession, build_quit_confirmation_plan,
};
use voxid_gui::tray::RestartConfirmationState;
use voxid_gui::ui::overlay::{
    ConfirmDialogFrame, ContextMenuFrame, ModalFrame, ModalFrameSpec, ToastBanner, TooltipCard,
};
use voxid_gui::ui::tokens::{ACCENT_AMBER, ACCENT_RED, BORDER_SUBTLE};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0178-overlays-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Default, Clone)]
struct EventCounters {
    down_left: Rc<Cell<usize>>,
    down_right: Rc<Cell<usize>>,
    down_middle: Rc<Cell<usize>>,
    up_left: Rc<Cell<usize>>,
    up_right: Rc<Cell<usize>>,
    up_middle: Rc<Cell<usize>>,
    mouse_move: Rc<Cell<usize>>,
    scroll: Rc<Cell<usize>>,
}

impl EventCounters {
    fn total(&self) -> usize {
        self.down_left.get()
            + self.down_right.get()
            + self.down_middle.get()
            + self.up_left.get()
            + self.up_right.get()
            + self.up_middle.get()
            + self.mouse_move.get()
            + self.scroll.get()
    }

    fn attach_to(&self, el: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
        let dl = Rc::clone(&self.down_left);
        let dr = Rc::clone(&self.down_right);
        let dm = Rc::clone(&self.down_middle);
        let ul = Rc::clone(&self.up_left);
        let ur = Rc::clone(&self.up_right);
        let um = Rc::clone(&self.up_middle);
        let mm = Rc::clone(&self.mouse_move);
        let sc = Rc::clone(&self.scroll);
        el.on_mouse_down(MouseButton::Left, move |_, _, _| dl.set(dl.get() + 1))
            .on_mouse_down(MouseButton::Right, move |_, _, _| dr.set(dr.get() + 1))
            .on_mouse_down(MouseButton::Middle, move |_, _, _| dm.set(dm.get() + 1))
            .on_mouse_up(MouseButton::Left, move |_, _, _| ul.set(ul.get() + 1))
            .on_mouse_up(MouseButton::Right, move |_, _, _| ur.set(ur.get() + 1))
            .on_mouse_up(MouseButton::Middle, move |_, _, _| um.set(um.get() + 1))
            .on_mouse_move(move |_, _, _| mm.set(mm.get() + 1))
            .on_scroll(move |_, _, _| sc.set(sc.get() + 1))
    }

    fn assert_all_zero(&self, ctx_label: &str) {
        assert_eq!(self.down_left.get(), 0, "{ctx_label}: left down leaked");
        assert_eq!(self.down_right.get(), 0, "{ctx_label}: right down leaked");
        assert_eq!(self.down_middle.get(), 0, "{ctx_label}: middle down leaked");
        assert_eq!(self.up_left.get(), 0, "{ctx_label}: left up leaked");
        assert_eq!(self.up_right.get(), 0, "{ctx_label}: right up leaked");
        assert_eq!(self.up_middle.get(), 0, "{ctx_label}: middle up leaked");
        assert_eq!(self.mouse_move.get(), 0, "{ctx_label}: mouse move leaked");
        assert_eq!(self.scroll.get(), 0, "{ctx_label}: scroll leaked");
    }
}

fn simulate_all_8_events(vcx: &mut VisualTestContext, pos: Point<Pixels>) {
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        vcx.simulate_event(MouseDownEvent {
            position: pos,
            modifiers: Modifiers::none(),
            button,
            click_count: 1,
            first_mouse: false,
        });
        vcx.simulate_event(MouseUpEvent {
            position: pos,
            modifiers: Modifiers::none(),
            button,
            click_count: 1,
        });
    }
    vcx.simulate_event(MouseMoveEvent {
        position: pos,
        pressed_button: None,
        modifiers: Modifiers::none(),
    });
    vcx.simulate_event(ScrollEvent {
        position: pos,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-24.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    vcx.run_until_parked();
}

fn simulate_7_non_left_down_events(vcx: &mut VisualTestContext, pos: Point<Pixels>) {
    for button in [MouseButton::Right, MouseButton::Middle] {
        vcx.simulate_event(MouseDownEvent {
            position: pos,
            modifiers: Modifiers::none(),
            button,
            click_count: 1,
            first_mouse: false,
        });
    }
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        vcx.simulate_event(MouseUpEvent {
            position: pos,
            modifiers: Modifiers::none(),
            button,
            click_count: 1,
        });
    }
    vcx.simulate_event(MouseMoveEvent {
        position: pos,
        pressed_button: None,
        modifiers: Modifiers::none(),
    });
    vcx.simulate_event(ScrollEvent {
        position: pos,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-24.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    vcx.run_until_parked();
}

#[derive(Clone, Copy)]
enum TestOverlayMode {
    ModalWithBackdropDismiss,
    ConfirmTwoChoice,
    ConfirmThreeChoice,
    ContextMenu,
    Toast,
    Tooltip,
}

struct OverlayHarness {
    mode: TestOverlayMode,
    canvas_counters: EventCounters,
    backdrop_left_hits: Rc<Cell<usize>>,
    card_label: Rc<RefCell<&'static str>>,
}

impl Render for OverlayHarness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let canvas = self
            .canvas_counters
            .attach_to(div().id("canvas-beneath").size_full());
        let root = div().relative().size_full().child(canvas);

        match self.mode {
            TestOverlayMode::ModalWithBackdropDismiss => {
                let hits = Rc::clone(&self.backdrop_left_hits);
                let frame = ModalFrame::new(ModalFrameSpec {
                    backdrop_id: "test-modal-backdrop",
                    card_id: "test-modal-card",
                    width_px: 360.0,
                    max_height_px: Some(240.0),
                    border_color: BORDER_SUBTLE,
                })
                .on_backdrop_mouse_down(move |_, _, _| {
                    hits.set(hits.get() + 1);
                })
                .child(div().child(*self.card_label.borrow()));
                root.child(frame)
            }
            TestOverlayMode::ConfirmTwoChoice => {
                let dialog = ConfirmDialogFrame::new(
                    ModalFrameSpec {
                        backdrop_id: "test-confirm2-backdrop",
                        card_id: "test-confirm2-card",
                        width_px: 380.0,
                        max_height_px: None,
                        border_color: ACCENT_RED,
                    },
                    "Delete Item?",
                )
                .body("This action cannot be undone.")
                .action(
                    div()
                        .id("confirm2-cancel")
                        .debug_selector(|| "confirm2-cancel".to_string())
                        .child("Cancel"),
                )
                .action(
                    div()
                        .id("confirm2-ok")
                        .debug_selector(|| "confirm2-ok".to_string())
                        .child("Delete"),
                );
                root.child(dialog)
            }
            TestOverlayMode::ConfirmThreeChoice => {
                let dialog = ConfirmDialogFrame::new(
                    ModalFrameSpec {
                        backdrop_id: "test-confirm3-backdrop",
                        card_id: "test-confirm3-card",
                        width_px: 520.0,
                        max_height_px: None,
                        border_color: ACCENT_AMBER,
                    },
                    "Recording Active",
                )
                .body_lines(["Line 1", "Line 2"])
                .action(
                    div()
                        .id("confirm3-cancel")
                        .debug_selector(|| "confirm3-cancel".to_string())
                        .child("Cancel"),
                )
                .action(
                    div()
                        .id("confirm3-keep")
                        .debug_selector(|| "confirm3-keep".to_string())
                        .child("Keep Running"),
                )
                .action(
                    div()
                        .id("confirm3-stop")
                        .debug_selector(|| "confirm3-stop".to_string())
                        .child("Stop & Quit"),
                );
                root.child(dialog)
            }
            TestOverlayMode::ContextMenu => {
                let menu = ContextMenuFrame::new("test-context-menu", 120.0, 100.0)
                    .width_px(180.0)
                    .child(div().id("menu-item-1").h(px(28.0)).child("Action"));
                root.child(menu)
            }
            TestOverlayMode::Toast => {
                let toast = ToastBanner::new("test-toast", "Saved")
                    .action(div().id("toast-undo").h(px(24.0)).child("Undo"));
                root.child(toast)
            }
            TestOverlayMode::Tooltip => {
                let tip = TooltipCard::new(80.0, 80.0, 220.0, "Title").description("Body");
                root.child(tip)
            }
        }
    }
}

#[gpui::test]
async fn adr0178_i2_modal_frame_occludes_and_blocks_all_8_events(cx: &mut gpui::TestAppContext) {
    let canvas_counters = EventCounters::default();
    let backdrop_hits = Rc::new(Cell::new(0usize));
    let counters_ref = canvas_counters.clone();
    let hits_ref = Rc::clone(&backdrop_hits);

    let window = cx.open_window(size(px(800.0), px(600.0)), |_w, _cx| OverlayHarness {
        mode: TestOverlayMode::ModalWithBackdropDismiss,
        canvas_counters: counters_ref.clone(),
        backdrop_left_hits: Rc::clone(&hits_ref),
        card_label: Rc::new(RefCell::new("Card")),
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("test-modal-backdrop").is_some());
    let card_bounds = vcx
        .debug_bounds("test-modal-card")
        .expect("modal card bounds must exist");

    // All 8 events on the backdrop outside the card must never reach canvas beneath.
    let backdrop_pt = point(px(16.0), px(16.0));
    simulate_all_8_events(&mut vcx, backdrop_pt);
    canvas_counters.assert_all_zero("modal backdrop");
    assert_eq!(backdrop_hits.get(), 1, "backdrop left-down handler fires");

    // All 8 events inside the card must neither leak to canvas nor trigger backdrop dismiss.
    simulate_all_8_events(&mut vcx, card_bounds.center());
    canvas_counters.assert_all_zero("modal card");
    assert_eq!(
        backdrop_hits.get(),
        1,
        "card click must stop before backdrop handler"
    );
}

#[gpui::test]
async fn adr0178_i2_confirm_dialog_two_and_three_choices_block_all_events(
    cx: &mut gpui::TestAppContext,
) {
    for (mode, expected_ids, backdrop_id, card_id) in [
        (
            TestOverlayMode::ConfirmTwoChoice,
            &["confirm2-cancel", "confirm2-ok"][..],
            "test-confirm2-backdrop",
            "test-confirm2-card",
        ),
        (
            TestOverlayMode::ConfirmThreeChoice,
            &["confirm3-cancel", "confirm3-keep", "confirm3-stop"][..],
            "test-confirm3-backdrop",
            "test-confirm3-card",
        ),
    ] {
        let canvas_counters = EventCounters::default();
        let counters_ref = canvas_counters.clone();
        let window = cx.open_window(size(px(800.0), px(600.0)), |_w, _cx| OverlayHarness {
            mode,
            canvas_counters: counters_ref.clone(),
            backdrop_left_hits: Rc::new(Cell::new(0)),
            card_label: Rc::new(RefCell::new("")),
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        assert!(vcx.debug_bounds(backdrop_id).is_some());
        assert!(vcx.debug_bounds(card_id).is_some());
        for id in expected_ids {
            assert!(vcx.debug_bounds(id).is_some(), "missing action {id}");
        }

        simulate_all_8_events(&mut vcx, point(px(16.0), px(16.0)));
        canvas_counters.assert_all_zero(backdrop_id);
        assert_eq!(canvas_counters.total(), 0);
    }
}

#[gpui::test]
async fn adr0178_i2_context_menu_toast_and_tooltip_frames(cx: &mut gpui::TestAppContext) {
    // ContextMenuFrame isolates events within its bounds while allowing outside clicks through.
    let menu_counters = EventCounters::default();
    let mc_ref = menu_counters.clone();
    let window = cx.open_window(size(px(800.0), px(600.0)), |_w, _cx| OverlayHarness {
        mode: TestOverlayMode::ContextMenu,
        canvas_counters: mc_ref.clone(),
        backdrop_left_hits: Rc::new(Cell::new(0)),
        card_label: Rc::new(RefCell::new("")),
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let menu_bounds = vcx
        .debug_bounds("test-context-menu")
        .expect("context menu bounds must exist");
    simulate_all_8_events(&mut vcx, menu_bounds.center());
    menu_counters.assert_all_zero("inside context menu");

    vcx.simulate_event(MouseDownEvent {
        position: point(px(12.0), px(12.0)),
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();
    assert_eq!(menu_counters.down_left.get(), 1);

    // ToastBanner blocks pointer/scroll inside its bounds.
    let toast_counters = EventCounters::default();
    let tc_ref = toast_counters.clone();
    let toast_window = cx.open_window(size(px(800.0), px(600.0)), |_w, _cx| OverlayHarness {
        mode: TestOverlayMode::Toast,
        canvas_counters: tc_ref.clone(),
        backdrop_left_hits: Rc::new(Cell::new(0)),
        card_label: Rc::new(RefCell::new("")),
    });
    let mut tvcx = VisualTestContext::from_window(toast_window.into(), cx);
    tvcx.run_until_parked();

    let toast_bounds = tvcx
        .debug_bounds("test-toast")
        .expect("toast bounds must exist");
    tvcx.simulate_event(MouseDownEvent {
        position: toast_bounds.center(),
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    tvcx.simulate_event(ScrollEvent {
        position: toast_bounds.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-12.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    tvcx.run_until_parked();
    toast_counters.assert_all_zero("inside toast");

    // TooltipCard renders without panicking and does not block events beneath.
    let tip_counters = EventCounters::default();
    let tip_ref = tip_counters.clone();
    let tip_window = cx.open_window(size(px(800.0), px(600.0)), |_w, _cx| OverlayHarness {
        mode: TestOverlayMode::Tooltip,
        canvas_counters: tip_ref.clone(),
        backdrop_left_hits: Rc::new(Cell::new(0)),
        card_label: Rc::new(RefCell::new("")),
    });
    let mut pvcx = VisualTestContext::from_window(tip_window.into(), cx);
    pvcx.run_until_parked();
    pvcx.simulate_event(MouseDownEvent {
        position: point(px(90.0), px(90.0)),
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    pvcx.run_until_parked();
    assert_eq!(tip_counters.down_left.get(), 1);
}

#[gpui::test]
async fn adr0178_i2_all_app_modals_use_modal_frame_and_block_canvas_leakage(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("app-modals");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let wav_path = dir.join("sample.wav");

    let window = cx.open_window(size(px(1280.0), px(800.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Locate an interactive top-bar control covered by every full-screen modal backdrop.
    let selector_pos = vcx
        .debug_bounds("config-profile-selector")
        .expect("config-profile-selector must exist")
        .center();

    type ModalSetup = (
        &'static str,
        &'static str,
        &'static str,
        bool,
        Box<dyn Fn(&mut VoxidApp, &PathBuf)>,
    );
    let modals: Vec<ModalSetup> = vec![
        (
            "settings",
            "settings-panel-overlay",
            "settings-panel-modal",
            false,
            Box::new(|app, _| app.toggle_settings_panel()),
        ),
        (
            "config-profile-manage",
            "config-profile-manage-backdrop",
            "config-profile-manage-modal",
            false,
            Box::new(|app, _| app.open_config_profile_manage_modal()),
        ),
        (
            "degraded-diagnosis",
            "degraded-diagnosis-backdrop",
            "degraded-diagnosis-modal",
            true,
            Box::new(|app, _| app.open_degraded_diagnosis_modal()),
        ),
        (
            "restart-confirm",
            "restart-confirm-backdrop",
            "restart-confirm-card",
            false,
            Box::new(|app, _| {
                app.ui
                    .open_overlay(voxid_gui::app::OverlayState::RestartConfirmation(
                        RestartConfirmationState {
                            recording_elapsed_ms: 12_000,
                        },
                    ))
                    .unwrap();
            }),
        ),
        (
            "quit-confirm",
            "quit-confirm-backdrop",
            "quit-confirm-card",
            false,
            Box::new(|app, _| {
                let plan = build_quit_confirmation_plan(
                    QuitTargetMode::DetachKeepDaemon,
                    vec![QuitGuardReason::RecordingActive { elapsed_ms: 5_000 }],
                )
                .unwrap();
                app.ui
                    .open_overlay(voxid_gui::app::OverlayState::QuitConfirmation(
                        QuitConfirmationState {
                            source: QuitRequestSource::CmdQ,
                            plan,
                        },
                    ))
                    .unwrap();
            }),
        ),
        (
            "consent",
            "consent-modal-backdrop",
            "consent-modal-card",
            false,
            Box::new(|app, _| {
                app.request_uninstall_driver_consent();
                assert!(app.ui.consent_prompt().is_some());
            }),
        ),
        (
            "chain-export",
            "chain-export-backdrop",
            "chain-export-modal",
            false,
            Box::new(|app, _| app.open_chain_export_modal()),
        ),
        (
            "chain-import",
            "chain-import-backdrop",
            "chain-import-modal",
            false,
            Box::new(|app, _| app.open_chain_import_modal()),
        ),
        (
            "chain-preview",
            "chain-preview-backdrop",
            "chain-preview-modal",
            false,
            Box::new(|app, _| {
                let (_preset, toml) = app.build_portable_chain_export().unwrap();
                app.stage_portable_chain_import_str(&toml).unwrap();
            }),
        ),
        (
            "foley-editor",
            "foley-editor-overlay",
            "foley-editor-modal",
            false,
            Box::new(|app, wav| {
                let clip = DecodedAudioClip {
                    sample_rate_hz: 48_000,
                    frames: Arc::from(vec![[0.1_f32, 0.1_f32]; 1024]),
                };
                app.ui
                    .open_overlay(voxid_gui::app::OverlayState::FoleyEditor(Box::new(
                        WaveformEditorSession::from_clip(
                            wav.clone(),
                            "sample.wav".to_string(),
                            clip,
                        ),
                    )))
                    .unwrap();
            }),
        ),
    ];

    for (name, backdrop_id, card_id, dismiss_on_backdrop_left_down, open_fn) in modals {
        window
            .update(&mut vcx, |app, _w, cx| {
                // Reset all modal/menu states cleanly before opening the target modal.
                app.close_config_profile_menu();
                app.ui.close_overlay();
                app.close_chain_export_modal();
                app.close_chain_import_modal();
                app.close_foley_editor_force();

                open_fn(app, &wav_path);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let backdrop_bounds = vcx
            .debug_bounds(backdrop_id)
            .unwrap_or_else(|| panic!("{name}: missing backdrop debug_bounds `{backdrop_id}`"));
        let card_bounds = vcx
            .debug_bounds(card_id)
            .unwrap_or_else(|| panic!("{name}: missing card debug_bounds `{card_id}`"));
        assert!(
            backdrop_bounds.contains(&selector_pos),
            "{name}: backdrop must cover selector coordinate {selector_pos:?}"
        );
        assert!(
            !card_bounds.contains(&selector_pos),
            "{name}: selector coordinate {selector_pos:?} must lie on backdrop outside card {card_bounds:?}"
        );

        if dismiss_on_backdrop_left_down {
            simulate_7_non_left_down_events(&mut vcx, selector_pos);
            window
                .read_with(&vcx, |app, _| {
                    assert!(
                        app.ui.is_degraded_diagnosis_open(),
                        "{name}: non-left-down events must not dismiss modal"
                    );
                    assert!(
                        app.active_context_menu().is_none(),
                        "{name}: non-left-down events leaked to config-profile-selector"
                    );
                })
                .unwrap();
            vcx.simulate_event(MouseDownEvent {
                position: selector_pos,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            });
            vcx.run_until_parked();
            window
                .read_with(&vcx, |app, _| {
                    assert!(!app.ui.is_degraded_diagnosis_open());
                    assert!(
                        app.active_context_menu().is_none(),
                        "{name}: backdrop left click leaked to config-profile-selector beneath"
                    );
                })
                .unwrap();
        } else {
            simulate_all_8_events(&mut vcx, selector_pos);
            window
                .read_with(&vcx, |app, _| {
                    assert!(
                        app.active_context_menu().is_none(),
                        "{name}: backdrop events leaked to config-profile-selector beneath"
                    );
                })
                .unwrap();
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

fn extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
    let start = src
        .find(fn_sig)
        .unwrap_or_else(|| panic!("missing function signature `{fn_sig}`"));
    let brace_open = start
        + src[start..]
            .find('{')
            .unwrap_or_else(|| panic!("missing opening brace for `{fn_sig}`"));
    let mut depth = 0usize;
    for (idx, ch) in src[brace_open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &src[brace_open..=brace_open + idx];
                }
            }
            _ => {}
        }
    }
    panic!("unclosed brace for `{fn_sig}`");
}

#[test]
fn adr0178_i2_a1_static_overlay_contract_and_no_legacy_backdrops() {
    let overlay_rs = include_str!("../src/ui/overlay.rs");
    let app_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/app");
    fn read_rs_tree(dir: &std::path::Path, out: &mut String) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read_rs_tree(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
                && path.file_name().and_then(|n| n.to_str()) != Some("tests.rs")
            {
                out.push_str(&fs::read_to_string(&path).unwrap());
                out.push('\n');
            }
        }
    }
    let mut app_combined = String::new();
    read_rs_tree(&app_dir, &mut app_combined);
    let app_rs = app_combined.as_str();
    let chain_owned = [
        include_str!("../src/features/chain_ui.rs"),
        include_str!("../src/app/views/chain_ui.rs"),
    ]
    .join("\n");
    let chain_rs = chain_owned.as_str();
    let foley_owned = [
        include_str!("../src/features/foley_editor.rs"),
        include_str!("../src/app/views/foley_editor.rs"),
    ]
    .join("\n");
    let foley_rs = foley_owned.as_str();

    // 1. ui/overlay.rs centralizes .occlude(), BACKDROP_MODAL, and all 8 event blockers.
    assert!(overlay_rs.contains(".occlude()"));
    assert!(overlay_rs.contains("rgba(BACKDROP_MODAL)"));
    assert!(overlay_rs.contains(".on_mouse_down(MouseButton::Left,"));
    assert!(overlay_rs.contains(".on_mouse_down(MouseButton::Right,"));
    assert!(overlay_rs.contains(".on_mouse_down(MouseButton::Middle,"));
    assert!(overlay_rs.contains(".on_mouse_up(MouseButton::Left,"));
    assert!(overlay_rs.contains(".on_mouse_up(MouseButton::Right,"));
    assert!(overlay_rs.contains(".on_mouse_up(MouseButton::Middle,"));
    assert!(overlay_rs.contains(".on_mouse_move("));
    assert!(overlay_rs.contains(".on_scroll("));

    // 2. Zero legacy backdrop literals or direct BACKDROP_MODAL paints outside ui/overlay.rs.
    for (file, src) in [
        ("app.rs", app_rs),
        ("chain_ui.rs", chain_rs),
        ("foley_editor.rs", foley_rs),
    ] {
        for forbidden in [
            "0x0000_00aa",
            "0x000000aa",
            "0x090d16cc",
            ".bg(rgba(BACKDROP_MODAL))",
        ] {
            assert!(
                !src.contains(forbidden),
                "{file} must not contain legacy modal backdrop `{forbidden}`"
            );
        }
    }

    // 3. All 10 modal renderers route through ModalFrame or ConfirmDialogFrame.
    for (file, src, sig, expected_ctor) in [
        (
            "app.rs",
            app_rs,
            "pub(in crate::app) fn render_settings_panel(",
            "ModalFrame::new(",
        ),
        (
            "app.rs",
            app_rs,
            "pub(in crate::app) fn render_config_profile_manage_modal(",
            "ModalFrame::new(",
        ),
        (
            "app.rs",
            app_rs,
            "pub(in crate::app) fn render_degraded_diagnosis_modal(",
            "ModalFrame::new(",
        ),
        (
            "app.rs",
            app_rs,
            "pub(in crate::app) fn render_restart_confirmation_modal(",
            "ConfirmDialogFrame::new(",
        ),
        (
            "app.rs",
            app_rs,
            "pub(in crate::app) fn render_quit_confirmation_modal(",
            "ConfirmDialogFrame::new(",
        ),
        (
            "app.rs",
            app_rs,
            "pub(in crate::app) fn render_consent_modal(",
            "ConfirmDialogFrame::new(",
        ),
        (
            "chain_ui.rs",
            chain_rs,
            "pub(crate) fn render_chain_export_modal(",
            "ModalFrame::new(",
        ),
        (
            "chain_ui.rs",
            chain_rs,
            "pub(crate) fn render_chain_import_modal(",
            "ModalFrame::new(",
        ),
        (
            "chain_ui.rs",
            chain_rs,
            "pub(crate) fn render_chain_preview_modal(",
            "ModalFrame::new(",
        ),
        (
            "foley_editor.rs",
            foley_rs,
            "pub fn render_foley_editor_modal(",
            "ModalFrame::new(",
        ),
    ] {
        let body = extract_fn_body(src, sig);
        assert!(
            body.contains(expected_ctor),
            "{file} `{sig}` must construct its modal via `{expected_ctor}`"
        );
    }

    // 4. Confirm no reverse imports in crates/voxid-gui/src/ui/.
    let ui_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    for entry in fs::read_dir(&ui_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let content = fs::read_to_string(&path).unwrap();
            assert!(
                !content.contains("crate::app"),
                "{} must not import crate::app",
                path.display()
            );
        }
    }
}
