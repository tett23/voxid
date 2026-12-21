//! Tests for ADR 0074: Recording Target Filter, Display Names, and Inactive Target Fallback.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, RecordingConfig, RecordingTarget, VoxidConfig,
    eligible_recording_targets, is_recording_target_active, resolve_effective_recording_target,
};
use voxid::edit::{DeviceKind, remove_device, remove_graph_node};
use voxid::engine::{AudioEngineRuntime, EngineError, RuntimeMode};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0074-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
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

#[test]
fn adr0090_i2_eligible_targets_keep_off_and_filter_unconnected() {
    // 1) Empty config -> MonitorOutput only
    let empty = VoxidConfig::default();
    let targets = eligible_recording_targets(&empty);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].target, RecordingTarget::MonitorOutput);
    assert_eq!(targets[0].label, "Monitor Output");

    // 2) Only disabled (OFF) inputs and outputs with graph == None -> all retained
    let mut all_disabled = VoxidConfig::default();
    let mut in_dis = InputDevice::new("in-1", "Mic 1");
    in_dis.enabled = false;
    let mut out_dis = OutputDevice::new("out-1", "Main");
    out_dis.enabled = false;
    all_disabled.inputs.push(in_dis);
    all_disabled.outputs.push(out_dis);
    let targets = eligible_recording_targets(&all_disabled);
    assert_eq!(
        targets.iter().map(|c| c.target.clone()).collect::<Vec<_>>(),
        vec![
            RecordingTarget::MonitorOutput,
            RecordingTarget::Input {
                id: "in-1".to_string()
            },
            RecordingTarget::OutputBus {
                id: "out-1".to_string()
            },
        ]
    );

    // 3) config.graph == None -> both enabled and OFF devices are eligible
    let mut legacy = VoxidConfig::default();
    legacy.inputs.push(InputDevice::new("in-1", "Mic 1"));
    let mut in2 = InputDevice::new("in-2", "Disabled Mic");
    in2.enabled = false;
    legacy.inputs.push(in2);
    legacy.outputs.push(OutputDevice::new("out-1", "Main"));
    legacy.graph = None;
    let targets = eligible_recording_targets(&legacy);
    assert_eq!(
        targets.iter().map(|c| c.target.clone()).collect::<Vec<_>>(),
        vec![
            RecordingTarget::MonitorOutput,
            RecordingTarget::Input {
                id: "in-1".to_string()
            },
            RecordingTarget::Input {
                id: "in-2".to_string()
            },
            RecordingTarget::OutputBus {
                id: "out-1".to_string()
            },
        ]
    );

    // 4) config.graph == Some -> keep OFF devices/nodes with enabled edges, filter unconnected/removed
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-active", "Active Mic"));
    cfg.inputs
        .push(InputDevice::new("in-node-disabled", "Node Disabled"));
    cfg.inputs
        .push(InputDevice::new("in-edge-disabled", "Edge Disabled"));
    cfg.inputs
        .push(InputDevice::new("in-unconnected", "Unconnected"));
    let mut in_dev_disabled = InputDevice::new("in-dev-disabled", "Dev Disabled");
    in_dev_disabled.enabled = false;
    cfg.inputs.push(in_dev_disabled);

    cfg.outputs
        .push(OutputDevice::new("out-active", "Active Bus"));
    cfg.outputs
        .push(OutputDevice::new("out-removed", "Removed Node Bus"));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in-active",
                GraphNodeKind::Input,
                Some("in-active"),
                true,
                0.0,
                0.0,
            ),
            node_cfg(
                "n-in-disabled",
                GraphNodeKind::Input,
                Some("in-node-disabled"),
                false,
                0.0,
                80.0,
            ),
            node_cfg(
                "n-in-edge-dis",
                GraphNodeKind::Input,
                Some("in-edge-disabled"),
                true,
                0.0,
                160.0,
            ),
            node_cfg(
                "n-in-unconn",
                GraphNodeKind::Input,
                Some("in-unconnected"),
                true,
                0.0,
                240.0,
            ),
            node_cfg(
                "n-in-dev-dis",
                GraphNodeKind::Input,
                Some("in-dev-disabled"),
                true,
                0.0,
                320.0,
            ),
            node_cfg(
                "n-out-active",
                GraphNodeKind::Output,
                Some("out-active"),
                true,
                300.0,
                0.0,
            ),
            node_cfg(
                "n-out-removed",
                GraphNodeKind::Output,
                Some("out-removed"),
                true,
                300.0,
                100.0,
            ),
        ],
        edges: vec![
            edge_cfg("n-in-active", "n-out-active", true),
            edge_cfg("n-in-disabled", "n-out-active", true),
            edge_cfg("n-in-edge-dis", "n-out-active", false),
            edge_cfg("n-in-dev-dis", "n-out-active", true),
            edge_cfg("n-in-active", "n-out-removed", true),
        ],
        node_groups: Vec::new(),
    });

    // Remove n-out-removed via edit::remove_graph_node (device remains in cfg.outputs)
    let cfg = remove_graph_node(&cfg, "n-out-removed").unwrap();

    let targets = eligible_recording_targets(&cfg);
    assert_eq!(
        targets.iter().map(|c| c.target.clone()).collect::<Vec<_>>(),
        vec![
            RecordingTarget::MonitorOutput,
            RecordingTarget::Input {
                id: "in-active".to_string()
            },
            RecordingTarget::Input {
                id: "in-dev-disabled".to_string()
            },
            RecordingTarget::Input {
                id: "in-node-disabled".to_string()
            },
            RecordingTarget::OutputBus {
                id: "out-active".to_string()
            },
        ]
    );
}

