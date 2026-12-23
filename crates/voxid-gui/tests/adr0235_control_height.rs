//! Tests for root ADR 0235: every operable control takes its height from one value.

#![cfg(not(target_arch = "wasm32"))]

#[path = "support/control_height_scan.rs"]
mod control_height_scan;
mod deck_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use control_height_scan::{Finding, Violation, id_sources, scan};
use gpui::{
    Context, IntoElement, Modifiers, MouseButton, ParentElement, Render, Styled, VisualTestContext,
    Window, WindowHandle, div, px, size,
};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{
    AudioAssetCategory, AudioGraphConfig, ChannelGroup, GraphNodeConfig, GraphNodeKind, GroupKind,
    InputDevice, InputSourceKind, NodeGroupConfig, NodePosition, OutputDevice, SeButtonConfig,
    SeQueueConfig, VoiceTuningMode, VoxidConfig,
};
use voxid::engine::audio_edit::encode_wav_f32_stereo;
use voxid::fs::{save_config, save_profile};
use voxid::ui_state::{CenterPaneMode, IoDirection, SelectionTarget, SidebarTab, WaveformScope};
use voxid_gui::app::{AssetTextField, PickerKind, SettingsTab, VoxidApp};
use voxid_gui::ui::tokens::{TEXT_PRIMARY, WCAG_TARGET_MIN_PX};
use voxid_gui::ui::{
    AddNodePaletteMenuSpec, ButtonVariant, CONTROL_HEIGHT_EXCEPTIONS, CollapsibleDetailsSpec,
    OverflowMenuSpec, add_node_palette_trigger, button, button_disabled, button_scaled,
    button_with_icon, collapsible_details_toggle, control_height_px, icon_button, on_off_toggle,
    on_off_toggle_scaled, overflow_menu_trigger, pill_button, pill_button_danger,
    pill_button_disabled, pill_button_menu_item, pill_button_scaled, pill_button_with_icon,
    pill_icon_button, rem_size_px_for_scale, render_close_icon, route_column_toggle,
    small_icon_toggle, small_toggle, small_toggle_disabled, small_toggle_scaled,
    small_toggle_with_icon,
};

const TEXT_SCALES: [f32; 3] = [1.0, 1.5, 2.0];

#[test]
fn adr0235_i4_a1_control_height_px_boundaries() {
    for (scale, text_scale, expected) in [
        (1.0, 1.0, 32.0),
        (1.0, 1.5, 48.0),
        (1.0, 2.0, 64.0),
        // Out-of-range text scales.
        (1.0, 0.5, 32.0),
        (1.0, 3.0, 64.0),
        (1.0, f32::NAN, 32.0),
        // Node editor zoom: shrinks to the 24 px floor and never grows.
        (0.5, 1.0, 24.0),
        (0.5, 2.0, 32.0),
        (2.0, 1.0, 32.0),
        (f32::NAN, 1.0, 32.0),
    ] {
        assert_eq!(
            control_height_px(scale, text_scale),
            expected,
            "scale={scale}, text_scale={text_scale}"
        );
    }
}

/// Renders every shared control next to each other, without stretching them.
struct ComponentHarness {
    text_scale: f32,
    zoom: f32,
}

const COMPONENT_IDS: [&str; 21] = [
    "c-button",
    "c-button-disabled",
    "c-button-with-icon",
    "c-icon-button",
    "c-pill-button",
    "c-pill-danger",
    "c-pill-menu-item",
    "c-pill-disabled",
    "c-pill-with-icon",
    "c-pill-icon",
    "c-small-toggle",
    "c-small-toggle-off",
    "c-small-toggle-disabled",
    "c-small-icon-toggle",
    "c-small-with-icon",
    "c-on-off",
    "c-route",
    "c-overflow",
    "c-details",
    "c-add-node",
    "c-small-again",
];
const SCALED_IDS: [&str; 4] = ["z-button", "z-pill", "z-small", "z-on-off"];

