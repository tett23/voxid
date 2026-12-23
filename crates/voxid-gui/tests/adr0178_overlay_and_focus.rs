//! Integration tests for root ADR 0178 Phase 4 (PR-5): exclusive `OverlayState`,
//! `ContextMenuState`, `TextFocusTarget`, `Escape`/root-click closure, `attach_window`,
//! and unified `quit_controller` execution (`I1`, `I3`, `I7`).

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use gpui::{
    AppContext as _, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    VisualTestContext, point, px, size,
};
use voxid::config::{
    AudioGraphConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice, NodePosition,
    OutputDevice, VoxidConfig,
};
use voxid::fs::save_config;
use voxid::io::OsOutputMuteBackend;
use voxid::ui_state::{CenterPaneMode, ChannelId, ConsentPromptState, GraphSelectionTarget};
use voxid_gui::app::quit_controller::{finalize_app_exit, tray_outcome_for_quit_mode};
use voxid_gui::app::state::{
    ContextMenuState, EscapeOutcome, OverlayKind, OverlayState, TextFocusTarget,
};
use voxid_gui::app::{
    AssetTextField, DevicePicker, PickerKind, QuitConfirmationState, QuitGuardReason,
    QuitRequestSource, QuitTargetMode, SettingsTab, VoxidApp, WorkspaceUiState,
    build_quit_confirmation_plan,
};
use voxid_gui::chain_ui::{ChainExportDialogState, ChainImportDialogState};
use voxid_gui::quit_guard::{QuitExecutionAction, is_quit_shortcut_with_platform};
use voxid_gui::tray::{RestartConfirmationState, TrayDispatchOutcome};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0178-p5-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct MockMuteBackend {
    muted: Arc<AtomicBool>,
    set_calls: Arc<AtomicUsize>,
}

impl OsOutputMuteBackend for MockMuteBackend {
    fn default_output_uid(&self) -> Option<String> {
        Some("mock-output-uid".to_string())
    }

    fn is_mute_settable(&self, _uid: &str) -> bool {
        true
    }

    fn get_mute(&self, _uid: &str) -> Result<bool, String> {
        Ok(self.muted.load(Ordering::SeqCst))
    }

    fn set_mute(&self, _uid: &str, muted: bool) -> Result<(), String> {
        self.set_calls.fetch_add(1, Ordering::SeqCst);
        self.muted.store(muted, Ordering::SeqCst);
        Ok(())
    }
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Out 1"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![GraphNodeConfig {
            id: "n-gain-1".to_string(),
            kind: GraphNodeKind::GainPan,
            label: Some("Gain 1".to_string()),
            device_id: None,
            enabled: true,
            bypass: false,
            position: NodePosition { x: 240.0, y: 120.0 },
            params: BTreeMap::new(),
        }],
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    cfg
}

fn sample_quit_state(mode: QuitTargetMode) -> QuitConfirmationState {
    let plan = build_quit_confirmation_plan(
        mode,
        vec![QuitGuardReason::RecordingActive { elapsed_ms: 4_000 }],
    )
    .expect("plan");
    QuitConfirmationState {
        source: QuitRequestSource::CmdQ,
        plan,
    }
}

fn sample_edge_ref() -> (GraphPortRef, GraphPortRef) {
    (
        GraphPortRef {
            node_id: "n-a".to_string(),
            port: "out".to_string(),
        },
        GraphPortRef {
            node_id: "n-b".to_string(),
            port: "in".to_string(),
        },
    )
}

