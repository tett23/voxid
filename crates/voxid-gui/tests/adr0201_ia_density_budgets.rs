//! Integration tests for root ADR 0201: UI information architecture, progressive disclosure,
//! and always-visible density budgets (`I1`..`I5`, `A1`..`A4`).

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{KeyDownEvent, Keystroke, Modifiers, VisualTestContext, px, size};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{AudioEngineStatus, CenterPaneMode, DeviceLatencyMetrics, IoClockMode};
use voxid::web_trial::RuntimeTarget;
use voxid_gui::app::{ContextMenuState, EscapeOutcome, SettingsTab, VoxidApp};
use voxid_gui::cpu_usage::{format_audio_status_details, format_compact_audio_status_label};
use voxid_gui::ui::catalog::{UiCatalog, UiCatalogView};
use voxid_gui::ui::ia::{
    ADD_NODE_GROUP_ITEM_ID, NodePaletteCategory, REGION_DENSITY_BUDGETS, UiRegionId,
    add_node_item_id, region_density_budget,
};
use voxid_gui::ui::tokens::WCAG_TARGET_MIN_PX;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0201-{label}-{}-{n}", std::process::id()));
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
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), 40.0, 80.0),
            node_cfg("vc-1", GraphNodeKind::VoiceConversion, None, 220.0, 80.0),
            node_cfg("gain-1", GraphNodeKind::GainPan, None, 400.0, 80.0),
            node_cfg("n-out", GraphNodeKind::Output, Some("out-1"), 580.0, 80.0),
        ],
        edges: vec![
            edge_cfg("n-in", "vc-1"),
            edge_cfg("vc-1", "gain-1"),
            edge_cfg("gain-1", "n-out"),
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Voice Chain".to_string(),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 360.0, y: 200.0 },
            node_ids: Vec::new(),
        }],
    });
    cfg.normalized()
}

