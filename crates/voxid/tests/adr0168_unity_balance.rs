//! Tests for ADR 0168 (docs/adr/0168-unity-gain-center-pan-balance-law.md):
//! unity-gain-center linear stereo balance law and end-to-end unity passthrough.

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    HowlingProtectionMode, InputDevice, MixerSend, NodePosition, OutputDevice, SendTap,
    VoxidConfig,
};
use voxid::engine::{AudioGraph, CompiledAudioGraph, EngineCommandQueue};
use voxid::mixer::{
    BusId, BusSendConfig, EngineSettings, InputChannelConfig, InputId, MixerEngine, MixerSnapshot,
    OutputBusConfig, SendTap as MixerSendTap, StereoFrame,
};
use voxid::ui_state::WaveformRing;

const BLOCK_FRAMES: usize = 128;

fn node(id: &str, kind: GraphNodeKind, device_id: Option<&str>, bypass: bool) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: BTreeMap::new(),
    }
}

fn edge(from: &str, to: &str) -> GraphEdgeConfig {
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

fn unity_graph_config(nodes: Vec<GraphNodeConfig>, edges: Vec<GraphEdgeConfig>) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = BLOCK_FRAMES as u32;
    cfg.howling_guard.mode = HowlingProtectionMode::Off;
    let mut input = InputDevice::new("in-1", "System Audio");
    input.gain_db = 0.0;
    input.pan = 0.0;
    cfg.inputs.push(input);
    let mut output = OutputDevice::new("out-1", "Main");
    output.gain_db = 0.0;
    output.monitor = true;
    cfg.outputs.push(output);
    cfg.sends.push(MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes,
        edges,
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[test]
fn adr0168_i5_audio_graph_end_to_end_unity_passthrough() {
    let cfg = unity_graph_config(
        vec![
            node("n-in", GraphNodeKind::Input, Some("in-1"), false),
            node("n-lim", GraphNodeKind::Limiter, None, true),
            node("n-split", GraphNodeKind::Splitter, None, true),
            node("n-out", GraphNodeKind::Output, Some("out-1"), false),
        ],
        vec![
            edge("n-in", "n-lim"),
            edge("n-lim", "n-split"),
            edge("n-split", "n-out"),
        ],
    );

    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(32);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("AudioGraph");

    let input: Vec<StereoFrame> = (0..BLOCK_FRAMES)
        .map(|f| {
            let t = f as f32 / BLOCK_FRAMES as f32;
            let l = (t * 2.0 * std::f32::consts::PI).sin() * 0.8;
            let r = (t * 2.0 * std::f32::consts::PI * 3.0).cos() * 0.6 - 0.15;
            [l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0)]
        })
        .collect();
    let mut out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut monitor = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];

    // Let smoothing parameters settle into steady state.
    for _ in 0..20 {
        graph.process_block(&[&input], &mut [&mut out], &mut monitor, BLOCK_FRAMES);
    }

    for f in 0..BLOCK_FRAMES {
        for c in 0..2 {
            assert!(
                (out[f][c] - input[f][c]).abs() <= 1e-6,
                "frame {f} ch {c}: expected {}, got {}",
                input[f][c],
                out[f][c]
            );
        }
    }
}

#[test]
fn adr0168_a1_zero_db_center_pan_is_unity_passthrough() {
    let signal: StereoFrame = [0.4, -0.7];
    let input = vec![signal; BLOCK_FRAMES];

    // 1. MixerEngine
    let mut snapshot = MixerSnapshot::new("unity");
    snapshot.buses.push(OutputBusConfig::new(BusId(0), "bus-0"));
    let mut ch = InputChannelConfig::new(InputId(0), "in-0");
    ch.gain_db = 0.0;
    ch.pan = 0.0;
    ch.sends.insert(
        BusId(0),
        BusSendConfig {
            bus_id: BusId(0),
            level_db: 0.0,
            tap: MixerSendTap::PostFader,
        },
    );
    snapshot.inputs.push(ch);

    let mut mixer = MixerEngine::new(EngineSettings::default()).expect("MixerEngine");
    mixer.apply_snapshot(&snapshot).expect("apply_snapshot");
    mixer.process(&[&input], BLOCK_FRAMES);
    let mixer_out = mixer.bus_output(BusId(0)).expect("bus 0");
    for (f, frame) in mixer_out.iter().enumerate() {
        assert!(
            (frame[0] - signal[0]).abs() <= 1e-6 && (frame[1] - signal[1]).abs() <= 1e-6,
            "MixerEngine frame {f}: expected {signal:?}, got {frame:?}"
        );
    }

    // 2. AudioGraph with GainPan node at gain_db = 0.0, pan = 0.0
    let mut gain_pan = node("n-gp", GraphNodeKind::GainPan, None, false);
    gain_pan
        .params
        .insert("gain_db".to_string(), toml::Value::Float(0.0));
    gain_pan
        .params
        .insert("pan".to_string(), toml::Value::Float(0.0));
    let cfg = unity_graph_config(
        vec![
            node("n-in", GraphNodeKind::Input, Some("in-1"), false),
            gain_pan,
            node("n-out", GraphNodeKind::Output, Some("out-1"), false),
        ],
        vec![edge("n-in", "n-gp"), edge("n-gp", "n-out")],
    );

    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(32);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("AudioGraph");
    let mut graph_out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut graph_mon = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    for _ in 0..20 {
        graph.process_block(
            &[&input],
            &mut [&mut graph_out],
            &mut graph_mon,
            BLOCK_FRAMES,
        );
    }
    for (f, frame) in graph_out.iter().enumerate() {
        assert!(
            (frame[0] - signal[0]).abs() <= 1e-6 && (frame[1] - signal[1]).abs() <= 1e-6,
            "AudioGraph frame {f}: expected {signal:?}, got {frame:?}"
        );
    }

    // 3. CompiledAudioGraph with GainPan node at gain_db = 0.0, pan = 0.0
    let mut compiled = CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES).expect("CompiledAudioGraph");
    let mut compiled_out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    for _ in 0..20 {
        compiled.process_block(&[&input], &mut [&mut compiled_out], BLOCK_FRAMES);
    }
    for (f, frame) in compiled_out.iter().enumerate() {
        assert!(
            (frame[0] - signal[0]).abs() <= 1e-6 && (frame[1] - signal[1]).abs() <= 1e-6,
            "CompiledAudioGraph frame {f}: expected {signal:?}, got {frame:?}"
        );
    }
}