#[test]
fn adr0178_i1_a1_workspace_ui_state_exclusivity_and_escape_precedence() {
    let mut ui = WorkspaceUiState::default();
    assert!(ui.overlay.is_none());
    assert!(ui.context_menu().is_none());
    assert!(ui.picker().is_none());

    // Opening Settings clears any context menu or picker.
    assert!(ui.open_context_menu(ContextMenuState::ConfigProfileMenu));
    assert!(
        ui.open_overlay(OverlayState::Settings {
            tab: SettingsTab::Recording,
        })
        .is_ok()
    );
    assert_eq!(ui.overlay.kind(), OverlayKind::Settings);
    assert!(ui.context_menu().is_none());
    assert!(ui.picker().is_none());

    // DegradedDiagnosis replaces Settings cleanly.
    assert!(ui.open_overlay(OverlayState::DegradedDiagnosis).is_ok());
    assert_eq!(ui.overlay.kind(), OverlayKind::DegradedDiagnosis);

    // ChainExport / ChainImport / FoleyEditor / ConfigProfileManage / Consent cycle exclusively.
    assert!(
        ui.open_overlay(OverlayState::ChainExport(ChainExportDialogState::default()))
            .is_ok()
    );
    assert_eq!(ui.overlay.kind(), OverlayKind::ChainExport);
    assert!(
        ui.open_overlay(OverlayState::ChainImport(ChainImportDialogState::default()))
            .is_ok()
    );
    assert_eq!(ui.overlay.kind(), OverlayKind::ChainImport);
    assert!(
        ui.open_overlay(OverlayState::FoleyEditor(Box::new(
            voxid_gui::foley_editor::WaveformEditorSession::from_clip(
                "sample.wav".into(),
                "sample.wav".to_string(),
                voxid::file_source::DecodedAudioClip {
                    sample_rate_hz: 48_000,
                    frames: std::sync::Arc::from(vec![[0.1_f32, 0.1_f32]; 16]),
                },
            ),
        )))
        .is_ok()
    );
    assert_eq!(ui.overlay.kind(), OverlayKind::FoleyEditor);
    assert!(ui.open_overlay(OverlayState::ConfigProfileManage).is_ok());
    assert_eq!(ui.overlay.kind(), OverlayKind::ConfigProfileManage);
    assert!(
        ui.open_overlay(OverlayState::Consent {
            prompt: ConsentPromptState::uninstall_driver_for(voxid::driver::Platform::MacOs),
            return_to_settings: false,
        })
        .is_ok()
    );
    assert_eq!(ui.overlay.kind(), OverlayKind::Consent);

    // All 5 ContextMenuState variants are mutually exclusive.
    let (from, to) = sample_edge_ref();
    let menus = [
        ContextMenuState::ConfigProfileMenu,
        ContextMenuState::Channel {
            id: ChannelId(1),
            x: 10.0,
            y: 20.0,
        },
        ContextMenuState::Node {
            node_id: "n-gain-1".to_string(),
            x: 30.0,
            y: 40.0,
        },
        ContextMenuState::Edge {
            from,
            to,
            x: 50.0,
            y: 60.0,
        },
        ContextMenuState::Group {
            group_id: "grp-1".to_string(),
            x: 70.0,
            y: 80.0,
        },
        ContextMenuState::SePad {
            button_id: "se-1".to_string(),
            x: 90.0,
            y: 100.0,
        },
        ContextMenuState::DeckTrack {
            deck: voxid::edit::TrackDeck::Bgm,
            track_id: "bgm-1".to_string(),
            x: 110.0,
            y: 120.0,
        },
    ];
    for menu in menus {
        assert!(ui.open_context_menu(menu.clone()));
        assert_eq!(ui.context_menu(), Some(&menu));
        assert!(ui.picker().is_none());
    }

    // High-priority confirmation modal overwrites existing overlay and blocks menus/pickers/modals.
    ui.open_overlay(OverlayState::Settings {
        tab: SettingsTab::Driver,
    })
    .unwrap();
    ui.open_confirmation_overlay(OverlayState::RestartConfirmation(
        RestartConfirmationState {
            recording_elapsed_ms: 9_000,
        },
    ));
    assert_eq!(ui.overlay.kind(), OverlayKind::RestartConfirmation);
    assert!(ui.open_overlay(OverlayState::DegradedDiagnosis).is_err());
    assert!(!ui.open_context_menu(ContextMenuState::ConfigProfileMenu));
    assert!(!ui.open_picker(DevicePicker {
        kind: PickerKind::InputSource,
        replace_channel: None
    }));
    assert_eq!(ui.overlay.kind(), OverlayKind::RestartConfirmation);
}

