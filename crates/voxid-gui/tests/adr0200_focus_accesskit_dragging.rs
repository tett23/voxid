//! Integration tests for root ADR 0200: WCAG 2.2 AA window title & AccessKit integration,
//! keyboard focus trapping & restoration, non-obscuring `ToastBanner`, and SC 2.5.7
//! single-pointer dragging alternatives (`I1`..`I5`, `A1`..`A4`).

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Bounds, Modifiers, Pixels, VisualTestContext, px, size};
use voxid::asset_catalog::AudioAssetEntry;
use voxid::chain::{
    ChainApplyMode, ChainExportOptions, ChainSlotMapping, export_portable_chain, summarize_preset,
};
use voxid::config::{
    AudioAssetCategory, AudioGraphConfig, ChannelGroup, EqBandConfig, EqFilterType, GRAPH_PAN_MAX,
    GRAPH_PAN_MIN, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, GroupKind,
    InputDevice, NodeGroupConfig, NodePosition, OutputDevice, ParametricEqConfig, SPLIT_RATIO_MAX,
    SPLIT_RATIO_MIN, VoxidConfig,
};
use voxid::file_source::DecodedAudioClip;
use voxid::fs as vfs;
use voxid::ui_state::{
    CenterPaneMode, ChannelId, GraphSelectionTarget, IoDirection, SelectionTarget, SidebarTab,
};
use voxid_gui::app::state::OverlayKind;
use voxid_gui::app::{
    DEFAULT_QUIT_GUARD_PREDICATES, PaneHeightDragTarget, QuitGuardContext, QuitRequestSource,
    QuitTargetMode, SettingsTab, VoxidApp, build_quit_confirmation_plan, evaluate_quit_guards,
    step_pane_height_value,
};
use voxid_gui::chain_ui::{ChainImportPreviewState, ChainToastState};
use voxid_gui::foley_editor::{FoleyRangeField, WaveformEditorSession};
use voxid_gui::quit_guard::QuitConfirmationState;
use voxid_gui::tray::RestartConfirmationState;
use voxid_gui::ui::accessibility::meets_wcag_non_text_contrast;
use voxid_gui::ui::overlay::{RectF32, ToastPlacement, resolve_toast_placement};
use voxid_gui::ui::tokens::{
    ACCENT_BLUE, BG_CARD, BG_DANGER, BG_PANEL, BG_SELECTED, BG_SELECTED_HOVER, BG_TOGGLE_OFF,
    BG_TRACK, BG_WINDOW, FOCUS_RING_COLOR,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0200-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn edge_cfg(from: &str, to: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let in1 = InputDevice::new("in-1", "Mic 1");
    let in2 = InputDevice::new("in-2", "Mic 2");
    cfg.inputs.push(in1);
    cfg.inputs.push(in2);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg.groups
        .push(ChannelGroup::new("in-grp-a", "Mics A", GroupKind::Dca));
    cfg.groups
        .push(ChannelGroup::new("in-grp-b", "Mics B", GroupKind::Dca));
    let eq_cfg = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            filter_type: EqFilterType::Peaking,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            enabled: true,
            slope_db_oct: 12,
        }],
    };
    cfg.master_eq = eq_cfg;
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in-1", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("n-in-2", GraphNodeKind::Input, Some("in-2"), 40.0, 220.0),
            node_cfg("g-1", GraphNodeKind::GainPan, None, 260.0, 80.0),
            node_cfg("c-1", GraphNodeKind::Compressor, None, 440.0, 80.0),
            node_cfg("n-out-1", GraphNodeKind::Output, Some("out-1"), 640.0, 80.0),
        ],
        edges: vec![
            edge_cfg("n-in-1", "g-1"),
            edge_cfg("g-1", "c-1"),
            edge_cfg("c-1", "n-out-1"),
        ],
        node_groups: vec![
            NodeGroupConfig {
                id: "dsp-grp-a".to_string(),
                name: "DSP A".to_string(),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 240.0, y: 240.0 },
                node_ids: Vec::new(),
            },
            NodeGroupConfig {
                id: "dsp-grp-b".to_string(),
                name: "DSP B".to_string(),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 460.0, y: 240.0 },
                node_ids: Vec::new(),
            },
        ],
    });
    cfg.normalized()
}

