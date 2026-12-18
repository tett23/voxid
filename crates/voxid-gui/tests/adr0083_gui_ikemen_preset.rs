use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, InputDevice, NodePosition, OutputDevice, VoiceTuningMode, VoxidConfig,
};
use voxid::edit;
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0083-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn vc_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-vc".to_string(),
                kind: GraphNodeKind::VoiceConversion,
                label: None,
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 220.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 400.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        node_groups: Vec::new(),
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
    });
    cfg.normalized()
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected `{selector}` to be rendered"));
    let center = bounds.center();
    vcx.simulate_mouse_move(center, None, gpui::Modifiers::default());
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position: center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    });
    vcx.run_until_parked();
}

#[gpui::test]
async fn adr0083_i2_a2_startup_non_destructive_and_custom_ikemen_preserved(
    cx: &mut gpui::TestAppContext,
) {
    // 1. Empty directory: startup must not auto-create ikemen-voice.toml or ikemen-sampled.toml
    let empty_dir = temp_dir("empty");
    let empty_cfg = empty_dir.join("config.toml");
    vfs::save_config(&empty_cfg, &vc_config()).unwrap();

    let mut bridge =
        GuiEngineBridge::startup_for_test(empty_cfg.clone(), empty_dir.clone()).unwrap();
    assert!(bridge.profiles().is_empty());
    assert_eq!(bridge.active_profile_id(), None);
    assert!(
        !vfs::profile_path(&empty_cfg, "ikemen-voice")
            .unwrap()
            .exists()
    );
    assert!(
        !vfs::profile_path(&empty_cfg, "ikemen-sampled")
            .unwrap()
            .exists()
    );
    let _ = bridge.shutdown();

    let empty_win = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, empty_cfg.clone(), empty_dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(empty_win.into(), cx);
    vcx.run_until_parked();
    assert!(
        !vfs::profile_path(&empty_cfg, "ikemen-voice")
            .unwrap()
            .exists()
    );
    assert!(
        !vfs::profile_path(&empty_cfg, "ikemen-sampled")
            .unwrap()
            .exists()
    );
    empty_win
        .update(&mut vcx, |this, _, _| {
            assert!(this.profiles_snapshot().is_empty());
        })
        .unwrap();

    // 2. Existing p1/p2 directory: profile-cycle selects p1, not ikemen-*
    let p_dir = temp_dir("cycle");
    let p_cfg = p_dir.join("config.toml");
    vfs::save_config(&p_cfg, &vc_config()).unwrap();
    let p1 = edit::create_voice_profile("p1", Some("Profile 1"), VoiceTuningMode::Manual).unwrap();
    let p2 = edit::create_voice_profile("p2", Some("Profile 2"), VoiceTuningMode::Manual).unwrap();
    vfs::save_profile(&p_cfg, &p1).unwrap();
    vfs::save_profile(&p_cfg, &p2).unwrap();

    let cycle_win = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, p_cfg.clone(), p_dir.clone())
    });
    let mut vcx_cycle = VisualTestContext::from_window(cycle_win.into(), cx);
    vcx_cycle.run_until_parked();
    click_selector(&mut vcx_cycle, "profile-cycle");
    cycle_win
        .update(&mut vcx_cycle, |this, _, _| {
            this.flush_pending_save().unwrap();
        })
        .unwrap();
    let loaded = vfs::load_config(&p_cfg).unwrap().unwrap();
    assert_eq!(loaded.active_profile.as_deref(), Some("p1"));
    assert!(!vfs::profile_path(&p_cfg, "ikemen-voice").unwrap().exists());
    assert!(
        !vfs::profile_path(&p_cfg, "ikemen-sampled")
            .unwrap()
            .exists()
    );

    // 3. Customized ikemen-voice.toml (pitch_semitones = -3.5) and ikemen-sampled.toml (target_f0_hz = 105.0) are never overwritten
    let custom_dir = temp_dir("custom");
    let custom_cfg = custom_dir.join("config.toml");
    vfs::save_config(&custom_cfg, &vc_config()).unwrap();

    let custom_ikemen = edit::update_voice_profile_params(
        &BuiltInVoicePreset::IkemenVoice.to_profile_config(),
        None,
        Some(-3.5),
        None,
        None,
        None,
    )
    .unwrap();
    vfs::save_profile(&custom_cfg, &custom_ikemen).unwrap();

    let mut custom_sampled = BuiltInVoicePreset::IkemenSampled.to_profile_config();
    custom_sampled.target_f0_hz = Some(105.0);
    custom_sampled.validate().unwrap();
    vfs::save_profile(&custom_cfg, &custom_sampled).unwrap();

    let mut custom_bridge =
        GuiEngineBridge::startup_for_test(custom_cfg.clone(), custom_dir.clone()).unwrap();
    let ensured_voice = custom_bridge
        .ensure_preset_profile(BuiltInVoicePreset::IkemenVoice)
        .unwrap();
    assert_eq!(ensured_voice.params.pitch_semitones, -3.5);
    let ensured_sampled = custom_bridge
        .ensure_preset_profile(BuiltInVoicePreset::IkemenSampled)
        .unwrap();
    assert_eq!(ensured_sampled.target_f0_hz, Some(105.0));
    let _ = custom_bridge.shutdown();

    let custom_win = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            custom_cfg.clone(),
            custom_dir.clone(),
        )
    });
    let mut vcx_custom = VisualTestContext::from_window(custom_win.into(), cx);
    vcx_custom.run_until_parked();
    custom_win
        .update(&mut vcx_custom, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = false;
            this.state.graph_selection = Some(GraphSelectionTarget::GraphNode("n-vc".to_string()));
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx_custom.run_until_parked();

    click_selector(&mut vcx_custom, "prof-preset-ikemen-voice");
    custom_win
        .update(&mut vcx_custom, |this, _, _| {
            this.flush_pending_save().unwrap();
        })
        .unwrap();
    let on_disk_voice = vfs::load_profile(&custom_cfg, "ikemen-voice").unwrap();
    assert_eq!(on_disk_voice.params.pitch_semitones, -3.5);
    let loaded_cfg = vfs::load_config(&custom_cfg).unwrap().unwrap();
    assert_eq!(loaded_cfg.active_profile.as_deref(), Some("ikemen-voice"));

    click_selector(&mut vcx_custom, "prof-preset-ikemen-sampled");
    custom_win
        .update(&mut vcx_custom, |this, _, _| {
            this.flush_pending_save().unwrap();
        })
        .unwrap();
    let on_disk_sampled = vfs::load_profile(&custom_cfg, "ikemen-sampled").unwrap();
    assert_eq!(on_disk_sampled.target_f0_hz, Some(105.0));
    let loaded_cfg2 = vfs::load_config(&custom_cfg).unwrap().unwrap();
    assert_eq!(
        loaded_cfg2.active_profile.as_deref(),
        Some("ikemen-sampled")
    );

    let _ = fs::remove_dir_all(&empty_dir);
    let _ = fs::remove_dir_all(&p_dir);
    let _ = fs::remove_dir_all(&custom_dir);
}