#[gpui::test]
fn adr0178_i1_a1_escape_precedence(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("escape-precedence");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();
    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));

    app.update(cx, |app, _| {
        // Escape closes confirmation modal directly to OverlayState::None (does not restore Settings).
        app.open_settings_panel();
        let restart = RestartConfirmationState {
            recording_elapsed_ms: 9_000,
        };
        app.show_settings_panel = false;
        app.ui
            .open_confirmation_overlay(OverlayState::RestartConfirmation(restart));
        assert_eq!(app.handle_escape_key(), EscapeOutcome::ClosedConfirmation);
        assert_eq!(app.active_overlay_kind(), OverlayKind::None);
        assert_eq!(app.ui.overlay.kind(), OverlayKind::None);

        // Escape precedence: confirmation > context menu > picker > inline text edit > general modal.
        // A menu and a picker are never open together, so the picker opens after the menu closed.
        app.open_degraded_diagnosis_modal();
        app.deck_mut_for_test().toggle_se_search();
        assert!(app.open_context_menu(ContextMenuState::ConfigProfileMenu));
        assert_eq!(app.handle_escape_key(), EscapeOutcome::ClosedContextMenu);
        app.open_picker(PickerKind::OutputTarget);
        assert_eq!(app.handle_escape_key(), EscapeOutcome::ClosedPicker);
        assert_eq!(
            app.handle_escape_key(),
            EscapeOutcome::CancelledTextFocus(TextFocusTarget::SeSearch)
        );
        assert_eq!(app.handle_escape_key(), EscapeOutcome::ClosedOverlay);
        assert_eq!(app.handle_escape_key(), EscapeOutcome::None);

        // QuitConfirmation also closes directly to OverlayState::None on Escape.
        app.open_degraded_diagnosis_modal();
        let quit = sample_quit_state(QuitTargetMode::DetachKeepDaemon);
        app.close_degraded_diagnosis_modal();
        app.ui
            .open_confirmation_overlay(OverlayState::QuitConfirmation(quit));
        assert_eq!(app.active_overlay_kind(), OverlayKind::QuitConfirmation);
        assert_eq!(app.handle_escape_key(), EscapeOutcome::ClosedConfirmation);
        assert_eq!(app.active_overlay_kind(), OverlayKind::None);
        assert_eq!(app.ui.overlay.kind(), OverlayKind::None);
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0178_i1_a1_overlay_and_context_menu_are_exclusive(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("exclusive-app");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (from, to) = sample_edge_ref();

    // Opening Settings -> DegradedDiagnosis -> ChainExport -> ConfigProfileManage -> QuitConfirmation
    // guarantees only one modal is active and rendered at a time.
    window
        .update(&mut vcx, |app, _w, cx| {
            app.open_settings_panel();
            assert_eq!(app.active_overlay_kind(), OverlayKind::Settings);
            assert!(app.show_settings_panel);

            app.open_degraded_diagnosis_modal();
            assert_eq!(app.active_overlay_kind(), OverlayKind::DegradedDiagnosis);
            assert!(!app.show_settings_panel);
            assert!(app.ui.is_degraded_diagnosis_open());

            app.open_chain_export_modal();
            assert_eq!(app.active_overlay_kind(), OverlayKind::ChainExport);
            assert!(!app.ui.is_degraded_diagnosis_open());
            assert!(app.chain_export.open);

            app.open_config_profile_manage_modal();
            assert_eq!(app.active_overlay_kind(), OverlayKind::ConfigProfileManage);
            assert!(!app.chain_export.open);
            assert!(app.config_profile_manage_open);

            // Confirmations overwrite DegradedDiagnosis / ConfigProfileManage and block lower opens.
            fn always_active_guard(
                _ctx: &voxid_gui::app::QuitGuardContext,
            ) -> Option<QuitGuardReason> {
                Some(QuitGuardReason::RecordingActive { elapsed_ms: 5_000 })
            }
            let _ = app.request_quit_with_predicates(
                QuitRequestSource::WindowClose,
                &[always_active_guard],
            );
            assert_eq!(app.active_overlay_kind(), OverlayKind::QuitConfirmation);
            assert!(!app.config_profile_manage_open);

            app.open_degraded_diagnosis_modal();
            app.toggle_config_profile_menu();
            assert_eq!(app.active_overlay_kind(), OverlayKind::QuitConfirmation);
            assert!(!app.ui.is_degraded_diagnosis_open());
            assert!(!app.is_config_profile_menu_open());

            // Escape closes QuitConfirmation directly to OverlayKind::None.
            assert_eq!(app.handle_escape_key(), EscapeOutcome::ClosedConfirmation);
            assert_eq!(app.active_overlay_kind(), OverlayKind::None);
            app.state.audio_status.recording_active = false;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Even if a legacy field and `overlay` are mutated directly, Render::render displays only one backdrop.
    window
        .update(&mut vcx, |app, _w, cx| {
            app.show_settings_panel = true;
            app.ui.overlay = OverlayState::DegradedDiagnosis;
            assert_eq!(app.active_overlay_kind(), OverlayKind::DegradedDiagnosis);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("degraded-diagnosis-backdrop").is_some());
    assert!(vcx.debug_bounds("settings-panel-overlay").is_none());

    window
        .update(&mut vcx, |app, _w, cx| {
            app.show_settings_panel = false;
            app.ui.close_overlay();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Context menu mutual exclusion across all 5 menus.
    let menus = [
        ContextMenuState::ConfigProfileMenu,
        ContextMenuState::Channel {
            id: ChannelId(1),
            x: 10.0,
            y: 20.0,
        },
        ContextMenuState::Node {
            node_id: "n-gain-1".to_string(),
            x: 100.0,
            y: 120.0,
        },
        ContextMenuState::Edge {
            from: from.clone(),
            to: to.clone(),
            x: 140.0,
            y: 160.0,
        },
        ContextMenuState::Group {
            group_id: "grp-1".to_string(),
            x: 180.0,
            y: 200.0,
        },
        ContextMenuState::SePad {
            button_id: "se-1".to_string(),
            x: 200.0,
            y: 220.0,
        },
        ContextMenuState::DeckTrack {
            deck: voxid::edit::TrackDeck::Bgm,
            track_id: "bgm-1".to_string(),
            x: 220.0,
            y: 240.0,
        },
    ];
    window
        .update(&mut vcx, |app, _w, cx| {
            for menu in &menus {
                assert!(app.open_context_menu(menu.clone()));
                assert_eq!(app.active_context_menu().as_ref(), Some(menu));
                let is_cfg_profile = matches!(menu, ContextMenuState::ConfigProfileMenu);
                assert_eq!(app.is_config_profile_menu_open(), is_cfg_profile);
            }
            assert!(app.close_all_context_menus());
            assert!(app.active_context_menu().is_none());
            assert!(!app.is_config_profile_menu_open());
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Root left click closes node, edge, and config_profile menus cleanly.
    let root_click_pt = point(px(12.0), px(70.0));
    for menu in [
        ContextMenuState::Node {
            node_id: "n-gain-1".to_string(),
            x: 100.0,
            y: 120.0,
        },
        ContextMenuState::Edge {
            from: from.clone(),
            to: to.clone(),
            x: 140.0,
            y: 160.0,
        },
        ContextMenuState::ConfigProfileMenu,
    ] {
        window
            .update(&mut vcx, |app, _w, cx| {
                assert!(app.open_context_menu(menu.clone()));
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        vcx.simulate_event(MouseDownEvent {
            position: root_click_pt,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        vcx.run_until_parked();
        window
            .read_with(&vcx, |app, _| {
                assert!(
                    app.active_context_menu().is_none(),
                    "root click must close {menu:?}"
                );
                assert!(!app.is_config_profile_menu_open());
            })
            .unwrap();
    }

    // Root Escape closes node, edge, and config_profile menus before DegradedDiagnosis.
    for menu in [
        ContextMenuState::Node {
            node_id: "n-gain-1".to_string(),
            x: 100.0,
            y: 120.0,
        },
        ContextMenuState::Edge {
            from: from.clone(),
            to: to.clone(),
            x: 140.0,
            y: 160.0,
        },
        ContextMenuState::ConfigProfileMenu,
    ] {
        window
            .update(&mut vcx, |app, w, cx| {
                app.open_degraded_diagnosis_modal();
                assert!(app.open_context_menu(menu.clone()));
                app.root_focus.focus(w, cx);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        vcx.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse("escape").unwrap(),
            is_held: false,
            prefer_character_input: false,
        });
        vcx.run_until_parked();
        window
            .read_with(&vcx, |app, _| {
                assert!(
                    app.active_context_menu().is_none(),
                    "Escape must close {menu:?}"
                );
                assert!(!app.is_config_profile_menu_open());
                assert!(
                    app.ui.is_degraded_diagnosis_open(),
                    "first Escape must close context menu before DegradedDiagnosis"
                );
            })
            .unwrap();
        vcx.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse("escape").unwrap(),
            is_held: false,
            prefer_character_input: false,
        });
        vcx.run_until_parked();
        window
            .read_with(&vcx, |app, _| {
                assert!(!app.ui.is_degraded_diagnosis_open());
                assert_eq!(app.active_overlay_kind(), OverlayKind::None);
            })
            .unwrap();
    }

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0178_i3_a2_text_focus_blocks_delete_and_undo_allows_cmd_q(cx: &mut gpui::TestAppContext) {
    // All 10 TextFocusTarget variants report focused via WorkspaceUiState.
    let all_targets = [
        TextFocusTarget::InlineRename,
        TextFocusTarget::ProfileRename,
        TextFocusTarget::StageRename,
        TextFocusTarget::GroupRename,
        TextFocusTarget::SeSearch,
        TextFocusTarget::EqFreqInput,
        TextFocusTarget::AssetTextField(AssetTextField::SearchQuery),
        TextFocusTarget::PickerSearch,
        TextFocusTarget::ChainDialogField,
        TextFocusTarget::ConfigProfileField,
    ];
    for target in all_targets {
        let mut ui = WorkspaceUiState::default();
        assert!(!ui.is_text_input_focused());
        ui.set_text_focus(Some(target));
        assert!(ui.is_text_input_focused());
    }

    // Cmd+Q shortcut remains recognized independently of text focus on macOS.
    let cmd_q = Keystroke::parse("cmd-q").unwrap();
    assert!(is_quit_shortcut_with_platform(&cmd_q, true));
    assert!(!is_quit_shortcut_with_platform(&cmd_q, false));

    let dir = temp_dir("text-focus");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, w, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.state.graph_selection =
                Some(GraphSelectionTarget::GraphNode("n-gain-1".to_string()));
            app.undo_stack.push_back(app.desired_config.clone());
            if !app.deck().is_se_search_focused() {
                app.deck_mut_for_test().toggle_se_search();
            }
            assert_eq!(app.active_text_focus(), Some(TextFocusTarget::SeSearch));
            assert!(app.is_text_input_focused());
            app.root_focus.focus(w, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Backspace, Delete, and Cmd/Ctrl+Z must not delete the node or pop undo while se_search_focused.
    for key in ["backspace", "delete", "cmd-z", "ctrl-z"] {
        vcx.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        });
        vcx.run_until_parked();
    }
    window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().expect("graph snapshot");
            assert!(
                graph.nodes.iter().any(|n| n.id == "n-gain-1"),
                "se_search_focused must prevent deleting selected graph node"
            );
            assert_eq!(app.undo_stack.len(), 1, "se_search_focused must block undo");
        })
        .unwrap();

    // eq_freq_input must also report focused and protect against node deletion & undo.
    window
        .update(&mut vcx, |app, w, cx| {
            app.deck_mut_for_test().end_se_search();
            let fh = cx.focus_handle();
            app.eq_mut_for_test().start_freq_input(0, 1000.0, fh);
            assert_eq!(app.active_text_focus(), Some(TextFocusTarget::EqFreqInput));
            assert!(app.is_text_input_focused());
            app.root_focus.focus(w, cx);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    for key in ["backspace", "delete", "cmd-z", "ctrl-z"] {
        vcx.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        });
        vcx.run_until_parked();
    }
    window
        .read_with(&vcx, |app, _| {
            let graph = app.current_graph_snapshot().expect("graph snapshot");
            assert!(
                graph.nodes.iter().any(|n| n.id == "n-gain-1"),
                "eq_freq_input must prevent deleting selected graph node"
            );
            assert_eq!(app.undo_stack.len(), 1, "eq_freq_input must block undo");
        })
        .unwrap();

    // ConfigProfileField and ChainDialogField also report focused.
    window
        .update(&mut vcx, |app, _w, _cx| {
            app.cancel_eq_freq_input();
            app.config_profile_manage_open = true;
            app.profile_form_mut_for_test().start_rename("default");
            assert_eq!(
                app.active_text_focus(),
                Some(TextFocusTarget::ConfigProfileField)
            );
            assert!(app.is_text_input_focused());
            app.close_config_profile_manage_modal();
            app.ui
                .set_text_focus(Some(TextFocusTarget::ChainDialogField));
            assert_eq!(
                app.active_text_focus(),
                Some(TextFocusTarget::ChainDialogField)
            );
            assert!(app.is_text_input_focused());
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0178_i7_unified_quit_controller_and_no_duplicate_branches(cx: &mut gpui::TestAppContext) {
    // Unified tray dispatch mapping delegates to resolve_quit_execution_action.
    assert_eq!(
        tray_outcome_for_quit_mode(QuitTargetMode::DetachKeepDaemon, true),
        TrayDispatchOutcome::EnterTrayResident
    );
    assert_eq!(
        tray_outcome_for_quit_mode(QuitTargetMode::DetachKeepDaemon, false),
        TrayDispatchOutcome::QuitGuiKeepDaemon
    );
    assert_eq!(
        tray_outcome_for_quit_mode(QuitTargetMode::StopEngine, true),
        TrayDispatchOutcome::StopEngineAndQuit
    );
    assert_eq!(
        tray_outcome_for_quit_mode(QuitTargetMode::StopEngine, false),
        TrayDispatchOutcome::StopEngineAndQuit
    );
    let _ = QuitExecutionAction::EnterTrayResident;

    // Static check: no duplicate resolve_quit_execution_action branches remain outside quit_controller.rs.
    let app_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
    fn read_app_tree(dir: &std::path::Path, out: &mut String) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read_app_tree(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
                && !matches!(
                    path.file_name().and_then(|n| n.to_str()),
                    Some("tests.rs" | "quit_controller.rs" | "lifecycle.rs")
                )
            {
                out.push_str(&std::fs::read_to_string(&path).unwrap());
                out.push('\n');
            }
        }
    }
    let mut app_src = String::new();
    read_app_tree(&app_dir, &mut app_src);
    let main_src = include_str!("../src/main.rs");
    assert!(
        !app_src.contains("resolve_quit_execution_action("),
        "app.rs must route quit execution through app::quit_controller"
    );
    assert!(
        !main_src.contains("resolve_quit_execution_action("),
        "main.rs must route quit execution through app::quit_controller"
    );
    assert!(
        !app_src.contains("window.on_window_should_close("),
        "app.rs must delegate window callback registration to app::lifecycle::attach_window"
    );
    assert!(
        !app_src.contains("cx.observe_window_activation("),
        "app.rs must delegate window activation observer to app::lifecycle::attach_window"
    );
    assert!(
        !app_src.contains("cx.observe_window_bounds("),
        "app.rs must delegate window bounds observer to app::lifecycle::attach_window"
    );

    // Detached/Attached exit via finalize_app_exit preserves OS mute when should_restore is false.
    let dir = temp_dir("quit-attached");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _w, _cx| {
            let muted = Arc::new(AtomicBool::new(false));
            let set_calls = Arc::new(AtomicUsize::new(0));
            app.set_os_output_mute_backend_for_test(Box::new(MockMuteBackend {
                muted: Arc::clone(&muted),
                set_calls: Arc::clone(&set_calls),
            }));
            app.toggle_os_output_mute();
            assert!(muted.load(Ordering::SeqCst));
            let calls_after_mute = set_calls.load(Ordering::SeqCst);

            // Without a connected bridge and with stop_engine_on_exit == false,
            // finalize_app_exit preserves OS output mute (AttachedClient detach contract, I7).
            app.detach_bridge_for_test();
            app.resident_mut_for_test().begin_exit(false);
            assert!(!app.should_restore_os_mute_on_exit());
            finalize_app_exit(app);
            assert!(
                muted.load(Ordering::SeqCst),
                "finalize_app_exit must preserve OS mute when not stopping engine"
            );
            assert_eq!(set_calls.load(Ordering::SeqCst), calls_after_mute);

            // When stop_engine_on_exit == true, finalize_app_exit restores OS output mute.
            app.resident_mut_for_test().begin_exit(true);
            assert!(app.should_restore_os_mute_on_exit());
            finalize_app_exit(app);
            assert!(
                !muted.load(Ordering::SeqCst),
                "finalize_app_exit must restore OS mute when stop_engine_on_exit is true"
            );
            assert_eq!(set_calls.load(Ordering::SeqCst), calls_after_mute + 1);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}