fn sample_clip(frames: usize, sr: u32) -> DecodedAudioClip {
    DecodedAudioClip {
        sample_rate_hz: sr,
        frames: Arc::from(vec![[0.25_f32, -0.25_f32]; frames]),
    }
}

fn write_valid_wav(path: &std::path::Path, sample_rate: u32, frames: usize) {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let data_bytes = (frames * usize::from(channels) * usize::from(bits_per_sample / 8)) as u32;
    let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample / 8);
    let block_align = channels * (bits_per_sample / 8);
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16_u32.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&channels.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    buf.resize(44 + data_bytes as usize, 0);
    fs::write(path, buf).unwrap();
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing selector `{selector}`"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

fn bounds_to_rect(b: Bounds<Pixels>) -> RectF32 {
    RectF32 {
        x: b.origin.x.into(),
        y: b.origin.y.into(),
        width: b.size.width.into(),
        height: b.size.height.into(),
    }
}

fn sample_chain_preview() -> ChainImportPreviewState {
    let preset = export_portable_chain(&sample_config(), &ChainExportOptions::default())
        .expect("export sample chain");
    let summary = summarize_preset(&preset);
    ChainImportPreviewState {
        preset,
        summary,
        slot_mapping: ChainSlotMapping::default(),
        apply_mode: ChainApplyMode::ReplaceGraph,
        save_as_config_profile: false,
        new_profile_id: "demo-import".to_string(),
        new_profile_name: "Demo Import".to_string(),
        profile_conflicts: Vec::new(),
        apply_error: None,
    }
}

fn total_se_buttons(app: &VoxidApp) -> usize {
    app.desired_config.se_buttons.len()
}

