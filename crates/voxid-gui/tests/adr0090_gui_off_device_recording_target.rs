//! GUI integration tests for ADR 0090: OFF (`enabled = false`) devices mute only
//! and remain selectable, persistent, and recordable in Settings - Audio Recording.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::VisualTestContext;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, RecordingConfig, RecordingTarget, VoxidConfig,
};
use voxid::fs::{load_config, save_config};
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0090-gui-{label}-{}-{n}",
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
async fn adr0090_i1_i2_i3_a1_a2_gui_off_device_remains_in_settings_and_persists(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("off-retains");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("takes");

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in-1",
                GraphNodeKind::Input,
                Some("in-1"),
                true,
                40.0,
                40.0,
            ),
            node_cfg(
                "n-out-1",
                GraphNodeKind::Output,
                Some("out-1"),
                true,
                340.0,
                40.0,
            ),
        ],
        edges: vec![edge_cfg("n-in-1", "n-out-1", true)],
        node_groups: Vec::new(),
    });
    cfg.recording = RecordingConfig {
        output_dir: Some(rec_dir.display().to_string()),
        target: RecordingTarget::MonitorOutput,
    };
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.add_window(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1) Mute (OFF) the input device via apply_channel_enabled -> sidebar row remains in state
    window
        .update(&mut vcx, |this, _window, cx| {
            assert_eq!(this.last_error, None);
            let cid = this.state.channels[0].id;
            this.apply_channel_enabled(cid, false);
            assert!(!this.state.channels[0].enabled);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    window
        .update(&mut vcx, |this, _window, _cx| {
            assert_eq!(this.state.channels.len(), 2);
            assert!(!this.state.channels[0].enabled);
        })
        .unwrap();

    // 2) Open Settings panel -> OFF input is present, selectable, and persisted to config.toml
    window
        .update(&mut vcx, |this, _window, cx| {
            this.open_settings_panel();
            this.forms_mut_for_test()
                .choose_recording_target(RecordingTarget::Input {
                    id: "in-1".to_string(),
                });
            this.save_recording_settings();
            this.finish_loading_audio_for_test();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("rec-target-monitor").is_some());
    assert!(vcx.debug_bounds("rec-target-in-0").is_some());
    assert!(vcx.debug_bounds("rec-target-bus-0").is_some());

    let disk = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(
        disk.recording.target,
        RecordingTarget::Input {
            id: "in-1".to_string()
        }
    );
    assert!(!disk.inputs[0].enabled);

    // 3) Re-open Settings panel and save again -> does NOT fall back to MonitorOutput
    window
        .update(&mut vcx, |this, _window, cx| {
            this.toggle_settings_panel(); // close
            this.open_settings_panel(); // re-open
            assert_eq!(
                this.forms().recording_target().clone(),
                RecordingTarget::Input {
                    id: "in-1".to_string()
                }
            );
            this.save_recording_settings();
            this.finish_loading_audio_for_test();
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let disk_after = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(
        disk_after.recording.target,
        RecordingTarget::Input {
            id: "in-1".to_string()
        }
    );

    // 4) Start and stop recording while target input is OFF -> succeeds without error
    window
        .update(&mut vcx, |this, _window, cx| {
            this.toggle_recording();
            assert_eq!(this.last_error, None);
            assert!(this.state.audio_status.recording_active);
            this.toggle_recording();
            assert_eq!(this.last_error, None);
            assert!(!this.state.audio_status.recording_active);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    let _ = fs::remove_dir_all(&dir);
}
