//! Integration tests for ADR 0085 GUI VoiceConversion expression sliders
//! (`breathiness_pct`, `spectral_tilt_db`) and MoeVoice preset sync.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, VisualTestContext, point,
    px,
};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::fs as vfs;
use voxid::ui_state::{CenterPaneMode, GraphSelectionTarget};
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0085-gui-{label}-{}-{n}",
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
    vcx.simulate_mouse_move(center, None, Modifiers::default());
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: center,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: center,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    vcx.run_until_parked();
}

fn node_param_f64(cfg: &VoxidConfig, key: &str) -> Option<f64> {
    cfg.graph.as_ref().and_then(|g| {
        g.nodes
            .iter()
            .find(|n| n.id == "n-vc")
            .and_then(|n| n.params.get(key))
            .and_then(|v| v.as_float())
    })
}

#[gpui::test]
async fn adr0085_i3_a4_gui_vc_sliders_and_profile_sync(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("vc-sliders");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &vc_config()).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, window, cx| {
            app.state.center_pane_mode = CenterPaneMode::NodeEditor;
            app.state.right_pane_collapsed = false;
            app.layout_mut_for_test()
                .edit_for_test(|c| c.show_eq_panel = false);
            app.state.graph_selection = Some(GraphSelectionTarget::GraphNode("n-vc".to_string()));
            cx.notify();
            window.refresh();
        })
        .unwrap();
    vcx.run_until_parked();

    // 1. Single canonical inline inspector renders VC sliders; right pane suppresses duplicate (ADR 0201).
    for sel in [
        "inline-dsp-breathiness_pct-slider",
        "inline-dsp-spectral_tilt_db-slider",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "expected `{sel}` to be rendered"
        );
    }
    assert!(vcx.debug_bounds("dsp-breathiness_pct-slider").is_none());
    assert!(vcx.debug_bounds("right-pane-vc-editing-hint").is_some());

    // 2. Drag breathiness slider to ~50%
    let breath_bounds = vcx
        .debug_bounds("inline-dsp-breathiness_pct-slider")
        .unwrap();
    let start_pt = point(breath_bounds.origin.x + px(4.0), breath_bounds.center().y);
    let mid_pt = breath_bounds.center();
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: start_pt,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseMoveEvent {
        position: mid_pt,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    vcx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: mid_pt,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _, _| {
            app.flush_pending_save().unwrap();
        })
        .unwrap();
    let after_drag = vfs::load_config(&cfg_path).unwrap().unwrap();
    let dragged_breath = node_param_f64(&after_drag, "breathiness_pct").unwrap_or(0.0);
    assert!(
        dragged_breath > 20.0 && dragged_breath < 80.0,
        "expected dragged breathiness_pct around 50%, got {dragged_breath}"
    );

    // 3. +/- and Reset buttons work for spectral_tilt_db
    click_selector(&mut vcx, "inline-dsp-spectral_tilt_db-plus");
    window
        .update(&mut vcx, |app, _, _| {
            app.flush_pending_save().unwrap();
        })
        .unwrap();
    let after_plus = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!((node_param_f64(&after_plus, "spectral_tilt_db").unwrap() - 0.5).abs() < 1e-4);

    click_selector(&mut vcx, "inline-dsp-spectral_tilt_db-minus");
    window
        .update(&mut vcx, |app, _, _| {
            app.flush_pending_save().unwrap();
        })
        .unwrap();
    let after_minus = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!(
        node_param_f64(&after_minus, "spectral_tilt_db")
            .unwrap()
            .abs()
            < 1e-4
    );

    click_selector(&mut vcx, "inline-dsp-breathiness_pct-reset");
    window
        .update(&mut vcx, |app, _, _| {
            app.flush_pending_save().unwrap();
        })
        .unwrap();
    let after_reset = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert!(
        node_param_f64(&after_reset, "breathiness_pct")
            .unwrap()
            .abs()
            < 1e-4
    );

    // 4. Applying MoeVoice preset syncs breathiness_pct == 18.0 and spectral_tilt_db == 3.0
    click_selector(&mut vcx, "prof-preset-moe-voice");
    window
        .update(&mut vcx, |app, _, _| {
            app.flush_pending_save().unwrap();
        })
        .unwrap();

    let after_moe = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(after_moe.active_profile.as_deref(), Some("moe-voice"));
    assert!((node_param_f64(&after_moe, "breathiness_pct").unwrap() - 18.0).abs() < 1e-4);
    assert!((node_param_f64(&after_moe, "spectral_tilt_db").unwrap() - 3.0).abs() < 1e-4);

    let moe_profile = vfs::load_profile(&cfg_path, "moe-voice").unwrap();
    assert_eq!(moe_profile.params.breathiness_pct, 18.0);
    assert_eq!(moe_profile.params.spectral_tilt_db, 3.0);

    let _ = fs::remove_dir_all(&dir);
}