impl Render for ComponentHarness {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(rem_size_px_for_scale(self.text_scale)));
        let icon = || render_close_icon(TEXT_PRIMARY);
        div()
            .size_full()
            .flex()
            .flex_wrap()
            .items_start()
            .content_start()
            .gap_1()
            .child(button("c-button", "Button", ButtonVariant::Primary))
            .child(button_disabled("c-button-disabled", "Button"))
            .child(button_with_icon(
                "c-button-with-icon",
                icon(),
                "Button",
                ButtonVariant::Ghost,
            ))
            .child(icon_button(
                "c-icon-button",
                icon(),
                "Close",
                ButtonVariant::Secondary,
            ))
            .child(pill_button("c-pill-button", "Pill", true))
            .child(pill_button_danger("c-pill-danger", "Pill"))
            .child(pill_button_menu_item("c-pill-menu-item", "Pill"))
            .child(pill_button_disabled("c-pill-disabled", "Pill"))
            .child(pill_button_with_icon(
                "c-pill-with-icon",
                icon(),
                "Pill",
                false,
            ))
            .child(pill_icon_button("c-pill-icon", icon(), "Pill", false))
            .child(small_toggle("c-small-toggle", "Play", true))
            .child(small_toggle("c-small-toggle-off", "Play", false))
            .child(small_toggle_disabled("c-small-toggle-disabled", "Play"))
            .child(small_icon_toggle(
                "c-small-icon-toggle",
                icon(),
                "Close",
                false,
            ))
            .child(small_toggle_with_icon(
                "c-small-with-icon",
                icon(),
                "Play",
                false,
            ))
            .child(on_off_toggle("c-on-off", true))
            .child(route_column_toggle("c-route", "Post", false, 120.0))
            .child(overflow_menu_trigger(
                OverflowMenuSpec {
                    trigger_id: "c-overflow",
                    trigger_label: "More",
                    menu_id: "c-overflow-menu",
                },
                false,
            ))
            .child(collapsible_details_toggle(CollapsibleDetailsSpec {
                toggle_id: "c-details",
                summary_label: "Details",
                expanded: false,
            }))
            .child(add_node_palette_trigger(
                AddNodePaletteMenuSpec {
                    trigger_id: "c-add-node",
                    menu_id: "c-add-node-menu",
                    categories: &[],
                },
                false,
            ))
            .child(small_toggle("c-small-again", "Play", false))
            .child(button_scaled(
                "z-button",
                "Go",
                ButtonVariant::Primary,
                self.zoom,
            ))
            .child(pill_button_scaled("z-pill", "Ungroup", false, self.zoom))
            .child(small_toggle_scaled("z-small", "BYP", false, self.zoom))
            .child(on_off_toggle_scaled("z-on-off", false, self.zoom))
            .child(div().w(px(90.0 * self.text_scale)).child(pill_button(
                "c-wrapped",
                "Two\nlines",
                false,
            )))
    }
}

fn bounds(vcx: &mut VisualTestContext, id: &str) -> gpui::Bounds<gpui::Pixels> {
    // `debug_bounds` wants a `'static` selector.
    vcx.debug_bounds(Box::leak(id.to_string().into_boxed_str()))
        .unwrap_or_else(|| panic!("missing debug_bounds for `{id}`"))
}

fn assert_height(vcx: &mut VisualTestContext, id: &str, expected: f32, at: &str) {
    let b = bounds(vcx, id);
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    assert!(
        (h - expected).abs() <= 1.0,
        "{at}: `{id}` is {h} px high, expected {expected} px"
    );
    assert!(
        w >= WCAG_TARGET_MIN_PX && h >= WCAG_TARGET_MIN_PX,
        "{at}: `{id}` is smaller than the WCAG target: {w} x {h}"
    );
}

