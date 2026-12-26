//! root ADR 0246: overlays, menus, and selections live in one place.

#![cfg(not(target_family = "wasm"))]

mod deck_support;

use std::fs;
use std::path::PathBuf;

use gpui::AppContext as _;
use voxid::config::{GraphPortRef, InputDevice, OutputDevice, VoxidConfig};
use voxid::edit::TrackDeck;
use voxid::file_source::DecodedAudioClip;
use voxid::ui_state::{ChannelId, ConsentPromptState};
use voxid_gui::app::state::{ContextMenuState, OverlayKind, OverlayState};
use voxid_gui::app::{PickerKind, SettingsTab, VoxidApp};
use voxid_gui::chain_ui::ChainImportPreviewState;
use voxid_gui::foley_editor::WaveformEditorSession;
use voxid_gui::quit_guard::{
    QuitConfirmationState, QuitGuardReason, QuitRequestSource, QuitTargetMode,
    build_gui_restart_confirmation_plan, build_quit_confirmation_plan,
};
use voxid_gui::tray::{ForceRestartConfirmationState, LastSeenRecording, RestartConfirmationState};

fn port(node_id: &str, port: &str) -> GraphPortRef {
    GraphPortRef {
        node_id: node_id.to_string(),
        port: port.to_string(),
    }
}

fn every_menu() -> [ContextMenuState; 9] {
    let (x, y) = (10.0, 20.0);
    [
        ContextMenuState::ConfigProfileMenu,
        ContextMenuState::Channel {
            id: ChannelId(1),
            x,
            y,
        },
        ContextMenuState::Node {
            node_id: "n-a".to_string(),
            x,
            y,
        },
        ContextMenuState::Edge {
            from: port("n-a", "out"),
            to: port("n-b", "in"),
            x,
            y,
        },
        ContextMenuState::Group {
            group_id: "grp-1".to_string(),
            x,
            y,
        },
        ContextMenuState::SePad {
            button_id: "se-1".to_string(),
            x,
            y,
        },
        ContextMenuState::DeckTrack {
            deck: TrackDeck::Bgm,
            track_id: "bgm-1".to_string(),
            x,
            y,
        },
        ContextMenuState::Overflow {
            menu_id: "node-editor-view-menu",
            x,
            y,
        },
        ContextMenuState::AddNodePalette { x, y },
    ]
}

