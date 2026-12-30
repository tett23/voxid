//! GUI tests for root ADR 0170: portable DSP chain export/import modals, Preview & Slot Mapping,
//! configuration profile saving, and single-step Undo via `EngineReconciler::diff`.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext};
use voxid::chain::{ChainApplyMode, FORBIDDEN_KEYS};
use voxid::config::{
    AudioGraphConfig, EqBandConfig, EqFilterType, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, InputDevice, InputSourceKind, NodePosition, OutputDevice, OutputTargetKind,
    ParametricEqConfig, VoxidConfig, WindowBoundsConfig,
};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0170-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sender_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("mic-sender", "Sender Mic");
    mic.driver_device = Some("UID-SENDER-MIC".to_string());
    mic.source_kind = InputSourceKind::PhysicalDevice;
    cfg.inputs.push(mic);

    let mut out = OutputDevice::new("out-sender", "Sender Out");
    out.driver_device = Some("UID-SENDER-OUT".to_string());
    out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(out);

    cfg.local_bridge.auth_token = Some("sender-secret".to_string());
    cfg.obs_websocket.password = Some("sender-obs-pass".to_string());
    cfg.master_eq = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::Peaking,
            freq_hz: 2000.0,
            gain_db: 3.0,
            q: 1.2,
            slope_db_oct: 12,
        }],
    };
    cfg.howling_guard.threshold_dbfs = -7.5;
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in-1".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("UID-SENDER-MIC".to_string()),
                device_id: Some("mic-sender".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "gate-1".to_string(),
                kind: GraphNodeKind::NoiseGate,
                label: Some("Gate".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 200.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "reverb-1".to_string(),
                kind: GraphNodeKind::Reverb,
                label: Some("Room".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 360.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "out-1".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("UID-SENDER-OUT".to_string()),
                device_id: Some("out-sender".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 520.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "gate-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "gate-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "reverb-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "reverb-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: Vec::new(),
    });
    cfg
}

fn receiver_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut mic = InputDevice::new("mic-receiver", "Receiver Mic");
    mic.driver_device = Some("UID-RECEIVER-MIC".to_string());
    mic.source_kind = InputSourceKind::PhysicalDevice;
    cfg.inputs.push(mic);

    let mut out = OutputDevice::new("out-receiver", "Receiver Out");
    out.driver_device = Some("UID-RECEIVER-OUT".to_string());
    out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(out);

    cfg.window_bounds = Some(WindowBoundsConfig {
        x: 50.0,
        y: 60.0,
        width: 1360.0,
        height: 800.0,
        display_uuid: None,
    });
    cfg.local_bridge.auth_token = Some("receiver-secret".to_string());
    cfg
}