#[gpui::test]
fn adr0235_i4_i7_a1_every_component_has_control_height(cx: &mut gpui::TestAppContext) {
    let window = cx.open_window(size(px(1400.0), px(900.0)), |_, _| ComponentHarness {
        text_scale: 1.0,
        zoom: 1.0,
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    for text_scale in TEXT_SCALES {
        for zoom in [0.5, 1.0 / 1.08, 1.0, 2.0] {
            window
                .update(&mut vcx, |this, _, cx| {
                    this.text_scale = text_scale;
                    this.zoom = zoom;
                    cx.notify();
                })
                .unwrap();
            vcx.run_until_parked();
            let at = format!("text_scale={text_scale} zoom={zoom}");
            for id in COMPONENT_IDS {
                assert_height(&mut vcx, id, control_height_px(1.0, text_scale), &at);
            }
            for id in SCALED_IDS {
                assert_height(&mut vcx, id, control_height_px(zoom, text_scale), &at);
            }
            // Enabled and disabled toggles have the same size, not only the same height.
            assert_eq!(
                bounds(&mut vcx, "c-small-toggle-off").size,
                bounds(&mut vcx, "c-small-toggle-disabled").size,
                "{at}"
            );
            // A wrapped label grows the control instead of being cut.
            let wrapped = f32::from(bounds(&mut vcx, "c-wrapped").size.height);
            assert!(
                wrapped >= control_height_px(1.0, text_scale) + 15.0 * text_scale,
                "{at}: wrapped button is {wrapped} px high"
            );
        }
    }
    let icon = {
        window
            .update(&mut vcx, |this, _, cx| {
                this.text_scale = 1.0;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        bounds(&mut vcx, "c-icon-button").size
    };
    assert_eq!(icon, size(px(28.0), px(32.0)));
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vx235-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A microphone, a disabled BGM deck and an enabled foley deck with one track each, an output group
/// that conflicts with its node group, and an SE queue without a linked input. The deck therefore
/// shows both usable and disabled controls.
fn screens_config() -> VoxidConfig {
    let mut group = ChannelGroup::new("grp-out", "Out Group", GroupKind::Output);
    group.member_ids = vec!["out-1".to_string()];
    group.enabled = false;
    let node = |id: &str, kind, device: &str, x: f32| GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: Some(device.to_string()),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y: 160.0 },
        params: Default::default(),
    };
    let mut mic = InputDevice::new("in-1", "Mic 1");
    mic.enabled = true;
    let mut cfg = VoxidConfig {
        inputs: vec![mic],
        outputs: vec![OutputDevice::new("out-1", "Main")],
        groups: vec![group],
        se_queues: vec![SeQueueConfig {
            id: "se-1".to_string(),
            name: "SE 1".to_string(),
            max_queue_len: 8,
        }],
        se_buttons: vec![SeButtonConfig {
            id: "btn-1".to_string(),
            label: "One".to_string(),
            queue_id: "se-1".to_string(),
            asset_path: "se1.wav".to_string(),
            shortcut: None,
        }],
        graph: Some(AudioGraphConfig {
            nodes: vec![
                node("n-in", GraphNodeKind::Input, "in-1", 40.0),
                node("n-out", GraphNodeKind::Output, "out-1", 500.0),
            ],
            edges: Vec::new(),
            node_groups: vec![NodeGroupConfig {
                id: "grp-out".to_string(),
                name: "Out Group".to_string(),
                node_ids: vec!["n-out".to_string()],
                enabled: true,
                bypass: false,
                position: NodePosition { x: 480.0, y: 90.0 },
            }],
        }),
        ..VoxidConfig::default()
    };
    deck_support::add_bgm_track(&mut cfg, "b1", "BGM 1", "bgm1.wav");
    deck_support::add_foley_track(&mut cfg, "f1", "Foley 1", "foley1.wav");
    deck_support::set_input_enabled(&mut cfg, InputSourceKind::BgmDeck, false);
    cfg
}

/// Applies `setup`, then checks the height of every id at text scales 1.0 and 2.0.
fn check_screen(
    window: &WindowHandle<VoxidApp>,
    vcx: &mut VisualTestContext,
    screen: &str,
    ids: &[&str],
    setup: impl FnOnce(&mut VoxidApp, &mut Window, &mut Context<VoxidApp>),
) {
    window
        .update(vcx, |this, window, cx| {
            setup(this, window, cx);
            cx.notify();
        })
        .unwrap();
    for text_scale in [1.0, 2.0] {
        window
            .update(vcx, |this, _, cx| {
                this.layout_mut_for_test()
                    .edit_for_test(|c| c.ui_text_scale = text_scale);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        for id in ids {
            assert_height(
                vcx,
                id,
                control_height_px(1.0, text_scale),
                &format!("{screen} text_scale={text_scale}"),
            );
        }
    }
}

#[gpui::test]
fn adr0235_i4_i7_a1_screens_have_control_height(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("screens");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &screens_config()).unwrap();
    let profile =
        voxid::edit::create_voice_profile("p1", Some("Profile 1"), VoiceTuningMode::Manual)
            .unwrap();
    save_profile(&cfg_path, &profile).unwrap();
    let wav_path = dir.join("take.wav");
    let wav = encode_wav_f32_stereo(&vec![[0.1_f32, -0.1_f32]; 4_800], 48_000).unwrap();
    fs::write(&wav_path, wav).unwrap();
    // Wide enough that no label wraps at text scale 2.0.
    let window = cx.open_window(size(px(3200.0), px(2400.0)), |_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.join("run"))
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let app = window.root(&mut vcx).unwrap();
    let (input, group) = app.update(&mut vcx, |this, _| {
        let input = this
            .state
            .channels
            .iter()
            .find(|c| c.direction == IoDirection::Input && c.name == "Mic 1")
            .expect("input channel")
            .id;
        (input, this.state.groups[0].id)
    });

    let input_row = ["en", "solo", "duck", "del"].map(|c| format!("ch-{c}-{}", input.0));
    let group_row = ["en", "mon", "del"].map(|c| format!("grp-{c}-{}", group.0));
    let sidebar_ids: Vec<&str> = input_row
        .iter()
        .chain(&group_row)
        .map(String::as_str)
        .collect();
    check_screen(&window, &mut vcx, "sidebar", &sidebar_ids, |this, _, _| {
        this.close_group_sync_conflict_modal();
        this.layout_mut_for_test()
            .select_sidebar_tab(SidebarTab::Devices);
    });

    let clip = format!("clip-{}", input.0);
    check_screen(
        &window,
        &mut vcx,
        "top bar and waveform",
        &[
            "recording-toggle",
            "recording-target-link",
            "audio-status-label",
            "group-sync-conflict-badge",
            "profile-cycle",
            &clip,
        ],
        |this, _, _| {
            this.state.center_pane_mode = CenterPaneMode::Waveform2D;
            this.state.waveform_scope = WaveformScope::All;
        },
    );

    check_screen(
        &window,
        &mut vcx,
        "deck",
        &[
            "bgm-deck-play",
            "bgm-mode-instant",
            "bgm-mode-fade",
            "bgm-fade-dec",
            "bgm-fade-inc",
            "bgm-track-b1",
            "foley-select-f1",
            "foley-play-f1",
        ],
        |_, _, _| {},
    );

    let foley_track = bounds(&mut vcx, "foley-select-f1").center();
    vcx.simulate_mouse_down(foley_track, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(foley_track, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    check_screen(
        &window,
        &mut vcx,
        "deck track context menu",
        &["ctx-foley-track-move", "ctx-foley-track-remove"],
        |_, _, _| {},
    );
    vcx.simulate_keystrokes("escape");

    check_screen(
        &window,
        &mut vcx,
        "inspector and EQ",
        &[
            "eq-freq-edit-btn",
            "eq-freq-preset-80",
            "eq-freq-preset-120",
        ],
        |this, _, _| {
            this.select_target(SelectionTarget::Channel(input));
            this.layout_mut_for_test()
                .edit_for_test(|c| c.show_eq_panel = true);
            this.add_active_eq_band();
            this.eq_mut_for_test().select_band(0);
        },
    );
    check_screen(
        &window,
        &mut vcx,
        "EQ frequency input",
        &["eq-freq-input", "eq-freq-preset-80"],
        |this, window, cx| this.begin_eq_freq_input(0, 120.0, window, cx),
    );

    for target in [
        SelectionTarget::Channel(input),
        SelectionTarget::Group(group),
    ] {
        check_screen(
            &window,
            &mut vcx,
            &format!("inline rename of {target:?}"),
            &[
                "sb-rename-input",
                "sb-rename-save",
                "sb-rename-cancel",
                "insp-rename-input",
                "insp-rename-save",
                "insp-rename-cancel",
            ],
            |this, window, cx| {
                this.cancel_eq_freq_input();
                this.select_target(target);
                this.begin_inline_rename(target, window, cx);
            },
        );
    }

    check_screen(
        &window,
        &mut vcx,
        "voice profile rename",
        &[
            "prof-ren-input-p1",
            "prof-ren-save-p1",
            "prof-ren-cancel-p1",
        ],
        |this, window, cx| {
            this.inline_rename = None;
            this.state.right_pane_collapsed = false;
            this.begin_profile_rename("p1".to_string(), "Profile 1".to_string(), window, cx);
        },
    );

    check_screen(
        &window,
        &mut vcx,
        "node editor group rename",
        &[
            "group-en-grp-out",
            "group-title-grp-out",
            "group-ungroup-grp-out",
        ],
        |this, window, cx| {
            this.profile_rename = None;
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.layout_mut_for_test()
                .edit_for_test(|c| c.graph_zoom = 1.0);
            this.begin_group_rename("grp-out", window, cx);
        },
    );

    check_screen(
        &window,
        &mut vcx,
        "assets tab",
        &[
            "asset-search-input",
            "asset-rescan",
            "asset-toggle-manual",
            "asset-import-status-dismiss",
            "manual-asset-name",
            "manual-asset-path",
            "asset-prev-a1",
            "asset-edit-a1",
            "asset-add-a1",
        ],
        |this, _, _| {
            this.assets_mut_for_test().catalog_mut_for_test().entries = vec![AudioAssetEntry {
                id: "a1".to_string(),
                name: "Asset 1".to_string(),
                path: "a1.wav".to_string(),
                category: AudioAssetCategory::Bgm,
                is_manual: true,
            }];
            this.assets_mut_for_test().start_preview("a1");
            this.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            this.forms_mut_for_test().show_manual_asset_form();
            // Placeholders wrap in this narrow pane; the check is about one line of text.
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::ManualName, "a".to_string());
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::ManualPath, "a.wav".to_string());
            this.assets_mut_for_test()
                .set_import_status_for_test("Imported 1 asset");
        },
    );

    for (tab, ids) in [
        (SettingsTab::Recording, &["recording-dir-input"][..]),
        (SettingsTab::Assets, &["settings-assets-dir-input"][..]),
        (
            SettingsTab::Obs,
            &[
                "settings-obs-url-input",
                "settings-obs-password-env-input",
                "settings-obs-password-input",
                "settings-obs-crossfade-input",
                "settings-obs-fallback-input",
                "settings-obs-binding-scene",
                "settings-obs-binding-snapshot",
                "settings-obs-binding-profile",
            ][..],
        ),
    ] {
        let screen = format!("settings {tab:?}");
        check_screen(&window, &mut vcx, &screen, ids, |this, _, _| {
            if !this.show_settings_panel {
                this.open_settings_panel();
            }
            this.set_settings_tab(tab);
            // Placeholders and paths wrap at text scale 2.0.
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::RecordingOutputDir, "/a".to_string());
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::AssetLoadDir, "/a".to_string());
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::ObsCrossfadeMs, "0".to_string());
            this.forms_mut_for_test()
                .set_text_for_test(AssetTextField::ObsFallbackSnapshot, "a".to_string());
        });
    }

    check_screen(
        &window,
        &mut vcx,
        "picker",
        &["picker-search-bar", "pick-bgm-deck"],
        |this, _, _| {
            this.close_settings_panel();
            this.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Devices);
            this.open_picker(PickerKind::InputSource);
            this.picker_search_query = "m".to_string();
        },
    );
    let clear = bounds(&mut vcx, "picker-search-clear");
    let bar = bounds(&mut vcx, "picker-search-bar");
    assert_eq!(f32::from(clear.size.height), WCAG_TARGET_MIN_PX);
    assert!(f32::from(clear.size.width) >= WCAG_TARGET_MIN_PX);
    assert!(clear.top() >= bar.top() && clear.bottom() <= bar.bottom());

    check_screen(
        &window,
        &mut vcx,
        "degraded modal",
        &["degraded-details-toggle"],
        |this, _, _| {
            this.ui.close_picker();
            this.open_degraded_diagnosis_modal();
        },
    );

    let foley_ids = [
        "foley-zoom-in",
        "foley-zoom-out",
        "foley-zoom-fit",
        "foley-scroll-left",
        "foley-scroll-right",
        "foley-sel-start-minus",
        "foley-sel-start-input",
        "foley-sel-start-plus",
        "foley-set-start",
        "foley-sel-end-minus",
        "foley-sel-end-input",
        "foley-sel-end-plus",
        "foley-set-end",
    ];
    check_screen(
        &window,
        &mut vcx,
        "waveform editor",
        &foley_ids,
        |this, _, _| {
            this.close_degraded_diagnosis_modal();
            this.open_foley_editor_for_path(&wav_path, Some("Take".to_string()));
            assert!(this.ui.foley_editor().is_some());
        },
    );

    app.update(&mut vcx, |this, _| {
        if let Some(bridge) = this.bridge_mut() {
            let _ = bridge.shutdown();
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

fn source_files() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs")
                && path.file_name().is_some_and(|n| n != "tests.rs")
            {
                out.push(path);
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    for sub in ["app", "features"] {
        walk(&src.join(sub), &mut paths);
    }
    paths.sort();
    assert!(!paths.is_empty());
    paths
        .into_iter()
        .map(|p| (p.display().to_string(), fs::read_to_string(&p).unwrap()))
        .collect()
}

fn findings(violation: Violation) -> Vec<(String, Finding)> {
    source_files()
        .iter()
        .flat_map(|(path, source)| {
            scan(source)
                .into_iter()
                .filter(|f| f.violation == violation)
                .map(|f| (path.clone(), f))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn exception_for(finding: &Finding) -> Option<&'static str> {
    CONTROL_HEIGHT_EXCEPTIONS
        .iter()
        .map(|e| e.id_source)
        .find(|id| finding.id_source.contains(id))
}

fn report(findings: &[&(String, Finding)]) -> String {
    findings
        .iter()
        .map(|(path, f)| format!("{path}:{}: {}", f.line, f.id_source.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn adr0235_i6_a1_controls_go_through_apply_control_height() {
    let found = findings(Violation::BypassesControlHeight);
    let violations: Vec<_> = found
        .iter()
        .filter(|(_, f)| exception_for(f).is_none())
        .collect();
    assert!(
        violations.is_empty(),
        "wrap these controls in `apply_control_height`:\n{}",
        report(&violations)
    );
}

#[test]
fn adr0235_i6_a1_component_calls_do_not_override_height() {
    let found = findings(Violation::OverridesHeight);
    // `se-pad-` is excepted for its two-line card only, so name the one allowed override here.
    let violations: Vec<_> = found
        .iter()
        .filter(|(_, f)| exception_for(f) != Some("picker-search-clear"))
        .collect();
    assert!(
        violations.is_empty(),
        "do not override the height or vertical padding of these controls:\n{}",
        report(&violations)
    );
    assert_eq!(
        found.len(),
        1,
        "the search clear button is the only override"
    );
}

#[test]
fn adr0235_i6_a1_exceptions_match_existing_ids() {
    let ids: Vec<String> = source_files()
        .iter()
        .flat_map(|(_, source)| id_sources(source))
        .collect();
    for exception in CONTROL_HEIGHT_EXCEPTIONS {
        assert!(
            ids.iter().any(|id| id.contains(exception.id_source)),
            "unused exception `{}`",
            exception.id_source
        );
        assert!(!exception.reason.is_empty());
    }
}

#[test]
fn adr0235_i6_a1_scanner_detects_violations() {
    use Violation::{BypassesControlHeight as Bypass, OverridesHeight as Override};
    for (label, source, expected) in [
        (
            "clickable div with its own height",
            r#"fn f() { div().id("a").min_h(px(24.0)).on_click(|_, _, _| {}) }"#,
            vec![(Bypass, "\"a\"")],
        ),
        (
            "text field",
            r#"fn f() { div().id("a").track_focus(&h) }"#,
            vec![(Bypass, "\"a\"")],
        ),
        (
            "text cursor",
            r#"fn f() { div().id("a").cursor_text() }"#,
            vec![(Bypass, "\"a\"")],
        ),
        (
            "control role",
            r#"fn f() { div().id("a").role(gpui::Role::Link) }"#,
            vec![(Bypass, "\"a\"")],
        ),
        (
            "status role",
            r#"fn f() { div().id("a").role(gpui::Role::Status) }"#,
            vec![],
        ),
        (
            "click added outside the wrappers",
            r#"fn f() {
                crate::ui::apply_focus_ring(
                    apply_interactive_feedback(div().id("a").px_2(), palette),
                    true,
                    true,
                )
                .on_click(|_, _, _| {})
            }"#,
            vec![(Bypass, "\"a\"")],
        ),
        (
            "goes through the shared height",
            r#"fn f() {
                apply_control_height(div(), 1.0).id("a").on_click(|_, _, _| {});
                apply_focus_ring(apply_control_height(div().id("b"), 1.0), true, true)
                    .on_click(|_, _, _| {});
            }"#,
            vec![],
        ),
        (
            "overrides the shared height",
            r#"fn f() { apply_control_height(div(), 1.0).id("a").min_h(px(24.0)).py_1() }"#,
            vec![(Override, "\"a\"")],
        ),
        (
            "component override",
            r#"fn f() { pill_button("a", "A", false).py_0().on_click(|_, _, _| {}) }"#,
            vec![(Override, "\"a\", \"A\", false")],
        ),
        (
            "component override outside a wrapper",
            r#"fn f() { with_tooltip(small_toggle("a", "A", false), "t").h(px(20.0)) }"#,
            vec![(Override, "\"a\", \"A\", false")],
        ),
        (
            "width and horizontal padding stay free",
            r#"fn f() { pill_button("a", "A", false).min_w(px(80.0)).px_2().text_xs() }"#,
            vec![],
        ),
        (
            "a child does not make its parent a control",
            r#"fn f() { div().id("row").p_1().child(small_toggle("a", "A", false).on_click(g)) }"#,
            vec![],
        ),
        ("no id", r#"fn f() { div().track_focus(&h) }"#, vec![]),
        (
            "comments, strings, and tests",
            r##"// div().id("a").on_click(f)
            /* div().id("a").on_click(f) */
            const S: &str = "div().id(1).on_click(f)";
            const R: &str = r#"div().id("a").on_click(f)"#;
            const C: char = '"';
            fn lifetime<'a>(x: &'a str) {}
            #[cfg(test)]
            mod tests { fn f() { div().id("a").on_click(f) } }"##,
            vec![],
        ),
        (
            "code after a quote character is still read",
            r#"fn f() { let c = '"'; div().id("a").on_click(g) }"#,
            vec![(Bypass, "\"a\"")],
        ),
    ] {
        let found: Vec<_> = scan(source)
            .into_iter()
            .map(|f| (f.violation, f.id_source))
            .collect();
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(v, id)| (v, id.to_string()))
            .collect();
        assert_eq!(found, expected, "{label}");
    }
    let line = scan("\n\nfn f() {\n    div()\n        .id(\"a\")\n        .on_click(g)\n}")[0].line;
    assert_eq!(line, 4);
}