#[gpui::test]
async fn adr0200_i1_a1_window_title_and_accesskit_tree(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i1-a1");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    assert_eq!(vcx.window_title(), Some("Voxid".to_string()));

    vcx.simulate_accessibility_activation();
    vcx.run_until_parked();

    let tree_json = window
        .update(&mut vcx, |_, window, _| window.debug_a11y_tree_json())
        .unwrap()
        .expect("a11y tree JSON should be available after activation");

    assert!(tree_json.contains("\"Voxid\""), "window label missing");
    assert!(tree_json.contains("Button"), "Button role missing");
    assert!(tree_json.contains("Switch"), "Switch role missing");
    assert!(tree_json.contains("Splitter"), "Splitter role missing");
    assert!(
        tree_json.contains("\"Settings\""),
        "Settings aria_label missing"
    );

    // Modal exposes Dialog role.
    window
        .update(&mut vcx, |app, _, cx| {
            app.open_settings_panel();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let settings_tree = window
        .update(&mut vcx, |_, window, _| window.debug_a11y_tree_json())
        .unwrap()
        .expect("a11y tree JSON with Settings open");
    assert!(settings_tree.contains("Dialog"), "Dialog role missing");

    // Confirmation modal exposes AlertDialog role.
    window
        .update(&mut vcx, |app, _, cx| {
            app.ui
                .open_overlay(voxid_gui::app::OverlayState::RestartConfirmation(
                    RestartConfirmationState {
                        recording_elapsed_ms: 1500,
                    },
                ))
                .unwrap();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let alert_tree = window
        .update(&mut vcx, |_, window, _| window.debug_a11y_tree_json())
        .unwrap()
        .expect("a11y tree JSON with AlertDialog open");
    assert!(
        alert_tree.contains("AlertDialog"),
        "AlertDialog role missing"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0200_i2_a2_focus_ring_contrast_and_tab_traversal(cx: &mut gpui::TestAppContext) {
    for bg in [
        BG_WINDOW,
        BG_PANEL,
        BG_CARD,
        BG_TRACK,
        BG_TOGGLE_OFF,
        BG_SELECTED,
        BG_SELECTED_HOVER,
        ACCENT_BLUE,
        BG_DANGER,
    ] {
        assert!(
            meets_wcag_non_text_contrast(FOCUS_RING_COLOR, bg),
            "FOCUS_RING_COLOR must have >= 3.0:1 contrast against 0x{bg:06x}"
        );
    }

    let dir = temp_dir("i2-a2");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let initial = window
        .update(&mut vcx, |app, window, cx| {
            window.focus(&app.root_focus, cx);
            window.focused(cx)
        })
        .unwrap();

    let mut seen = Vec::new();
    for _ in 0..8 {
        vcx.simulate_keystrokes("tab");
        vcx.run_until_parked();
        let cur = window
            .update(&mut vcx, |_, window, cx| window.focused(cx))
            .unwrap();
        if let Some(h) = cur {
            seen.push(h);
        }
    }
    assert!(
        seen.len() >= 3,
        "Tab must move focus across interactive controls, got {}",
        seen.len()
    );
    assert!(
        seen.iter().any(|h| Some(h.clone()) != initial),
        "Tab must advance focus away from root"
    );

    let before_back = window
        .update(&mut vcx, |_, window, cx| window.focused(cx))
        .unwrap();
    vcx.simulate_keystrokes("shift-tab");
    vcx.run_until_parked();
    let after_back = window
        .update(&mut vcx, |_, window, cx| window.focused(cx))
        .unwrap();
    assert_ne!(before_back, after_back, "Shift+Tab must move focus back");

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0200_i3_a2_modal_focus_trap_and_restore(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i3-a2");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    type ModalCase = (
        OverlayKind,
        Box<dyn Fn(&mut VoxidApp)>,
        Box<dyn Fn(&mut VoxidApp)>,
    );
    let modals: Vec<ModalCase> = vec![
        (
            OverlayKind::Settings,
            Box::new(|a| a.open_settings_panel()),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::ConfigProfileManage,
            Box::new(|a| a.open_config_profile_manage_modal()),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::ChainExport,
            Box::new(|a| a.open_chain_export_modal()),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::ChainImport,
            Box::new(|a| a.open_chain_import_modal()),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::ChainPreview,
            Box::new(|a| {
                a.ui.open_overlay(voxid_gui::app::OverlayState::ChainPreview(Box::new(
                    sample_chain_preview(),
                )))
                .unwrap();
            }),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::FoleyEditor,
            Box::new(|a| {
                a.ui.open_overlay(voxid_gui::app::OverlayState::FoleyEditor(Box::new(
                    WaveformEditorSession::from_clip(
                        PathBuf::from("test.wav"),
                        "Test".to_string(),
                        sample_clip(48_000, 48_000),
                    ),
                )))
                .unwrap();
            }),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::DegradedDiagnosis,
            Box::new(|a| {
                a.state.audio_status.running = false;
                a.open_degraded_diagnosis_modal();
            }),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::Consent,
            Box::new(|a| {
                a.ui.open_overlay(voxid_gui::app::OverlayState::Consent {
                    prompt: voxid::ui_state::ConsentPromptState::delete_channel(
                        ChannelId(1),
                        "Mic 1",
                    ),
                    return_to_settings: false,
                })
                .unwrap();
            }),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::RestartConfirmation,
            Box::new(|a| {
                a.ui.open_overlay(voxid_gui::app::OverlayState::RestartConfirmation(
                    RestartConfirmationState {
                        recording_elapsed_ms: 5000,
                    },
                ))
                .unwrap();
            }),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
        (
            OverlayKind::QuitConfirmation,
            Box::new(|a| {
                let reasons = evaluate_quit_guards(
                    DEFAULT_QUIT_GUARD_PREDICATES,
                    &QuitGuardContext {
                        recording_active: true,
                        recording_elapsed_ms: 5000,
                    },
                );
                let plan = build_quit_confirmation_plan(QuitTargetMode::StopEngine, reasons)
                    .expect("plan");
                a.ui.open_overlay(voxid_gui::app::OverlayState::QuitConfirmation(
                    QuitConfirmationState {
                        source: QuitRequestSource::WindowClose,
                        plan,
                    },
                ))
                .unwrap();
            }),
            Box::new(|a| {
                a.ui.close_overlay();
            }),
        ),
    ];

    for (kind, open, close) in modals {
        window
            .update(&mut vcx, |app, _, cx| {
                open(app);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let trapped_initially = window
            .update(&mut vcx, |app, window, cx| {
                app.modal_focus
                    .card_focus_for(kind)
                    .is_some_and(|c| c.contains_focused(window, cx))
            })
            .unwrap();
        assert!(
            trapped_initially,
            "{kind:?}: focus must enter modal on open"
        );

        for i in 0..20 {
            vcx.simulate_keystrokes("tab");
            vcx.run_until_parked();
            let inside = window
                .update(&mut vcx, |app, window, cx| {
                    app.modal_focus
                        .card_focus_for(kind)
                        .is_some_and(|c| c.contains_focused(window, cx))
                })
                .unwrap();
            assert!(inside, "{kind:?}: Tab #{i} escaped modal card");
        }
        for i in 0..20 {
            vcx.simulate_keystrokes("shift-tab");
            vcx.run_until_parked();
            let inside = window
                .update(&mut vcx, |app, window, cx| {
                    app.modal_focus
                        .card_focus_for(kind)
                        .is_some_and(|c| c.contains_focused(window, cx))
                })
                .unwrap();
            assert!(inside, "{kind:?}: Shift+Tab #{i} escaped modal card");
        }

        window
            .update(&mut vcx, |app, _, cx| {
                close(app);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let restored = window
            .update(&mut vcx, |app, window, cx| {
                assert_eq!(app.active_overlay_kind(), OverlayKind::None);
                assert!(app.modal_focus.focus_restore_stack.is_empty());
                window.focused(cx).is_some()
            })
            .unwrap();
        assert!(restored, "{kind:?}: focus must be restored after close");
    }

    // Nested Settings -> Consent -> Settings -> None transition.
    window
        .update(&mut vcx, |app, _, cx| {
            app.forms_mut_for_test()
                .select_settings_tab(SettingsTab::Driver);
            app.open_settings_panel();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let settings_focused_before = window
        .update(&mut vcx, |app, window, cx| {
            assert!(app.modal_focus.settings.contains_focused(window, cx));
            window.focused(cx)
        })
        .unwrap();

    window
        .update(&mut vcx, |app, _, cx| {
            app.request_uninstall_driver_consent();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let stack_depth = window
        .update(&mut vcx, |app, window, cx| {
            assert!(app.modal_focus.consent.contains_focused(window, cx));
            app.modal_focus.focus_restore_stack.len()
        })
        .unwrap();
    assert_eq!(
        stack_depth, 2,
        "nested Settings->Consent must push 2 frames"
    );

    // Close Consent -> back to Settings.
    window
        .update(&mut vcx, |app, _, cx| {
            app.handle_escape_key();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, window, cx| {
            assert_eq!(app.active_overlay_kind(), OverlayKind::Settings);
            assert!(app.modal_focus.settings.contains_focused(window, cx));
            assert_eq!(window.focused(cx), settings_focused_before);
            assert_eq!(app.modal_focus.focus_restore_stack.len(), 1);
            app.ui.close_overlay();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, window, cx| {
            assert_eq!(app.active_overlay_kind(), OverlayKind::None);
            assert!(app.modal_focus.focus_restore_stack.is_empty());
            assert!(window.focused(cx).is_some());
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0200_i4_a3_toast_banner_does_not_obscure_focused_element(
    cx: &mut gpui::TestAppContext,
) {
    let vp_normal = RectF32 {
        x: 0.0,
        y: 0.0,
        width: 800.0,
        height: 600.0,
    };
    let focused_br = RectF32 {
        x: 680.0,
        y: 500.0,
        width: 100.0,
        height: 36.0,
    };
    assert_eq!(
        resolve_toast_placement(vp_normal, (280.0, 56.0), Some(focused_br)),
        ToastPlacement::TopRight
    );

    let vp_tiny = RectF32 {
        x: 0.0,
        y: 0.0,
        width: 320.0,
        height: 240.0,
    };
    let focused_tiny = RectF32 {
        x: 180.0,
        y: 160.0,
        width: 120.0,
        height: 60.0,
    };
    let chosen_tiny = resolve_toast_placement(vp_tiny, (280.0, 56.0), Some(focused_tiny));
    assert_ne!(chosen_tiny, ToastPlacement::BottomRight);

    let dir = temp_dir("i4-a3");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    for (w, h, check_id) in [
        (1280.0_f32, 800.0_f32, "deck-height-divider"),
        (320.0_f32, 640.0_f32, "narrow-pane-tabs"),
    ] {
        let window = cx.open_window(size(px(w), px(h)), |_w, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut vcx, |app, _, cx| {
                app.chain_toast = Some(ChainToastState {
                    message: "Chain imported successfully with undo available.".to_string(),
                    can_undo: true,
                });
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let toast_rect = bounds_to_rect(vcx.debug_bounds("chain-toast").expect("chain-toast"));
        let top_bar_rect = bounds_to_rect(vcx.debug_bounds("top-bar").expect("top-bar"));
        let neighbor_rect = bounds_to_rect(vcx.debug_bounds(check_id).expect(check_id));

        assert!(
            !toast_rect.intersects(top_bar_rect),
            "chain-toast must not intersect top-bar at {w}x{h}"
        );
        assert!(
            !toast_rect.intersects(neighbor_rect),
            "chain-toast must not intersect {check_id} at {w}x{h}"
        );
        if w < 640.0 {
            let body_rect = bounds_to_rect(
                vcx.debug_bounds("narrow-pane-body")
                    .expect("narrow-pane-body"),
            );
            assert!(
                !toast_rect.intersects(body_rect),
                "SinglePane chain-toast must not overlap narrow-pane-body"
            );
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0200_i5_a4_dragging_alternatives_and_untested_clicks(cx: &mut gpui::TestAppContext) {
    assert_eq!(
        step_pane_height_value(PaneHeightDragTarget::SplitRatio, SPLIT_RATIO_MAX, 5, false),
        SPLIT_RATIO_MAX
    );
    assert_eq!(
        step_pane_height_value(PaneHeightDragTarget::SplitRatio, SPLIT_RATIO_MIN, -5, false),
        SPLIT_RATIO_MIN
    );

    let dir = temp_dir("i5-a4");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let se_wav = dir.join("beep.wav");
    write_valid_wav(&se_wav, 48_000, 4800);

    let window = cx.open_window(size(px(1360.0), px(1100.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1. Foley selection bar real clicks & range clamping.
    window
        .update(&mut vcx, |app, _, cx| {
            app.ui
                .open_overlay(voxid_gui::app::OverlayState::FoleyEditor(Box::new(
                    WaveformEditorSession::from_clip(
                        PathBuf::from("clip.wav"),
                        "Clip".to_string(),
                        sample_clip(48_000, 48_000),
                    ),
                )))
                .unwrap();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "foley-sel-all");
    window
        .update(&mut vcx, |app, _, _| {
            let sel = app.ui.foley_editor().unwrap().selection.unwrap();
            assert_eq!((sel.start, sel.end), (0, 48_000));
        })
        .unwrap();

    click_selector(&mut vcx, "foley-sel-start-plus");
    click_selector(&mut vcx, "foley-sel-end-minus");
    window
        .update(&mut vcx, |app, _, _| {
            let s = app.ui.foley_editor_mut().unwrap();
            let sel = s.selection.unwrap();
            assert_eq!(sel.start, 4_800);
            assert_eq!(sel.end, 43_200);
            s.range_start_input = "0.250".to_string();
            assert!(s.commit_range_input(FoleyRangeField::StartSec));
            assert_eq!(s.selection.unwrap().start, 12_000);
            app.ui.close_overlay();
        })
        .unwrap();
    vcx.run_until_parked();

    // 2. Pane splitters via View ▾ menu.
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.center_pane_mode = CenterPaneMode::Split;
            app.layout_mut_for_test()
                .edit_for_test(|c| c.show_eq_panel = true);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let (orig_deck, orig_split, orig_eq, orig_insp) = window
        .update(&mut vcx, |app, _, _| {
            (
                app.layout().deck_height_px(),
                app.layout().split_ratio(),
                app.layout().eq_panel_height_px(),
                app.layout().inspector_height_px(),
            )
        })
        .unwrap();

    click_selector(&mut vcx, "waveform-view-trigger");
    click_selector(&mut vcx, "deck-height-up");
    click_selector(&mut vcx, "split-ratio-up");
    click_selector(&mut vcx, "eq-height-up");
    click_selector(&mut vcx, "inspector-height-up");
    window
        .update(&mut vcx, |app, _, cx| {
            assert!(app.layout().deck_height_px() > orig_deck);
            assert!(app.layout().split_ratio() > orig_split);
            assert!(app.layout().eq_panel_height_px() > orig_eq);
            assert!(app.layout().inspector_height_px() > orig_insp);
            app.close_all_context_menus();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "waveform-view-trigger");
    click_selector(&mut vcx, "deck-height-reset");
    click_selector(&mut vcx, "split-ratio-reset");
    click_selector(&mut vcx, "eq-height-reset");
    click_selector(&mut vcx, "inspector-height-reset");
    window
        .update(&mut vcx, |app, _, cx| {
            app.close_all_context_menus();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // 3. Untested EQ clicks (`eq-{freq,gain,q}-{dn,up}`).
    let (in1_id, f0, g0, q0) = window
        .update(&mut vcx, |app, _, cx| {
            let cid = app.state.channels[0].id;
            app.state.selected_target = Some(SelectionTarget::Channel(cid));
            let b = app.active_eq_config().bands[0];
            app.layout_mut_for_test()
                .edit_for_test(|c| c.eq_panel_height_px = 360.0);
            cx.notify();
            (cid, b.freq_hz, b.gain_db, b.q)
        })
        .unwrap();
    vcx.run_until_parked();
    click_selector(&mut vcx, "eq-freq-up");
    click_selector(&mut vcx, "eq-gain-up");
    click_selector(&mut vcx, "eq-q-up");
    window
        .update(&mut vcx, |app, _, _| {
            let b = &app.active_eq_config().bands[0];
            assert!(b.freq_hz > f0);
            assert!(b.gain_db > g0);
            assert!(b.q > q0);
        })
        .unwrap();
    click_selector(&mut vcx, "eq-freq-dn");
    click_selector(&mut vcx, "eq-gain-dn");
    click_selector(&mut vcx, "eq-q-dn");

    // 4. Untested Inspector gain (-3/+3) and send (-3/+3) + Sidebar Move Up/Down & Group Move clicks.
    let (in2_id, grp_a_id, grp_b_id) = window
        .update(&mut vcx, |app, _, cx| {
            let inputs: Vec<_> = app
                .state
                .channels
                .iter()
                .filter(|c| c.direction == IoDirection::Input)
                .map(|c| c.id)
                .collect();
            let grps: Vec<_> = app
                .state
                .groups
                .iter()
                .filter(|g| g.direction == IoDirection::Input)
                .map(|g| g.id)
                .collect();
            app.state.selected_target = Some(SelectionTarget::Channel(in1_id));
            cx.notify();
            (inputs[1], grps[0], grps[1])
        })
        .unwrap();
    vcx.run_until_parked();

    let gain0 = window
        .update(&mut vcx, |app, _, _| {
            app.state.channel(in1_id).unwrap().gain_db
        })
        .unwrap();
    click_selector(&mut vcx, "insp-gain-p");
    assert_eq!(
        window
            .update(&mut vcx, |app, _, _| app
                .state
                .channel(in1_id)
                .unwrap()
                .gain_db)
            .unwrap(),
        gain0 + 3.0
    );
    click_selector(&mut vcx, "insp-gain-m");
    assert_eq!(
        window
            .update(&mut vcx, |app, _, _| app
                .state
                .channel(in1_id)
                .unwrap()
                .gain_db)
            .unwrap(),
        gain0
    );

    let route_toggle_id: &'static str =
        Box::leak(format!("in-route-{}-0", in1_id.0).into_boxed_str());
    let needs_connect = window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .edit_for_test(|c| c.inspector_height_px = 640.0);
            cx.notify();
            !app.state
                .channel(in1_id)
                .unwrap()
                .bus_sends
                .iter()
                .any(|s| s.enabled)
        })
        .unwrap();
    vcx.run_until_parked();
    if needs_connect {
        click_selector(&mut vcx, route_toggle_id);
    }
    let send_p_id: &'static str = Box::leak(format!("in-send-p-{}-0", in1_id.0).into_boxed_str());
    let send_m_id: &'static str = Box::leak(format!("in-send-m-{}-0", in1_id.0).into_boxed_str());
    let send_db0 = window
        .update(&mut vcx, |app, _, _| {
            app.state
                .channel(in1_id)
                .unwrap()
                .bus_sends
                .iter()
                .find(|s| s.enabled)
                .unwrap()
                .level_db
        })
        .unwrap();
    click_selector(&mut vcx, send_p_id);
    let send_db_up = window
        .update(&mut vcx, |app, _, _| {
            app.state
                .channel(in1_id)
                .unwrap()
                .bus_sends
                .iter()
                .find(|s| s.enabled)
                .unwrap()
                .level_db
        })
        .unwrap();
    assert_eq!(send_db_up, send_db0 + 3.0);
    click_selector(&mut vcx, send_m_id);
    let send_db_dn = window
        .update(&mut vcx, |app, _, _| {
            app.state
                .channel(in1_id)
                .unwrap()
                .bus_sends
                .iter()
                .find(|s| s.enabled)
                .unwrap()
                .level_db
        })
        .unwrap();
    assert_eq!(send_db_dn, send_db0);

    // Inspector Move Down & Move to Group.
    click_selector(&mut vcx, "insp-ch-move-down");
    window
        .update(&mut vcx, |app, _, _| {
            let input_order: Vec<_> = app
                .state
                .channels
                .iter()
                .filter(|c| c.direction == IoDirection::Input)
                .map(|c| c.id)
                .collect();
            assert_eq!(input_order, vec![in2_id, in1_id]);
        })
        .unwrap();

    let insp_grp_a: &'static str =
        Box::leak(format!("insp-ch-group-{}", grp_a_id.0).into_boxed_str());
    click_selector(&mut vcx, insp_grp_a);
    assert_eq!(
        window
            .update(&mut vcx, |app, _, _| app
                .state
                .channel(in1_id)
                .unwrap()
                .group_id)
            .unwrap(),
        Some(grp_a_id)
    );

    // Context menu Move to Group B.
    window
        .update(&mut vcx, |app, _, cx| {
            app.open_channel_context_menu(in1_id, 100.0, 100.0);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let ctx_grp_b: &'static str =
        Box::leak(format!("ctx-ch-group-{}", grp_b_id.0).into_boxed_str());
    click_selector(&mut vcx, ctx_grp_b);
    assert_eq!(
        window
            .update(&mut vcx, |app, _, _| app
                .state
                .channel(in1_id)
                .unwrap()
                .group_id)
            .unwrap(),
        Some(grp_b_id)
    );

    // 5. Untested SE asset add (`asset-add-se-*`).
    window
        .update(&mut vcx, |app, _, cx| {
            app.layout_mut_for_test()
                .select_sidebar_tab(SidebarTab::Assets);
            app.layout_mut_for_test()
                .edit_for_test(|c| c.inspector_height_px = 280.0);
            app.assets_mut_for_test()
                .catalog_mut_for_test()
                .entries
                .clear();
            app.assets_mut_for_test()
                .catalog_mut_for_test()
                .entries
                .push(AudioAssetEntry {
                    id: "se-demo-1".to_string(),
                    name: "Beep".to_string(),
                    path: se_wav.to_string_lossy().to_string(),
                    category: AudioAssetCategory::Sfx,
                    is_manual: true,
                });
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let se_count_before = window
        .update(&mut vcx, |app, _, _| total_se_buttons(app))
        .unwrap();
    click_selector(&mut vcx, "asset-add-se-se-demo-1");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let done = window
            .update(&mut vcx, |app, _, _| {
                let _ = app.tick_loading();
                !app.is_se_add_in_progress()
            })
            .unwrap();
        if done {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for async SE pad add completion"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (se_count_after, err) = window
        .update(&mut vcx, |app, _, _| {
            (total_se_buttons(app), app.last_error.clone())
        })
        .unwrap();
    assert_eq!(se_count_after, se_count_before + 1, "last_error={err:?}");

    // 6. Node Editor View ▾ pan, single inspector move, atomic cross-group move & Undo.
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.layout_mut_for_test()
                .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = (0.0, 0.0));
            app.state.graph_selection = Some(GraphSelectionTarget::GraphNode("g-1".to_string()));
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "node-editor-view-trigger");
    click_selector(&mut vcx, "ne-pan-right");
    assert_eq!(
        window
            .update(&mut vcx, |app, _, _| app.layout().graph_pan())
            .unwrap(),
        (64.0, 0.0)
    );
    click_selector(&mut vcx, "ne-pan-reset");
    assert_eq!(
        window
            .update(&mut vcx, |app, _, _| app.layout().graph_pan())
            .unwrap(),
        (0.0, 0.0)
    );
    window
        .update(&mut vcx, |app, _, cx| {
            app.close_all_context_menus();
            app.layout_mut_for_test()
                .edit_for_test(|c| (c.graph_pan_x, c.graph_pan_y) = (GRAPH_PAN_MAX, GRAPH_PAN_MIN));
            app.pan_graph_step(64.0, -64.0, false);
            assert_eq!(app.layout().graph_pan(), (GRAPH_PAN_MAX, GRAPH_PAN_MIN));
            app.pan_graph_step(0.0, 0.0, true);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let orig_g1 = window
        .update(&mut vcx, |app, _, _| {
            let n = app
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .into_iter()
                .find(|n| n.id == "g-1")
                .unwrap();
            (n.position.x, n.position.y)
        })
        .unwrap();
    click_selector(&mut vcx, "insp-node-move-right");
    click_selector(&mut vcx, "insp-node-move-down");
    let moved_g1 = window
        .update(&mut vcx, |app, _, _| {
            let n = app
                .current_graph_snapshot()
                .unwrap()
                .nodes
                .into_iter()
                .find(|n| n.id == "g-1")
                .unwrap();
            (n.position.x, n.position.y)
        })
        .unwrap();
    assert_eq!(moved_g1, (orig_g1.0 + 20.0, orig_g1.1 + 20.0));

    // Add g-1 to dsp-grp-a, then atomically move to dsp-grp-b with 1 Undo step.
    click_selector(&mut vcx, "insp-node-add-to-group-dsp-grp-a");
    let undo_before_move = window
        .update(&mut vcx, |app, _, _| {
            let g = app.current_graph_snapshot().unwrap();
            let grp_a = g
                .node_groups
                .iter()
                .find(|gr| gr.id == "dsp-grp-a")
                .unwrap();
            assert!(grp_a.node_ids.contains(&"g-1".to_string()));
            app.undo_stack.len()
        })
        .unwrap();

    click_selector(&mut vcx, "insp-node-add-to-group-dsp-grp-b");
    window
        .update(&mut vcx, |app, _, _| {
            let g = app.current_graph_snapshot().unwrap();
            let grp_a = g
                .node_groups
                .iter()
                .find(|gr| gr.id == "dsp-grp-a")
                .unwrap();
            let grp_b = g
                .node_groups
                .iter()
                .find(|gr| gr.id == "dsp-grp-b")
                .unwrap();
            assert!(!grp_a.node_ids.contains(&"g-1".to_string()));
            assert!(grp_b.node_ids.contains(&"g-1".to_string()));
            assert_eq!(app.undo_stack.len(), undo_before_move + 1);
            assert!(app.undo_config());
            let g_after_undo = app.current_graph_snapshot().unwrap();
            assert!(
                g_after_undo
                    .node_groups
                    .iter()
                    .find(|gr| gr.id == "dsp-grp-a")
                    .unwrap()
                    .node_ids
                    .contains(&"g-1".to_string())
            );
            assert!(
                !g_after_undo
                    .node_groups
                    .iter()
                    .find(|gr| gr.id == "dsp-grp-b")
                    .unwrap()
                    .node_ids
                    .contains(&"g-1".to_string())
            );
        })
        .unwrap();

    // Group coordinate move via single inline inspector.
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.graph_selection = None;
            app.node_editor_mut_for_test().select_group("dsp-grp-a");
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    let orig_grp_pos = window
        .update(&mut vcx, |app, _, _| {
            let grp = app
                .current_graph_snapshot()
                .unwrap()
                .node_groups
                .into_iter()
                .find(|g| g.id == "dsp-grp-a")
                .unwrap();
            (grp.position.x, grp.position.y)
        })
        .unwrap();
    click_selector(&mut vcx, "insp-group-move-left");
    let moved_grp_pos = window
        .update(&mut vcx, |app, _, _| {
            let grp = app
                .current_graph_snapshot()
                .unwrap()
                .node_groups
                .into_iter()
                .find(|g| g.id == "dsp-grp-a")
                .unwrap();
            (grp.position.x, grp.position.y)
        })
        .unwrap();
    assert_eq!(moved_grp_pos, (orig_grp_pos.0 - 20.0, orig_grp_pos.1));

    let _ = fs::remove_dir_all(&dir);
}