#[test]
fn adr0074_i2_adr0090_i2_target_labels_use_display_names_and_disambiguate_duplicates() {
    let mut cfg = VoxidConfig {
        graph: None,
        ..Default::default()
    };

    // Unique names hide internal IDs
    cfg.inputs.push(InputDevice::new("in-3", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-2", "Main"));

    // Whitespace-only name falls back to internal ID
    cfg.inputs.push(InputDevice::new("in-9", "   "));

    // Duplicate active input names get ({id}) suffix
    cfg.inputs.push(InputDevice::new("in-1", "Mic"));
    cfg.inputs.push(InputDevice::new("in-4", "  Mic  "));

    // OFF input with same name as an ON input is ALSO selectable and triggers ({id}) suffix
    let mut dis_dup = InputDevice::new("in-5", "Solo Mic");
    dis_dup.enabled = false;
    cfg.inputs.push(dis_dup);
    cfg.inputs.push(InputDevice::new("in-6", "Solo Mic"));

    // Duplicate active output names get ({id}) suffix
    cfg.outputs.push(OutputDevice::new("out-7", "Stream"));
    cfg.outputs.push(OutputDevice::new("out-8", "Stream"));

    let targets = eligible_recording_targets(&cfg);
    let labels: Vec<String> = targets.into_iter().map(|c| c.label).collect();
    assert_eq!(
        labels,
        vec![
            "Monitor Output",
            "Input: Mic 1",
            "Input: in-9",
            "Input: Mic (in-1)",
            "Input: Mic (in-4)",
            "Input: Solo Mic (in-5)",
            "Input: Solo Mic (in-6)",
            "Bus: Main",
            "Bus: Stream (out-7)",
            "Bus: Stream (out-8)",
        ]
    );

    // Unconnected device with the same name as a connected device does NOT trigger ({id}) suffix
    let mut graph_cfg = VoxidConfig::default();
    graph_cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    graph_cfg
        .inputs
        .push(InputDevice::new("in-unconn", "Mic 1"));
    graph_cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    graph_cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in-1", GraphNodeKind::Input, Some("in-1"), true, 0.0, 0.0),
            node_cfg(
                "n-in-unconn",
                GraphNodeKind::Input,
                Some("in-unconn"),
                true,
                0.0,
                80.0,
            ),
            node_cfg(
                "n-out-1",
                GraphNodeKind::Output,
                Some("out-1"),
                true,
                200.0,
                0.0,
            ),
        ],
        edges: vec![edge_cfg("n-in-1", "n-out-1", true)],
        node_groups: Vec::new(),
    });
    let graph_labels: Vec<String> = eligible_recording_targets(&graph_cfg)
        .into_iter()
        .map(|c| c.label)
        .collect();
    assert_eq!(
        graph_labels,
        vec!["Monitor Output", "Input: Mic 1", "Bus: Main"]
    );
}