#[gpui::test]
fn adr0246_i1_every_menu_opens_and_closes_through_workspace_state(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("vxg-0246-i1-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    voxid::fs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));

    app.update(cx, |app, _| {
        for menu in every_menu() {
            assert!(app.ui.open_context_menu(menu.clone()));
            assert_eq!(app.active_context_menu().as_ref(), Some(&menu));
            assert!(app.close_all_context_menus());
            assert!(!app.ui.close_context_menu(), "{menu:?} left a copy");

            assert!(app.open_context_menu(menu.clone()));
            assert!(app.ui.close_context_menu());
            assert_eq!(app.active_context_menu(), None, "{menu:?} left a copy");

            app.open_context_menu(menu);
            app.open_picker(PickerKind::InputSource);
            assert_eq!(app.active_context_menu(), None);
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

/// Every kind of overlay. `overlay_of` fails to compile when a kind is added.
const OVERLAY_KINDS: [OverlayKind; 15] = [
    OverlayKind::None,
    OverlayKind::Settings,
    OverlayKind::ConfigProfileManage,
    OverlayKind::ChainExport,
    OverlayKind::ChainImport,
    OverlayKind::ChainPreview,
    OverlayKind::FoleyEditor,
    OverlayKind::DegradedDiagnosis,
    OverlayKind::GroupSyncConflict,
    OverlayKind::Consent,
    OverlayKind::OnboardingWizard,
    OverlayKind::RestartConfirmation,
    OverlayKind::ForceRestartConfirmation,
    OverlayKind::QuitConfirmation,
    OverlayKind::GuiRestartConfirmation,
];

fn overlay_of(kind: OverlayKind, preview: &ChainImportPreviewState) -> OverlayState {
    let reasons = vec![QuitGuardReason::RecordingActive { elapsed_ms: 1 }];
    match kind {
        OverlayKind::None => OverlayState::None,
        OverlayKind::Settings => OverlayState::Settings,
        OverlayKind::ConfigProfileManage => OverlayState::ConfigProfileManage,
        OverlayKind::ChainExport => OverlayState::ChainExport,
        OverlayKind::ChainImport => OverlayState::ChainImport,
        OverlayKind::ChainPreview => OverlayState::ChainPreview(Box::new(preview.clone())),
        OverlayKind::FoleyEditor => {
            OverlayState::FoleyEditor(Box::new(WaveformEditorSession::from_clip(
                "sample.wav".into(),
                "sample.wav".to_string(),
                DecodedAudioClip {
                    sample_rate_hz: 48_000,
                    frames: std::sync::Arc::from(vec![[0.1_f32, 0.1_f32]; 16]),
                },
            )))
        }
        OverlayKind::DegradedDiagnosis => OverlayState::DegradedDiagnosis,
        OverlayKind::GroupSyncConflict => OverlayState::GroupSyncConflict(Default::default()),
        OverlayKind::Consent => OverlayState::Consent {
            prompt: ConsentPromptState::delete_channel(ChannelId(1), "Mic"),
            return_to_settings: false,
        },
        OverlayKind::OnboardingWizard => OverlayState::OnboardingWizard(Default::default()),
        OverlayKind::RestartConfirmation => {
            OverlayState::RestartConfirmation(RestartConfirmationState {
                recording_elapsed_ms: 1,
            })
        }
        OverlayKind::ForceRestartConfirmation => {
            OverlayState::ForceRestartConfirmation(ForceRestartConfirmationState {
                daemon: voxid_gui::tray::RemainingDaemon {
                    pid: None,
                    identity: None,
                },
                recording: LastSeenRecording::Inactive,
            })
        }
        OverlayKind::QuitConfirmation => OverlayState::QuitConfirmation(QuitConfirmationState {
            source: QuitRequestSource::CmdQ,
            plan: build_quit_confirmation_plan(QuitTargetMode::DetachKeepDaemon, reasons).unwrap(),
        }),
        OverlayKind::GuiRestartConfirmation => OverlayState::GuiRestartConfirmation(
            build_gui_restart_confirmation_plan(reasons).unwrap(),
        ),
    }
}

#[gpui::test]
fn adr0246_i1_overlay_kind_is_the_workspace_state(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("vxg-0246-kinds-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    let mut config = VoxidConfig::default();
    config.inputs.push(InputDevice::new("mic", "Mic"));
    config.outputs.push(OutputDevice::new("main", "Main"));
    voxid::fs::save_config(&cfg_path, &config).unwrap();
    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));

    app.update(cx, |app, _| {
        // Opened through the app.
        let (_, toml) = app.build_portable_chain_export().unwrap();
        app.stage_portable_chain_import_str(&toml).unwrap();
        let OverlayState::ChainPreview(preview) = app.ui.overlay().clone() else {
            panic!("{:?}", app.ui.overlay());
        };
        // A failure to apply shows in the open preview.
        for slot in &preview.preset.slots.inputs {
            app.set_chain_slot_mapping_input(&slot.id, None);
        }
        app.apply_staged_portable_chain().unwrap_err();
        assert!(matches!(
            app.ui.overlay(),
            OverlayState::ChainPreview(preview) if preview.apply_error.is_some()
        ));
        type Opener = (OverlayKind, fn(&mut VoxidApp));
        let openers: [Opener; 5] = [
            (OverlayKind::Settings, |app| {
                app.set_settings_tab(SettingsTab::Advanced);
                app.open_settings_panel();
            }),
            (
                OverlayKind::ConfigProfileManage,
                VoxidApp::open_config_profile_manage_modal,
            ),
            (OverlayKind::ChainExport, VoxidApp::open_chain_export_modal),
            (OverlayKind::ChainImport, VoxidApp::open_chain_import_modal),
            (
                OverlayKind::DegradedDiagnosis,
                VoxidApp::open_degraded_diagnosis_modal,
            ),
        ];
        for (kind, open) in openers {
            open(app);
            assert_eq!(app.active_overlay_kind(), kind);
            assert_eq!(app.ui.overlay().kind(), kind);
        }
        // The tab outlives the settings, which another overlay closed.
        assert_eq!(
            app.forms_mut_for_test().settings_tab(),
            SettingsTab::Advanced
        );
        app.ui.close_overlay();

        // Opened and closed in the state itself.
        for kind in OVERLAY_KINDS {
            app.ui.open_overlay(overlay_of(kind, &preview)).unwrap();
            assert_eq!(app.ui.overlay().kind(), kind);
            assert_eq!(app.active_overlay_kind(), kind);
            assert_eq!(app.ui.close_overlay().kind(), kind);
            assert_eq!(app.active_overlay_kind(), OverlayKind::None, "{kind:?}");
        }
    });
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0246_i7_a1_deck_follows_external_bgm_settings(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, VisualTestContext};
    use voxid::config::BgmTransitionMode::{self, Fade, Instant};
    use voxid_gui::bridge::ConfigReloadOutcome;

    let dir = std::env::temp_dir().join(format!("vxg-0246-bgm-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.toml");
    let mut config = VoxidConfig::default();
    config.outputs.push(OutputDevice::new("main", "Main"));
    deck_support::add_bgm_track(&mut config, "a", "A", "a.wav");
    voxid::fs::save_config(&cfg_path, &config).unwrap();
    let window = cx.add_window(|_, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();
    let settings = |app: &VoxidApp| -> (BgmTransitionMode, f32) {
        let deck = &app.desired_config.bgm_deck;
        assert_eq!(app.bridge_for_test().unwrap().config().bgm_deck, *deck);
        (deck.transition_mode, deck.fade_seconds)
    };

    // The profile keeps the settings of the start.
    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(settings(app), (Fade, 2.0));
            app.save_config_profile_as("start", "Start", false, false, false)
                .unwrap();

            // Unsaved edits would win over the external file.
            app.flush_pending_save().unwrap();
            let mut external = app.desired_config.clone();
            external.bgm_deck.transition_mode = Instant;
            external.bgm_deck.fade_seconds = 7.5;
            // The daemon reads the file by itself.
            let text = toml::to_string(&external).unwrap();
            fs::write(dir.join("config.toml"), &text).unwrap();
            let outcome = app.apply_external_config_str_for_test(&text);
            assert!(
                matches!(outcome, ConfigReloadOutcome::Applied { .. }),
                "{outcome:?}"
            );
            assert_eq!(settings(app), (Instant, 7.5));

            // Playing hands the new values to the engine, and does not write the old ones.
            app.bgm_play();
            assert_eq!(app.last_error, None);
            assert_eq!(settings(app), (Instant, 7.5));
            app.bgm_switch_track("a");
            assert_eq!(settings(app), (Instant, 7.5));
            app.bgm_stop();
            assert_eq!(app.bgm_deck_status_label(), "STOPPED");
        })
        .unwrap();

    // The buttons step from the shown value.
    vcx.run_until_parked();
    let inc = vcx.debug_bounds("bgm-fade-inc").unwrap().center();
    vcx.simulate_click(inc, Modifiers::none());
    vcx.run_until_parked();
    window
        .update(&mut vcx, |app, _, _| {
            assert_eq!(settings(app), (Instant, 8.0));

            app.switch_config_profile("start", None).unwrap();
            assert_eq!(settings(app), (Fade, 2.0));
            app.bgm_play();
            assert_eq!(settings(app), (Fade, 2.0));
            app.bgm_stop();
            assert_eq!(app.bgm_deck_status_label(), "FADING OUT");
        })
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
}

/// Fields that held a second copy. Each stage adds the ones it removes.
const REMOVED_FIELDS: &[(&str, &str, &[&str])] = &[
    (
        "app/mod.rs",
        "VoxidApp",
        &[
            // Stage 1
            "node_context_menu",
            "edge_context_menu",
            "group_context_menu",
            "se_pad_context_menu",
            "deck_track_context_menu",
            "channel_context_menu",
            "overflow_menu",
            "add_node_palette_menu",
            "config_profile_menu_open",
            "active_picker",
            "active_picker_replace_channel",
            // Stage 2
            "restart_confirmation",
            "quit_confirmation",
            "gui_restart_confirmation",
            "foley_editor",
            "group_sync_conflict_modal",
            "onboarding_wizard",
            // Stage 3
            "show_settings_panel",
            "config_profile_manage_open",
        ],
    ),
    // Stage 5
    (
        "features/deck_state.rs",
        "DeckState",
        &["bgm_transition_mode", "bgm_fade_seconds"],
    ),
    // Stage 3
    ("features/chain_ui.rs", "ChainExportDialogState", &["open"]),
    (
        "features/chain_ui.rs",
        "ChainImportDialogState",
        &["open", "preview"],
    ),
    (
        "app/views/degraded_modal.rs",
        "DegradedDiagnosisModalState",
        &["open"],
    ),
    // Stage 4
    (
        "features/node_editor/state.rs",
        "NodeEditorState",
        &["selected_graph_nodes", "selected_graph_group"],
    ),
];

/// Names of the fields in the declaration of the struct `name`.
fn field_names(src: &str, name: &str) -> Vec<String> {
    let decl = &src[src
        .find(&format!("pub struct {name} {{"))
        .unwrap_or_else(|| panic!("struct {name}"))..];
    decl[..decl.find("\n}").expect("end of the struct")]
        .lines()
        .skip(1)
        .filter_map(|line| line.trim().split_once(": "))
        .filter_map(|(field, _)| field.split_whitespace().last())
        .map(str::to_string)
        .collect()
}

#[test]
fn adr0246_a2_removed_fields_stay_removed() {
    for &(file, name, removed) in REMOVED_FIELDS {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(file);
        let fields = field_names(&fs::read_to_string(path).unwrap(), name);
        assert!(!fields.is_empty(), "{name} in {file}");
        let back: Vec<_> = removed
            .iter()
            .filter(|&&field| fields.iter().any(|f| f == field))
            .collect();
        assert_eq!(back, Vec::<&&str>::new(), "{name} in {file}");
    }

    let sample = "pub struct S {\n    /// Note: x\n    pub(crate) a: u8,\n    b: u8,\n}\n";
    assert!(field_names(sample, "S").ends_with(&["a".to_string(), "b".to_string()]));
}

/// Fields of the core `VoxidShellState` that the GUI holds elsewhere, and the methods that use
/// them. Each stage adds the ones it stops using.
const CORE_COPIES: &[&str] = &[
    // Stage 5
    "state.master_bypass",
    "state.toggle_master_bypass(",
    // Stage 2
    "state.consent_prompt",
    "state.blocking_reason(",
    "state.confirm_consent(",
    "state.cancel_consent(",
    "state.request_delete_channel_consent(",
    "state.request_delete_group_consent(",
    "state.request_uninstall_driver_consent(",
    // Stage 4. `state.inspector_empty_state(` stays: the app asks it when nothing is inspected.
    "state.graph_selection",
];

/// Names in [`CORE_COPIES`] that `src` uses, also across a line break in a method chain.
fn core_copies_in(src: &str) -> Vec<&'static str> {
    let joined: String = src
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default().trim())
        .collect();
    CORE_COPIES
        .iter()
        .copied()
        .filter(|name| joined.contains(name))
        .collect()
}

fn rust_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") && !path.ends_with("tests.rs") {
            out.push(path);
        }
    }
}

#[test]
fn adr0246_i8_gui_does_not_touch_core_copies() {
    let mut files = Vec::new();
    rust_files(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    assert!(files.len() > 30, "{files:?}");
    for path in files {
        let used = core_copies_in(&fs::read_to_string(&path).unwrap());
        assert_eq!(used, Vec::<&str>::new(), "{}", path.display());
    }

    assert_eq!(
        core_copies_in("let p = self\n    .state\n    .consent_prompt // note\n    .clone();"),
        ["state.consent_prompt"]
    );
    assert!(core_copies_in("// state.consent_prompt\nself.ui.consent_prompt()").is_empty());
}
