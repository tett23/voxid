//! GUI integration tests for ADR 0074: Settings - Audio Recording target filter,
//! display names, and inactive target fallback.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, RecordingConfig, RecordingTarget, VoxidConfig,
    eligible_recording_targets,
};
use voxid::fs::{load_config, save_config};
use voxid::ui_state::GraphSelectionTarget;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0074-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    enabled: bool,
    x: f32,
    y: f32,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled,
        bypass: false,
        position: NodePosition { x, y },
        params: BTreeMap::new(),
    }
}

fn edge_cfg(from: &str, to: &str, enabled: bool) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled,
    }
}

#[gpui::test]
async fn adr0074_i1_i2_i3_adr0090_i2_i3_gui_settings_panel_retains_off_and_falls_back_unconnected(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("s");
    let cfg_path = dir.join("config.toml");

    let mut cfg = VoxidConfig::default();
    // Active input 1 (connected)
    cfg.inputs.push(InputDevice::new("in-3", "Mic 1"));
    // Disabled input (even though connected in graph)
    let mut disabled_in = InputDevice::new("in-2", "Disabled Mic");
    disabled_in.enabled = false;
    cfg.inputs.push(disabled_in);
    // Active output 1 (connected)
    cfg.outputs.push(OutputDevice::new("out-2", "Main"));
    // Unconnected output
    cfg.outputs.push(OutputDevice::new("out-9", "Orphan Bus"));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in-3",
                GraphNodeKind::Input,
                Some("in-3"),
                true,
                40.0,
                40.0,
            ),
            node_cfg(
                "n-in-2",
                GraphNodeKind::Input,
                Some("in-2"),
                true,
                40.0,
                140.0,
            ),
            node_cfg(
                "n-out-2",
                GraphNodeKind::Output,
                Some("out-2"),
                true,
                340.0,
                40.0,
            ),
            node_cfg(
                "n-out-9",
                GraphNodeKind::Output,
                Some("out-9"),
                true,
                340.0,
                140.0,
            ),
        ],
        edges: vec![
            edge_cfg("n-in-3", "n-out-2", true),
            edge_cfg("n-in-2", "n-out-2", true),
        ],
        node_groups: Vec::new(),
    });
    cfg.recording = RecordingConfig {
        output_dir: None,
        target: RecordingTarget::Input {
            id: "in-3".to_string(),
        },
    };
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let candidates = eligible_recording_targets(&cfg);
    assert_eq!(candidates.len(), 4);
    assert_eq!(candidates[1].label, "Input: Mic 1");
    assert_eq!(candidates[2].label, "Input: Disabled Mic");
    assert_eq!(candidates[3].label, "Bus: Main");

    // Open Settings panel: Monitor Output, 2 connected inputs (in-3 -> "Input: Mic 1" and
    // OFF in-2 -> "Input: Disabled Mic"), and 1 connected output (out-2 -> "Bus: Main")
    // should be rendered. Unconnected out-9 must be excluded.
    window
        .update(&mut vcx, |this, _window, cx| {
            assert_eq!(this.last_error, None, "bridge startup must succeed");
            this.open_settings_panel();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("rec-target-monitor").is_some());
    assert!(vcx.debug_bounds("rec-target-in-0").is_some());
    assert!(vcx.debug_bounds("rec-target-in-1").is_some());
    assert!(vcx.debug_bounds("rec-target-in-2").is_none());
    assert!(vcx.debug_bounds("rec-target-bus-0").is_some());
    assert!(vcx.debug_bounds("rec-target-bus-1").is_none());

    // Close settings, then delete the graph node for `in-3` via delete_selected_graph_target.
    window
        .update(&mut vcx, |this, _window, cx| {
            this.toggle_settings_panel();
            this.state.graph_selection =
                Some(GraphSelectionTarget::GraphNode("n-in-3".to_string()));
            this.delete_selected_graph_target();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Re-open Settings panel: `in-3` is now disconnected, so draft falls back to MonitorOutput
    // and `rec-target-in-0` is no longer rendered. Saving persists MonitorOutput to config.toml.
    window
        .update(&mut vcx, |this, _window, cx| {
            this.open_settings_panel();
            assert_eq!(
                this.forms().recording_target().clone(),
                RecordingTarget::MonitorOutput
            );
            this.save_recording_settings();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("rec-target-monitor").is_some());
    assert!(vcx.debug_bounds("rec-target-in-0").is_some());
    assert!(vcx.debug_bounds("rec-target-in-1").is_none());
    assert!(vcx.debug_bounds("rec-target-bus-0").is_some());

    let disk = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(disk.recording.target, RecordingTarget::MonitorOutput);

    let _ = fs::remove_dir_all(&dir);
}