#[gpui::test]
async fn adr0083_i3_a3_gui_one_click_add_switch_delete_and_restore(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("restore");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &vc_config()).unwrap();

    let warm = edit::create_voice_profile("warm", Some("Warm"), VoiceTuningMode::Manual).unwrap();
    vfs::save_profile(&cfg_path, &warm).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, window, cx| {
            this.state.center_pane_mode = CenterPaneMode::NodeEditor;
            this.state.right_pane_collapsed = false;
            this.state.graph_selection = Some(GraphSelectionTarget::GraphNode("n-vc".to_string()));
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("right-pane-profile-presets").is_some());
    let b_moe = vcx.debug_bounds("prof-preset-moe-voice").unwrap();
    let b_ikemen = vcx.debug_bounds("prof-preset-ikemen-voice").unwrap();
    let b_sampled = vcx.debug_bounds("prof-preset-ikemen-sampled").unwrap();
    assert!(b_moe.intersect(&b_ikemen).is_empty());
    assert!(b_moe.intersect(&b_sampled).is_empty());
    assert!(b_ikemen.intersect(&b_sampled).is_empty());

    // 1. Click prof-preset-ikemen-voice -> creates ikemen-voice.toml, activates, syncs node params
    click_selector(&mut vcx, "prof-preset-ikemen-voice");
    window
        .update(&mut vcx, |this, _, _| {
            this.flush_pending_save().unwrap();
            let active = this.active_voice_conversion_node().unwrap();
            assert_eq!(
                active
                    .params
                    .get("pitch_semitones")
                    .and_then(|v| v.as_float()),
                Some(-2.0)
            );
            assert_eq!(
                active
                    .params
                    .get("formant_shift_st")
                    .and_then(|v| v.as_float()),
                Some(-2.0)
            );
        })
        .unwrap();
    assert!(
        vfs::profile_path(&cfg_path, "ikemen-voice")
            .unwrap()
            .exists()
    );
    let cfg = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(cfg.active_profile.as_deref(), Some("ikemen-voice"));

    // 2. Click prof-preset-ikemen-sampled -> creates ikemen-sampled.toml, activates, syncs node params (including target_f0_hz = 110.0)
    click_selector(&mut vcx, "prof-preset-ikemen-sampled");
    window
        .update(&mut vcx, |this, _, _| {
            this.flush_pending_save().unwrap();
            let active = this.active_voice_conversion_node().unwrap();
            assert_eq!(
                active
                    .params
                    .get("pitch_semitones")
                    .and_then(|v| v.as_float()),
                Some(0.0)
            );
            assert_eq!(
                active
                    .params
                    .get("formant_shift_st")
                    .and_then(|v| v.as_float()),
                Some(-2.5)
            );
            assert_eq!(
                active.params.get("target_f0_hz").and_then(|v| v.as_float()),
                Some(110.0)
            );
        })
        .unwrap();
    assert!(
        vfs::profile_path(&cfg_path, "ikemen-sampled")
            .unwrap()
            .exists()
    );
    let cfg2 = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(cfg2.active_profile.as_deref(), Some("ikemen-sampled"));

    // 3. Switch back to warm and delete both ikemen-voice and ikemen-sampled
    click_selector(&mut vcx, "prof-row-warm");
    click_selector(&mut vcx, "prof-del-ikemen-voice");
    click_selector(&mut vcx, "prof-del-ikemen-sampled");
    window
        .update(&mut vcx, |this, _, _| {
            this.flush_pending_save().unwrap();
            assert!(
                !this
                    .profiles_snapshot()
                    .iter()
                    .any(|p| p.id == "ikemen-voice")
            );
            assert!(
                !this
                    .profiles_snapshot()
                    .iter()
                    .any(|p| p.id == "ikemen-sampled")
            );
        })
        .unwrap();
    assert!(
        !vfs::profile_path(&cfg_path, "ikemen-voice")
            .unwrap()
            .exists()
    );
    assert!(
        !vfs::profile_path(&cfg_path, "ikemen-sampled")
            .unwrap()
            .exists()
    );

    // 4. Click both preset buttons again -> restores both TOMLs and activates them
    click_selector(&mut vcx, "prof-preset-ikemen-voice");
    window
        .update(&mut vcx, |this, _, _| {
            this.flush_pending_save().unwrap();
            assert!(
                this.profiles_snapshot()
                    .iter()
                    .any(|p| p.id == "ikemen-voice")
            );
        })
        .unwrap();
    assert!(
        vfs::profile_path(&cfg_path, "ikemen-voice")
            .unwrap()
            .exists()
    );

    click_selector(&mut vcx, "prof-preset-ikemen-sampled");
    window
        .update(&mut vcx, |this, _, _| {
            this.flush_pending_save().unwrap();
            assert!(
                this.profiles_snapshot()
                    .iter()
                    .any(|p| p.id == "ikemen-sampled")
            );
        })
        .unwrap();
    assert!(
        vfs::profile_path(&cfg_path, "ikemen-sampled")
            .unwrap()
            .exists()
    );
    let cfg_restored = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(
        cfg_restored.active_profile.as_deref(),
        Some("ikemen-sampled")
    );

    let _ = fs::remove_dir_all(&dir);
}