#[gpui::test]
async fn adr0170_i5_a3_gui_export_import_preview_mapping_and_single_undo(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("ui");
    let rt_sender = dir.join("rt-sender");
    let rt_empty = dir.join("rt-empty");
    let rt_recv = dir.join("rt-recv");
    let src_cfg_path = dir.join("sender.toml");
    let dst_cfg_path = dir.join("receiver.toml");
    let empty_cfg_path = dir.join("empty.toml");
    let export_path = dir.join("shared.voxid-chain.toml");

    save_config(&src_cfg_path, &sender_config()).unwrap();
    save_config(&dst_cfg_path, &receiver_config()).unwrap();
    save_config(&empty_cfg_path, &VoxidConfig::default()).unwrap();

    // 1. Export file + clipboard copy from sender window.
    let sender_win = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            src_cfg_path.clone(),
            rt_sender.clone(),
        )
    });
    let mut svcx = VisualTestContext::from_window(sender_win.into(), cx);
    svcx.run_until_parked();

    let copied_toml = svcx
        .update_window(sender_win.into(), |root, _window, cx| {
            let app = root.downcast::<VoxidApp>().unwrap();
            app.update(cx, |app, cx| {
                app.open_chain_export_modal();
                app.chain_export.name = "Agency Mic Chain".to_string();
                app.chain_export.author = "Audio Team".to_string();
                app.chain_export.include_howling_guard = true;
                app.save_portable_chain_to_path(&export_path).unwrap();
                let copied = app.copy_portable_chain_to_clipboard(cx).unwrap();
                cx.notify();
                copied
            })
        })
        .unwrap();
    svcx.run_until_parked();

    assert!(svcx.debug_bounds("chain-export-modal").is_some());
    let disk_toml = fs::read_to_string(&export_path).unwrap();
    assert_eq!(disk_toml, copied_toml);
    for forbidden in FORBIDDEN_KEYS {
        assert!(!disk_toml.contains(forbidden), "leaked `{forbidden}`");
    }
    assert!(!disk_toml.contains("UID-SENDER-MIC"));
    assert!(!disk_toml.contains("sender-secret"));

    // 2. Empty device environment shows warning and disables Apply.
    let empty_win = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            empty_cfg_path.clone(),
            rt_empty.clone(),
        )
    });
    let mut evcx = VisualTestContext::from_window(empty_win.into(), cx);
    evcx.run_until_parked();

    evcx.update_window(empty_win.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            app.stage_portable_chain_import_from_path(&export_path)
                .unwrap();
            let preview = app.ui.chain_preview().unwrap();
            assert!(!preview.all_slots_mapped());
            cx.notify();
        });
    })
    .unwrap();
    evcx.run_until_parked();

    assert!(evcx.debug_bounds("chain-preview-modal").is_some());
    assert!(
        evcx.debug_bounds("chain-no-input-devices-warning")
            .is_some()
    );
    assert!(
        evcx.debug_bounds("chain-no-output-devices-warning")
            .is_some()
    );

    // 3. Receiver window: invalid TOML error, then valid preview -> auto-select -> apply -> 1-step Undo.
    let recv_win = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            dst_cfg_path.clone(),
            rt_recv.clone(),
        )
    });
    let mut rvcx = VisualTestContext::from_window(recv_win.into(), cx);
    rvcx.run_until_parked();

    let before_cfg = rvcx
        .update_window(recv_win.into(), |root, _window, cx| {
            let app = root.downcast::<VoxidApp>().unwrap();
            app.update(cx, |app, cx| {
                let before = app.desired_config.clone();

                // Invalid TOML shows plain error without raw serde text.
                app.open_chain_import_modal();
                let err = app
                    .stage_portable_chain_import_str(
                        "format_version = 1\nauth_token = \"x\"\n[metadata]\nname = \"Bad\"\n",
                    )
                    .unwrap_err();
                assert!(err.contains("auth_token"));
                assert!(!err.contains("serde"));

                // Valid TOML transitions to Preview & Slot Mapping with auto-selected devices.
                app.stage_portable_chain_import_str(&copied_toml).unwrap();
                let preview = app.ui.chain_preview().unwrap();
                assert!(preview.all_slots_mapped());
                assert_eq!(
                    preview.slot_mapping.inputs.get("mic-1").map(String::as_str),
                    Some("mic-receiver")
                );
                assert_eq!(
                    preview
                        .slot_mapping
                        .outputs
                        .get("out-1")
                        .map(String::as_str),
                    Some("out-receiver")
                );
                assert!(preview.summary.included_en.contains("Noise Gate"));
                assert!(preview.summary.included_en.contains("Reverb"));
                cx.notify();
                before
            })
        })
        .unwrap();
    rvcx.run_until_parked();

    assert!(rvcx.debug_bounds("chain-preview-modal").is_some());
    assert!(rvcx.debug_bounds("chain-preview-summary").is_some());

    // Apply InsertIntoCurrent -> single undo entry + toast with Undo button.
    rvcx.update_window(recv_win.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert_eq!(app.undo_stack.len(), 0);
            app.apply_staged_portable_chain().unwrap();
            assert_eq!(app.undo_stack.len(), 1);
            assert_eq!(app.desired_config.howling_guard.threshold_dbfs, -7.5);
            assert_eq!(app.desired_config.master_eq.bands.len(), 1);
            assert!(
                app.desired_config
                    .graph
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|n| n.kind == GraphNodeKind::Reverb)
            );
            assert!(app.chain_toast.as_ref().is_some_and(|t| t.can_undo));
            cx.notify();
        });
    })
    .unwrap();
    rvcx.run_until_parked();

    assert!(rvcx.debug_bounds("chain-toast").is_some());
    assert!(rvcx.debug_bounds("chain-toast-undo").is_some());

    // Single Undo restores exact pre-import VoxidConfig (graph, master_eq, howling_guard).
    rvcx.update_window(recv_win.into(), |root, _window, cx| {
        let app = root.downcast::<VoxidApp>().unwrap();
        app.update(cx, |app, cx| {
            assert!(app.undo_last_chain_import());
            assert_eq!(app.undo_stack.len(), 0);
            assert_eq!(app.desired_config, before_cfg);
            assert_eq!(
                app.bridge().as_ref().unwrap().committed_config(),
                &before_cfg
            );
            assert!(app.chain_toast.is_none());

            // A profile is not switched while the daemon still applies the undo (root ADR 0278).
            app.finish_loading_audio_for_test();
            // Also verify "Save as new Configuration Profile" path preserves machine-local settings.
            app.stage_portable_chain_import_str(&copied_toml).unwrap();
            app.set_chain_import_apply_mode(ChainApplyMode::ReplaceGraph, true);
            app.ui.chain_preview_mut().unwrap().new_profile_id = "agency-mic-gui".to_string();
            app.apply_staged_portable_chain().unwrap();
            assert_eq!(app.config_profile_label(), "Agency Mic Chain");
            assert_eq!(app.desired_config.window_bounds, before_cfg.window_bounds);
            assert_eq!(
                app.desired_config.local_bridge.auth_token.as_deref(),
                Some("receiver-secret")
            );
            cx.notify();
        });
    })
    .unwrap();
    rvcx.run_until_parked();

    let saved_profile_path = dir.join("config-profiles/agency-mic-gui.toml");
    assert!(saved_profile_path.exists());
    let saved_profile_toml = fs::read_to_string(&saved_profile_path).unwrap();
    assert!(!saved_profile_toml.contains("window_bounds"));
    assert!(!saved_profile_toml.contains("receiver-secret"));

    let _ = fs::remove_dir_all(&dir);
}