fn count_visible(vcx: &mut VisualTestContext, ids: &[&'static str]) -> usize {
    ids.iter()
        .filter(|id| vcx.debug_bounds(id).is_some())
        .count()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing selector `{selector}`"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

const TOP_BAR_CANDIDATES: &[&str] = &[
    "profile-cycle",
    "master-bypass",
    "os-output-mute-toggle",
    "settings-toggle",
    "toggle-right-pane",
    "recording-toggle",
    "demo-audio-toggle",
    "audio-status-label",
    "snapshot-cycle",
    "config-profile-selector",
    "howling-guard-mode",
    "recording-target-link",
    "rec-edit-latest",
    "demo-source-toggle",
    "howling-guard-reset",
    "group-sync-conflict-badge",
];

const SIDEBAR_HEADER_CANDIDATES: &[&str] = &[
    "sidebar-tab-devices",
    "sidebar-tab-assets",
    "sidebar-add-trigger",
    "add-in",
    "add-out",
    "add-grp",
    "add-out-grp",
];

const CENTER_TOOLBAR_CANDIDATES: &[&str] = &[
    "mode-wf",
    "mode-ne",
    "toggle-eq-panel",
    "toggle-bottom-deck",
    "mode-split",
];

const WAVEFORM_TOOLBAR_CANDIDATES: &[&str] = &[
    "waveform-channels-trigger",
    "waveform-range-trigger",
    "freeze-toggle",
    "waveform-view-trigger",
    "waveform-enabled-only",
    "scope-all",
    "scope-selected",
    "tb-100ms",
    "tb-250ms",
    "tb-500ms",
    "tb-2s",
    "tb-10s",
    "waveform-buffer-presets",
    "waveform-time-zoom-out",
    "waveform-time-zoom-in",
    "waveform-time-zoom-reset",
    "waveform-zoom-out",
    "waveform-zoom-in",
    "waveform-zoom-reset",
];

const NODE_EDITOR_TOOLBAR_CANDIDATES: &[&str] = &[
    "add-node-palette-trigger",
    "graph-undo",
    "graph-redo",
    "node-editor-chain-trigger",
    "node-editor-view-trigger",
    "zoom-out",
    "zoom-in",
    "zoom-reset",
    "cancel-wire",
    "group-selected-nodes",
    "delete-graph-sel",
    "add-empty-group",
    "auto-align",
    "chain-export-open",
    "chain-import-open",
    "add-node-gain",
    "add-node-delay",
    "add-node-vc",
    "add-node-vp",
    "add-node-gate",
    "add-node-ns",
    "add-node-eq",
    "add-node-comp",
    "add-node-lim",
    "add-node-split",
    "add-node-mix",
    "add-node-binaural",
    "add-node-reverb",
    "add-node-voice-isolation",
];

const BGM_DECK_HEADER_CANDIDATES: &[&str] = &[
    "bgm-deck-play",
    "bgm-mode-instant",
    "bgm-mode-fade",
    "bgm-fade-dec",
    "bgm-fade-inc",
];

const SE_QUEUES_HEADER_CANDIDATES: &[&str] = &[
    "se-queues-more-trigger",
    "se-bridge-status",
    "se-deck-add-queue",
];

#[gpui::test]
async fn adr0201_i1_a1_default_regions_stay_within_density_budgets(cx: &mut gpui::TestAppContext) {
    assert_eq!(REGION_DENSITY_BUDGETS.len(), UiRegionId::ALL.len());
    let dir = temp_dir("i1-a1");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    for (w, h, browser_demo) in [
        (1360.0_f32, 860.0_f32, false),
        (960.0_f32, 640.0_f32, false),
        (960.0_f32, 640.0_f32, true),
    ] {
        let window = cx.open_window(size(px(w), px(h)), |_w, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut vcx, |app, _, cx| {
                if browser_demo {
                    app.trial_banner.target = RuntimeTarget::BrowserDemo;
                }
                app.state.center_pane_mode = CenterPaneMode::Waveform2D;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();

        let top_budget = region_density_budget(UiRegionId::TopBar);
        let top_limit = if browser_demo {
            top_budget.max_always_visible_controls + top_budget.max_abnormal_bonus
        } else {
            top_budget.max_always_visible_controls
        };
        assert!(
            count_visible(&mut vcx, TOP_BAR_CANDIDATES) <= top_limit,
            "TopBar exceeded budget ({top_limit}) at {w}x{h} browser_demo={browser_demo}"
        );
        assert!(
            count_visible(&mut vcx, SIDEBAR_HEADER_CANDIDATES)
                <= region_density_budget(UiRegionId::SidebarHeader).max_always_visible_controls
        );
        assert!(
            count_visible(&mut vcx, CENTER_TOOLBAR_CANDIDATES)
                <= region_density_budget(UiRegionId::CenterToolbar).max_always_visible_controls
        );
        assert!(
            count_visible(&mut vcx, WAVEFORM_TOOLBAR_CANDIDATES)
                <= region_density_budget(UiRegionId::WaveformToolbar).max_always_visible_controls
        );
        assert!(
            count_visible(&mut vcx, BGM_DECK_HEADER_CANDIDATES)
                <= region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls
        );
        assert!(
            count_visible(&mut vcx, SE_QUEUES_HEADER_CANDIDATES)
                <= region_density_budget(UiRegionId::SeQueuesHeader).max_always_visible_controls
        );
        assert!(vcx.debug_bounds("waveform-buffer-presets").is_none());
        assert!(vcx.debug_bounds("se-bridge-status").is_none());

        // Switch to NodeEditor and verify default budget.
        window
            .update(&mut vcx, |app, _, cx| {
                app.state.center_pane_mode = CenterPaneMode::NodeEditor;
                app.node_editor_mut_for_test().clear_selection();
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        assert!(
            count_visible(&mut vcx, NODE_EDITOR_TOOLBAR_CANDIDATES)
                <= region_density_budget(UiRegionId::NodeEditorToolbar).max_always_visible_controls
        );

        // Selection + wiring bonus (+3 => <= 11).
        window
            .update(&mut vcx, |app, _, cx| {
                app.node_editor_mut_for_test().select_node("gain-1");
                app.node_editor_mut_for_test().start_wire(GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                });
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let ne_budget = region_density_budget(UiRegionId::NodeEditorToolbar);
        assert!(
            count_visible(&mut vcx, NODE_EDITOR_TOOLBAR_CANDIDATES)
                <= ne_budget.max_always_visible_controls + ne_budget.max_selection_bonus
        );

        // Abnormal / conditional bonus on TopBar (+3 => <= 14) (root ADR 0204).
        window
            .update(&mut vcx, |app, _, cx| {
                app.state.audio_status.howling_tripped = true;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let top_budget = region_density_budget(UiRegionId::TopBar);
        assert!(
            count_visible(&mut vcx, TOP_BAR_CANDIDATES)
                <= top_budget.max_always_visible_controls + top_budget.max_abnormal_bonus
        );

        // DegradedDiagnosis modal primary actions budget (<= 3 default, <= 4 multi-cause).
        window
            .update(&mut vcx, |app, _, cx| {
                app.state.audio_status.running = false;
                app.open_degraded_diagnosis_modal();
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let modal_budget = region_density_budget(UiRegionId::ModalPrimaryActions);
        let modal_actions = [
            "degraded-action-0",
            "degraded-action-1",
            "degraded-action-2",
            "degraded-action-3",
            "degraded-action-4",
            "degraded-action-5",
            "degraded-action-6",
            "degraded-action-7",
        ]
        .iter()
        .filter(|id| vcx.debug_bounds(id).is_some())
        .count();
        assert!(
            modal_actions
                <= modal_budget.max_always_visible_controls + modal_budget.max_abnormal_bonus
        );
        assert!(vcx.debug_bounds("degraded-details-panel").is_none());
    }

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0201_i2_a2_single_node_inspector_and_no_vc_id_collision(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("i2-a2");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1. VoiceConversion selected with right pane expanded.
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.state.right_pane_collapsed = false;
            app.node_editor_mut_for_test().select_node("vc-1");
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("inline-graph-param-panel").is_some());
    assert!(vcx.debug_bounds("node-inline-inspector").is_none());
    assert!(vcx.debug_bounds("right-pane-vc-editing-hint").is_some());
    assert!(vcx.debug_bounds("vc-mode-manual").is_none());
    assert!(vcx.debug_bounds("right-pane-vc-mode-manual").is_none());
    assert!(vcx.debug_bounds("inline-vc-mode-manual").is_some());
    assert!(vcx.debug_bounds("dsp-pitch_semitones-plus").is_none());
    assert!(
        vcx.debug_bounds("right-pane-dsp-pitch_semitones-plus")
            .is_none()
    );
    assert!(
        vcx.debug_bounds("inline-dsp-pitch_semitones-plus")
            .is_some()
    );

    // 2. Non-VC node selected: right pane uses `right-pane-` prefix, inline uses `inline-` prefix.
    window
        .update(&mut vcx, |app, _, cx| {
            app.node_editor_mut_for_test().select_node("gain-1");
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("inline-graph-param-panel").is_some());
    assert!(vcx.debug_bounds("node-inline-inspector").is_none());
    assert!(vcx.debug_bounds("right-pane-vc-mode-manual").is_some());
    assert!(vcx.debug_bounds("vc-mode-manual").is_none());

    // 3. Unselected: zero node inspectors rendered.
    window
        .update(&mut vcx, |app, _, cx| {
            app.node_editor_mut_for_test().clear_selection();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("inline-graph-param-panel").is_none());
    assert!(vcx.debug_bounds("node-inline-inspector").is_none());

    // 4. ctx-group-edit opens inline-graph-param-panel and does NOT expand right_pane.
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.right_pane_collapsed = true;
            let _ = app.open_context_menu(ContextMenuState::Group {
                group_id: "grp-1".to_string(),
                x: 200.0,
                y: 200.0,
            });
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    click_selector(&mut vcx, "ctx-group-edit");
    window
        .read_with(&vcx, |app, _| {
            assert_eq!(app.node_editor().selected_group(), Some("grp-1"));
            assert!(app.state.right_pane_collapsed);
        })
        .unwrap();
    assert!(vcx.debug_bounds("inline-graph-param-panel").is_some());

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0201_i3_a3_status_label_hides_internal_metrics_until_expanded(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i3-a3");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let status = AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 256,
        estimated_latency_ms: 14.0,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 256,
            device_latency_frames: 48,
            safety_offset_frames: 16,
            graph_latency_frames: 128,
            input_device_latency_frames: 32,
            asrc_buffer_frames: 128,
        },
        clock_mode: IoClockMode::OutputCallbackDirect,
        howling_mode: voxid::config::HowlingProtectionMode::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active: false,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: None,
        recording_start_path: None,
        recording_error: None,
        config_revision: 1,
    };

    for state_label in ["ACTIVE", "DEGRADED", "STOPPED"] {
        let latency = if state_label == "STOPPED" {
            "—"
        } else {
            "14.0 ms"
        };
        let with_cpu = format_compact_audio_status_label(state_label, &status, Some(1.6));
        assert_eq!(
            with_cpu,
            format!("{state_label} | 48 kHz | Est. latency {latency} | CPU: 1.6%")
        );
        for abbr in ["buf:", "dev:", "safe:", "graph:", "in_dev:", "asrc:"] {
            assert!(!with_cpu.contains(abbr));
        }

        let without_cpu = format_compact_audio_status_label(state_label, &status, None);
        assert_eq!(
            without_cpu,
            format!("{state_label} | 48 kHz | Est. latency {latency}")
        );
        assert!(!without_cpu.contains("CPU:"));

        let with_nan = format_compact_audio_status_label(state_label, &status, Some(f32::NAN));
        assert!(!with_nan.contains("CPU:"));
    }

    let details = format_audio_status_details(&status);
    assert!(details.contains("Output buffer: 256 frames (5.3 ms)"));
    assert!(details.contains("Output device: 48 frames (1.0 ms)"));
    assert!(details.contains("Safety offset: 16 frames (0.3 ms)"));
    assert!(details.contains("Graph: 128 frames (2.7 ms)"));
    assert!(details.contains("Input device: 32 frames (0.7 ms)"));
    assert!(details.contains("ASRC buffer target: 128 frames (2.7 ms)"));

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.audio_status = status.clone();
            app.open_degraded_diagnosis_modal();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("audio-status-details").is_none());
    click_selector(&mut vcx, "degraded-details-toggle");
    assert!(vcx.debug_bounds("audio-status-details").is_some());

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0201_i4_a4_add_node_palette_exposes_all_14_kinds_and_group(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("i4-a4");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Closed: zero add-node-* items visible.
    for category in NodePaletteCategory::ALL {
        for &kind in category.node_kinds() {
            assert!(vcx.debug_bounds(add_node_item_id(kind)).is_none());
        }
    }
    assert!(vcx.debug_bounds(ADD_NODE_GROUP_ITEM_ID).is_none());

    // Open palette: all 14 DSP kinds + Group present once.
    click_selector(&mut vcx, "add-node-palette-trigger");
    assert!(vcx.debug_bounds("add-node-palette-menu").is_some());
    let mut seen = 0usize;
    for category in NodePaletteCategory::ALL {
        for &kind in category.node_kinds() {
            assert!(
                vcx.debug_bounds(add_node_item_id(kind)).is_some(),
                "missing palette item `{}`",
                add_node_item_id(kind)
            );
            seen += 1;
        }
    }
    assert_eq!(seen, 14);
    assert!(vcx.debug_bounds(ADD_NODE_GROUP_ITEM_ID).is_some());

    // Clicking an item adds the node and closes the palette.
    let before_count = window
        .read_with(&vcx, |app, _| {
            app.current_graph_snapshot().unwrap().nodes.len()
        })
        .unwrap();
    click_selector(&mut vcx, add_node_item_id(GraphNodeKind::Reverb));
    window
        .read_with(&vcx, |app, _| {
            assert_eq!(
                app.current_graph_snapshot().unwrap().nodes.len(),
                before_count + 1
            );
            assert!(app.active_context_menu().is_none());
        })
        .unwrap();

    // Clicking Group adds an empty group and closes the palette.
    let before_groups = window
        .read_with(&vcx, |app, _| {
            app.current_graph_snapshot().unwrap().node_groups.len()
        })
        .unwrap();
    click_selector(&mut vcx, "add-node-palette-trigger");
    click_selector(&mut vcx, ADD_NODE_GROUP_ITEM_ID);
    window
        .read_with(&vcx, |app, _| {
            assert_eq!(
                app.current_graph_snapshot().unwrap().node_groups.len(),
                before_groups + 1
            );
            assert!(app.active_context_menu().is_none());
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0201_i5_a4_overflow_and_palette_catalog_and_exclusivity(cx: &mut gpui::TestAppContext) {
    // 1. Default catalog registration, contrast AA, and 24px target size.
    let catalog = UiCatalog::default_catalog();
    assert!(catalog.all_contrast_pairs_meet_aa());
    assert!(catalog.all_targets_meet_adr0056());
    for required_id in [
        "overflow-menu",
        "collapsible-details",
        "add-node-palette-menu",
    ] {
        assert!(
            catalog.entries.iter().any(|e| e.id == required_id),
            "missing catalog entry `{required_id}`"
        );
    }

    let cat_win = cx.open_window(size(px(1360.0), px(860.0)), |_w, _cx| UiCatalogView::new());
    let mut cat_vcx = VisualTestContext::from_window(cat_win.into(), cx);
    cat_vcx.run_until_parked();
    for card_id in [
        "overflow-menu",
        "collapsible-details",
        "add-node-palette-menu",
    ] {
        let b = cat_vcx
            .debug_bounds(card_id)
            .unwrap_or_else(|| panic!("missing catalog card `{card_id}`"));
        assert!(f32::from(b.size.width) > 0.0 && f32::from(b.size.height) > 0.0);
    }
    for trigger_id in [
        "cat-overflow-trigger",
        "cat-collapsible-toggle",
        "cat-add-node-trigger",
    ] {
        let b = cat_vcx
            .debug_bounds(trigger_id)
            .unwrap_or_else(|| panic!("missing catalog trigger `{trigger_id}`"));
        let bw: f32 = b.size.width.into();
        let bh: f32 = b.size.height.into();
        assert!(
            bw >= WCAG_TARGET_MIN_PX,
            "{trigger_id} width {bw} < {WCAG_TARGET_MIN_PX}"
        );
        assert!(
            bh >= WCAG_TARGET_MIN_PX,
            "{trigger_id} height {bh} < {WCAG_TARGET_MIN_PX}"
        );
    }

    // 2. SettingsTab::default() remains Recording and Audio/Appearance/Advanced exist.
    assert_eq!(SettingsTab::default(), SettingsTab::Recording);

    // 3. Exclusivity between OverflowMenu and AddNodePaletteMenu + Escape dismissal.
    let dir = temp_dir("i5-a4");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut vcx, |app, _, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    click_selector(&mut vcx, "node-editor-view-trigger");
    window
        .read_with(&vcx, |app, _| {
            assert!(matches!(
                app.active_context_menu(),
                Some(ContextMenuState::Overflow {
                    menu_id: "node-editor-view-menu",
                    ..
                })
            ));
        })
        .unwrap();

    click_selector(&mut vcx, "add-node-palette-trigger");
    assert!(vcx.debug_bounds("node-editor-view-menu").is_none());
    assert!(vcx.debug_bounds("add-node-palette-menu").is_some());

    let outcome = window
        .update(&mut vcx, |app, _, cx| {
            let outcome = app.handle_escape_key();
            cx.notify();
            outcome
        })
        .unwrap();
    vcx.run_until_parked();
    assert_eq!(outcome, EscapeOutcome::ClosedContextMenu);
    assert!(vcx.debug_bounds("add-node-palette-menu").is_none());

    // Also verify Escape keystroke event path compiles cleanly.
    let _ = KeyDownEvent {
        keystroke: Keystroke::parse("escape").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };

    // 4. Settings -> Audio contains Buffer presets and Advanced contains Stream Deck Bridge.
    window
        .update(&mut vcx, |app, _, cx| {
            app.open_settings_panel();
            app.set_settings_tab(SettingsTab::Audio);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("waveform-buffer-presets").is_some());
    window
        .update(&mut vcx, |app, _, cx| {
            app.set_settings_tab(SettingsTab::Advanced);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("se-bridge-status").is_some());

    let _ = fs::remove_dir_all(&dir);
}
