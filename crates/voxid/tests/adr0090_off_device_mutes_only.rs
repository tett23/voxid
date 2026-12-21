//! Tests for ADR 0090: OFF (`enabled = false`) devices mute only and are not removed from Recording Target.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
#[cfg(feature = "fs")]
use std::path::PathBuf;
#[cfg(feature = "fs")]
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, RecordingTarget, VoxidConfig,
};
#[cfg(feature = "fs")]
use voxid::config::{
    RecordingConfig, eligible_recording_targets, is_recording_target_active,
    resolve_effective_recording_target,
};
#[cfg(feature = "fs")]
use voxid::edit::remove_graph_node;
use voxid::edit::{DeviceKind, set_enabled, set_graph_node_enabled};
#[cfg(feature = "fs")]
use voxid::engine::EngineError;
use voxid::engine::{AudioEngineRuntime, EngineCommand, RuntimeMode};
#[cfg(feature = "fs")]
use voxid::file_source::{AudioFileDecoder, WavFileDecoder};
use voxid::mixer::StereoFrame;

#[cfg(feature = "fs")]
static COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "fs")]
fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0090-{label}-{}-{n}", std::process::id()));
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

fn connected_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in-1", GraphNodeKind::Input, Some("in-1"), true, 0.0, 0.0),
            node_cfg(
                "n-out-1",
                GraphNodeKind::Output,
                Some("out-1"),
                true,
                240.0,
                0.0,
            ),
        ],
        edges: vec![edge_cfg("n-in-1", "n-out-1", true)],
        node_groups: Vec::new(),
    });
    cfg.recording.target = RecordingTarget::Input {
        id: "in-1".to_string(),
    };
    cfg
}

#[test]
fn adr0090_i1_off_device_retains_config_id_maps_and_mutes_dsp_only() {
    let base = connected_config();
    let cfg = set_enabled(&base, Some(DeviceKind::Input), "in-1", false).unwrap();
    let cfg = set_enabled(&cfg, Some(DeviceKind::Output), "out-1", false).unwrap();
    let cfg = set_graph_node_enabled(&cfg, "n-in-1", false).unwrap();

    // Config definitions and recording target are preserved
    assert_eq!(cfg.inputs.len(), 1);
    assert_eq!(cfg.inputs[0].id, "in-1");
    assert!(!cfg.inputs[0].enabled);
    assert_eq!(cfg.outputs.len(), 1);
    assert_eq!(cfg.outputs[0].id, "out-1");
    assert!(!cfg.outputs[0].enabled);
    assert_eq!(
        cfg.recording.target,
        RecordingTarget::Input {
            id: "in-1".to_string()
        }
    );

    // Runtime retains input_id, bus_id, and DSP slots; outputs silence while OFF
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let in_id = rt.input_id("in-1").expect("input_id must be retained");
    let bus_id = rt.bus_id("out-1").expect("bus_id must be retained");

    let in_buf: Vec<StereoFrame> = (0..128).map(|_| [0.4, -0.4]).collect();
    let mut out_buf = vec![[1.0f32; 2]; 128];
    let mut mon_buf = vec![[1.0f32; 2]; 128];
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }
    assert!(
        out_buf
            .iter()
            .all(|f| f[0].abs() < 1e-6 && f[1].abs() < 1e-6)
    );
    assert!(
        mon_buf
            .iter()
            .all(|f| f[0].abs() < 1e-6 && f[1].abs() < 1e-6)
    );

    // Re-enabling restores real audio output
    rt.send_command(EngineCommand::SetInputEnabled {
        id: in_id,
        enabled: true,
    })
    .unwrap();
    rt.send_command(EngineCommand::SetBusMute {
        id: bus_id,
        muted: false,
    })
    .unwrap();
    rt.send_command(EngineCommand::SetBusGainDb {
        id: bus_id,
        gain_db: 0.0,
    })
    .unwrap();
    rt.send_command(EngineCommand::SetGraphNodeEnabled {
        node_index: 0,
        enabled: true,
    })
    .unwrap();

    for _ in 0..4 {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }
    assert!(out_buf.iter().any(|f| f[0].abs() > 0.1));
}