#[test]
fn adr0074_i3_adr0090_i3_unconnected_fallback_and_off_target_retained() {
    // 1) edit::remove_device resets recording.target to MonitorOutput when removed
    let mut cfg = VoxidConfig {
        graph: None,
        ..Default::default()
    };
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg.recording.target = RecordingTarget::Input {
        id: "in-1".to_string(),
    };
    let after_in_rm = remove_device(&cfg, Some(DeviceKind::Input), "in-1").unwrap();
    assert_eq!(after_in_rm.recording.target, RecordingTarget::MonitorOutput);

    let mut cfg2 = cfg.clone();
    cfg2.recording.target = RecordingTarget::OutputBus {
        id: "out-1".to_string(),
    };
    let after_out_rm = remove_device(&cfg2, Some(DeviceKind::Output), "out-1").unwrap();
    assert_eq!(
        after_out_rm.recording.target,
        RecordingTarget::MonitorOutput
    );

    // 2) resolve_effective_recording_target falls back when inactive
    let mut cfg_active = VoxidConfig {
        graph: None,
        ..Default::default()
    };
    cfg_active.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg_active.recording.target = RecordingTarget::Input {
        id: "in-1".to_string(),
    };
    assert_eq!(
        resolve_effective_recording_target(&cfg_active),
        (
            RecordingTarget::Input {
                id: "in-1".to_string()
            },
            false
        )
    );

    // Disabled (OFF) input -> retained (not fallen back)
    let mut cfg_disabled = cfg_active.clone();
    cfg_disabled.inputs[0].enabled = false;
    assert!(is_recording_target_active(
        &cfg_disabled,
        &RecordingTarget::Input {
            id: "in-1".to_string()
        }
    ));
    assert_eq!(
        resolve_effective_recording_target(&cfg_disabled),
        (
            RecordingTarget::Input {
                id: "in-1".to_string()
            },
            false
        )
    );

    // Graph-disconnected input -> fallback
    let mut cfg_unconn = VoxidConfig::default();
    cfg_unconn.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg_unconn.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg_unconn.graph = Some(AudioGraphConfig {
        nodes: vec![node_cfg(
            "n-out",
            GraphNodeKind::Output,
            Some("out-1"),
            true,
            100.0,
            0.0,
        )],
        edges: Vec::new(),
        node_groups: Vec::new(),
    });
    cfg_unconn.recording.target = RecordingTarget::Input {
        id: "in-1".to_string(),
    };
    assert_eq!(
        resolve_effective_recording_target(&cfg_unconn),
        (RecordingTarget::MonitorOutput, true)
    );

    // 3) AudioEngineRuntime::resolve_recording_tap and start_recording retain OFF targets,
    //    and reject unconnected targets
    let dir = temp_dir("runtime-reject");
    let cfg_path = dir.join("config.toml");

    // Disabled (OFF) device -> succeeds
    cfg_disabled.recording = RecordingConfig {
        output_dir: Some(dir.join("rec").display().to_string()),
        target: RecordingTarget::Input {
            id: "in-1".to_string(),
        },
    };
    let mut rt_disabled =
        AudioEngineRuntime::new_in_process(cfg_disabled, RuntimeMode::HeadlessDaemon).unwrap();
    let tap_ok = rt_disabled.resolve_recording_tap(&RecordingTarget::Input {
        id: "in-1".to_string(),
    });
    assert!(tap_ok.is_ok());

    #[cfg(feature = "fs")]
    {
        let start_ok = rt_disabled.start_recording(&cfg_path, None);
        assert!(start_ok.is_ok());
        let _ = rt_disabled.stop_recording();
    }
    #[cfg(not(feature = "fs"))]
    let _ = (&cfg_path, &mut rt_disabled);

    // Graph-unconnected device
    cfg_unconn.recording = RecordingConfig {
        output_dir: Some(dir.join("rec").display().to_string()),
        target: RecordingTarget::Input {
            id: "in-1".to_string(),
        },
    };
    let mut rt_unconn =
        AudioEngineRuntime::new_in_process(cfg_unconn, RuntimeMode::HeadlessDaemon).unwrap();
    assert!(matches!(
        rt_unconn.resolve_recording_tap(&RecordingTarget::Input {
            id: "in-1".to_string()
        }),
        Err(EngineError::InvalidConfig(_))
    ));
    #[cfg(feature = "fs")]
    assert!(matches!(
        rt_unconn.start_recording(
            &cfg_path,
            Some(RecordingTarget::OutputBus {
                id: "out-1".to_string()
            })
        ),
        Err(EngineError::InvalidConfig(_))
    ));
    #[cfg(not(feature = "fs"))]
    let _ = &mut rt_unconn;
}
