use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoiceTuningMode, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;
use voxid_gui::node_editor::{clamp_dsp_node_param, dsp_node_param_summary};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0038-gui-{label}-{}-{n}",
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
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[test]
fn adr0038_a4_cli_profile_commands_and_gui_controls() {
    // 1. Parameter clamping and badge summary
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::VoiceConversion, "pitch_semitones", 25.0),
        12.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::VoiceConversion, "formant_shift_st", -20.0),
        -12.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::VoiceConversion, "stereo_width_pct", 300.0),
        200.0
    );
    assert_eq!(
        clamp_dsp_node_param(GraphNodeKind::VoiceConversion, "mix_pct", 150.0),
        100.0
    );

    let mut vc_node = GraphNodeConfig {
        id: "vc-1".to_string(),
        kind: GraphNodeKind::VoiceConversion,
        label: None,
        device_id: None,
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: BTreeMap::new(),
    };
    vc_node.params.insert(
        "voice_tuning_mode".to_string(),
        toml::Value::String("live_dynamic".to_string()),
    );
    vc_node
        .params
        .insert("pitch_semitones".to_string(), toml::Value::Float(2.5));
    assert_eq!(
        dsp_node_param_summary(&vc_node).as_deref(),
        Some("Live +2.5st")
    );

    // 2. CLI `voxid profile --help` and CRUD subcommands
    let dir = temp_dir("cli");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &vc_config()).unwrap();

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();

    let help = Command::new("cargo")
        .current_dir(&workspace_root)
        .args(["run", "-q", "-p", "voxid-cli", "--", "profile", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_stdout = String::from_utf8_lossy(&help.stdout);
    assert!(help_stdout.contains("Manage voice conversion profiles (profiles/<id>.toml)"));
    assert!(help_stdout.contains("calibrate"));
    assert!(help_stdout.contains("delete"));

    let cli_rt_dir = dir.join("rt-cli");
    fs::create_dir_all(&cli_rt_dir).unwrap();
    let run_cli = |args: &[&str]| -> std::process::Output {
        Command::new("cargo")
            .current_dir(&workspace_root)
            .env("VOXID_RUNTIME_DIR", &cli_rt_dir)
            .args(["run", "-q", "-p", "voxid-cli", "--", "--config"])
            .arg(&cfg_path)
            .args(args)
            .output()
            .unwrap()
    };

    assert!(
        run_cli(&[
            "profile", "create", "warm", "--name", "Warm", "--mode", "manual"
        ])
        .status
        .success()
    );
    assert!(
        run_cli(&[
            "profile",
            "set",
            "warm",
            "--mode",
            "live_dynamic",
            "--pitch",
            "-2.0",
            "--formant",
            "-1.0",
            "--width",
            "115",
            "--mix",
            "90"
        ])
        .status
        .success()
    );
    let use_out = run_cli(&["profile", "use", "warm"]);
    assert!(
        use_out.status.success(),
        "profile use failed: {}",
        String::from_utf8_lossy(&use_out.stderr)
    );

    let list_out = run_cli(&["profile", "list"]);
    assert!(list_out.status.success());
    assert!(String::from_utf8_lossy(&list_out.stdout).contains("* warm"));

    assert!(
        run_cli(&[
            "profile",
            "calibrate",
            "warm",
            "--input",
            "in-1",
            "--duration-ms",
            "500"
        ])
        .status
        .success()
    );
    let show_out = run_cli(&["profile", "show", "warm"]);
    assert!(show_out.status.success());
    assert!(String::from_utf8_lossy(&show_out.stdout).contains("[baseline]"));

    // Deleting active profile fails; creating + deleting inactive succeeds.
    assert!(!run_cli(&["profile", "delete", "warm"]).status.success());
    assert!(
        run_cli(&["profile", "create", "temp", "--mode", "sampled"])
            .status
            .success()
    );
    assert!(run_cli(&["profile", "delete", "temp"]).status.success());

    // 3. Bridge profile management + calibration
    let rt_dir = dir.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir).unwrap();
    assert_eq!(bridge.active_profile_id(), Some("warm"));

    bridge
        .create_profile("studio", Some("Studio"), VoiceTuningMode::Manual)
        .unwrap();
    bridge
        .duplicate_profile("studio", "studio-2", Some("Studio 2"))
        .unwrap();
    bridge.rename_profile("studio-2", "Studio Bright").unwrap();
    bridge.switch_profile("studio-2").unwrap();
    assert_eq!(bridge.active_profile_id(), Some("studio-2"));

    // Calibrate voice conversion node via bridge
    let sample: Vec<f32> = (0..16_000)
        .map(|i| 0.35 * (TAU * 190.0 * (i as f32) / 48_000.0).sin())
        .collect();
    let baseline = bridge
        .calibrate_voice_conversion_node("n-vc", &sample, 48_000)
        .unwrap();
    assert!((baseline.f0_median_hz - 190.0).abs() < 6.0);

    bridge.delete_profile("studio").unwrap();
    let _ = bridge.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
async fn adr0038_a4_gpui_inspector_and_profile_cycle(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("gpui");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &vc_config()).unwrap();

    // Pre-create two profiles on disk before starting VoxidApp
    let p1 = voxid::edit::create_voice_profile("p1", Some("Profile 1"), VoiceTuningMode::Manual)
        .unwrap();
    let p2 =
        voxid::edit::create_voice_profile("p2", Some("Profile 2"), VoiceTuningMode::LiveDynamic)
            .unwrap();
    vfs::save_profile(&cfg_path, &p1).unwrap();
    vfs::save_profile(&cfg_path, &p2).unwrap();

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

    for selector in [
        "profile-cycle",
        "node-param-badge-n-vc",
        "inline-vc-mode-manual",
        "inline-vc-mode-sampled",
        "inline-vc-mode-live",
        "inline-dsp-pitch_semitones-plus",
        "inline-vc-calibrate-sample",
    ] {
        assert!(
            vcx.debug_bounds(selector).is_some(),
            "expected `{selector}` to be rendered"
        );
    }

    // Click profile-cycle to switch from (none) -> p1
    let cycle_center = vcx.debug_bounds("profile-cycle").unwrap().center();
    vcx.simulate_mouse_move(cycle_center, None, gpui::Modifiers::default());
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: cycle_center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position: cycle_center,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |this, _, _| {
            this.flush_pending_save().unwrap();
        })
        .unwrap();

    let loaded = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(loaded.active_profile.as_deref(), Some("p1"));
    let _ = fs::remove_dir_all(&dir);
}