#[cfg(feature = "fs")]
#[test]
fn adr0090_i2_i3_a1_a2_off_input_and_node_stay_selectable_and_recordable() {
    let dir = temp_dir("rec");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("takes");

    // 1) Input device OFF + graph node OFF: still selectable with normal label, no fallback
    let mut cfg = connected_config();
    cfg.inputs[0].enabled = false;
    cfg.outputs[0].enabled = false;
    cfg.graph.as_mut().unwrap().nodes[0].enabled = false;
    cfg.recording = RecordingConfig {
        output_dir: Some(rec_dir.display().to_string()),
        target: RecordingTarget::Input {
            id: "in-1".to_string(),
        },
    };

    let targets = eligible_recording_targets(&cfg);
    assert_eq!(targets.len(), 3);
    assert_eq!(targets[1].label, "Input: Mic 1");
    assert_eq!(targets[2].label, "Bus: Main");
    assert!(is_recording_target_active(&cfg, &cfg.recording.target));
    assert_eq!(
        resolve_effective_recording_target(&cfg),
        (
            RecordingTarget::Input {
                id: "in-1".to_string()
            },
            false
        )
    );

    // 2) Start recording while OFF -> records silence, then ON -> records real audio
    let mut cfg_dev_off = connected_config();
    cfg_dev_off.inputs[0].enabled = false;
    cfg_dev_off.recording = RecordingConfig {
        output_dir: Some(rec_dir.display().to_string()),
        target: RecordingTarget::Input {
            id: "in-1".to_string(),
        },
    };
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg_dev_off, RuntimeMode::HeadlessDaemon).unwrap();
    let in_id = rt.input_id("in-1").unwrap();
    let wav_path = PathBuf::from(rt.start_recording(&cfg_path, None).unwrap());

    let in_buf: Vec<StereoFrame> = (0..128).map(|_| [0.5, -0.5]).collect();
    let mut out_buf = vec![[0.0f32; 2]; 128];
    let mut mon_buf = vec![[0.0f32; 2]; 128];

    // Block 1 while OFF -> silence
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }

    // Turn ON mid-recording
    rt.send_command(EngineCommand::SetInputEnabled {
        id: in_id,
        enabled: true,
    })
    .unwrap();

    // Block 2..5 while ON -> ramp completes and records real audio
    for _ in 0..4 {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }

    let summary = rt.stop_recording().unwrap();
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }
    assert_eq!(summary.frames_written, 640);

    let decoded = WavFileDecoder.decode_stereo_48khz(&wav_path).unwrap();
    assert_eq!(decoded.frames.len(), 640);
    assert!(
        decoded.frames[..128]
            .iter()
            .all(|f| f[0].abs() < 1e-6 && f[1].abs() < 1e-6)
    );
    assert!(decoded.frames[128..].iter().any(|f| f[0].abs() > 0.1));

    // 3) OFF OutputBus is also selectable and recordable
    let mut cfg_bus_off = connected_config();
    cfg_bus_off.outputs[0].enabled = false;
    cfg_bus_off.recording = RecordingConfig {
        output_dir: Some(rec_dir.display().to_string()),
        target: RecordingTarget::OutputBus {
            id: "out-1".to_string(),
        },
    };
    assert!(is_recording_target_active(
        &cfg_bus_off,
        &cfg_bus_off.recording.target
    ));
    let mut rt_bus =
        AudioEngineRuntime::new_in_process(cfg_bus_off, RuntimeMode::HeadlessDaemon).unwrap();
    let bus_id = rt_bus.bus_id("out-1").unwrap();
    let bus_wav = PathBuf::from(rt_bus.start_recording(&cfg_path, None).unwrap());
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt_bus.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }
    rt_bus
        .send_command(EngineCommand::SetBusMute {
            id: bus_id,
            muted: false,
        })
        .unwrap();
    rt_bus
        .send_command(EngineCommand::SetBusGainDb {
            id: bus_id,
            gain_db: 0.0,
        })
        .unwrap();
    for _ in 0..4 {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt_bus.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }
    let bus_summary = rt_bus.stop_recording().unwrap();
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt_bus.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    }
    assert_eq!(bus_summary.frames_written, 640);
    let bus_decoded = WavFileDecoder.decode_stereo_48khz(&bus_wav).unwrap();
    assert!(
        bus_decoded.frames[..128]
            .iter()
            .all(|f| f[0].abs() < 1e-6 && f[1].abs() < 1e-6)
    );
    assert!(bus_decoded.frames[128..].iter().any(|f| f[0].abs() > 0.1));

    // 4) Disconnected (edge.enabled = false or node removed) IS excluded and rejected
    let mut cfg_edge_off = connected_config();
    cfg_edge_off.graph.as_mut().unwrap().edges[0].enabled = false;
    cfg_edge_off.recording.target = RecordingTarget::Input {
        id: "in-1".to_string(),
    };
    assert!(!is_recording_target_active(
        &cfg_edge_off,
        &cfg_edge_off.recording.target
    ));
    assert_eq!(
        resolve_effective_recording_target(&cfg_edge_off),
        (RecordingTarget::MonitorOutput, true)
    );
    let mut rt_edge_off =
        AudioEngineRuntime::new_in_process(cfg_edge_off, RuntimeMode::HeadlessDaemon).unwrap();
    assert!(matches!(
        rt_edge_off.start_recording(&cfg_path, None),
        Err(EngineError::InvalidConfig(_))
    ));

    let cfg_node_removed = remove_graph_node(&connected_config(), "n-in-1").unwrap();
    assert!(!is_recording_target_active(
        &cfg_node_removed,
        &RecordingTarget::Input {
            id: "in-1".to_string()
        }
    ));
}
