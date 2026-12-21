//! Tests for ADR 0077: Input mono channel L/R stereo routing (`InputChannelMode`).

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    InputChannelMode, InputDevice, MixerSend, NodePosition, OutputDevice, SendTap, VoxidConfig,
};
use voxid::engine::{
    AudioGraph, CompiledAudioGraph, EngineCommand, EngineCommandQueue, RuntimeMode,
};
use voxid::mixer::{InputId, StereoFrame};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn minimal_config_with_mode(mode: InputChannelMode, pan: f32, with_graph: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut inp = InputDevice::new("mic", "Mic");
    inp.channel_mode = mode;
    inp.pan = pan;
    cfg.inputs.push(inp);
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.sends.push(MixerSend {
        input_id: "mic".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    if with_graph {
        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                GraphNodeConfig {
                    id: "in-mic".to_string(),
                    kind: GraphNodeKind::Input,
                    label: Some("Mic".to_string()),
                    device_id: Some("mic".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 0.0, y: 0.0 },
                    params: Default::default(),
                },
                GraphNodeConfig {
                    id: "out-main".to_string(),
                    kind: GraphNodeKind::Output,
                    label: Some("Main".to_string()),
                    device_id: Some("main".to_string()),
                    enabled: true,
                    bypass: false,
                    position: NodePosition { x: 200.0, y: 0.0 },
                    params: Default::default(),
                },
            ],
            edges: vec![GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-mic".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-main".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            }],
            node_groups: Vec::new(),
        });
    }
    cfg
}

#[test]
fn adr0077_i1_a1_config_default_and_roundtrip() {
    let legacy_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 128

[[inputs]]
id = "mic"
name = "Mic"
enabled = true
gain_db = 0.0
pan = 0.0
mute = false
solo = "off"
phase_invert = false
delay_ms = 0.0
bypass = false

[[outputs]]
id = "main"
name = "Main"
enabled = true
gain_db = 0.0
mute = false
"#;

    let parsed = VoxidConfig::from_toml_str(legacy_toml).expect("legacy config should parse");
    assert_eq!(parsed.inputs[0].channel_mode, InputChannelMode::Stereo);

    for (mode, expected_key) in [
        (InputChannelMode::Stereo, "stereo"),
        (InputChannelMode::MonoL, "mono_l"),
        (InputChannelMode::MonoR, "mono_r"),
        (InputChannelMode::MonoSum, "mono_sum"),
    ] {
        let mut cfg = parsed.clone();
        cfg.inputs[0].channel_mode = mode;
        let toml_str = cfg.to_toml_string().expect("serialize");
        if mode == InputChannelMode::Stereo {
            assert!(
                !toml_str.contains("channel_mode"),
                "default Stereo should be skipped during serialization"
            );
        } else {
            assert!(
                toml_str.contains(&format!("channel_mode = \"{expected_key}\"")),
                "expected channel_mode = \"{expected_key}\" in:\n{toml_str}"
            );
        }
        let roundtrip = VoxidConfig::from_toml_str(&toml_str).expect("roundtrip parse");
        assert_eq!(roundtrip.inputs[0].channel_mode, mode);
    }

    let invalid_toml = legacy_toml.replace(
        "bypass = false",
        "bypass = false\nchannel_mode = \"unknown\"",
    );
    assert!(
        VoxidConfig::from_toml_str(&invalid_toml).is_err(),
        "unknown channel_mode must be rejected"
    );
}

#[test]
fn adr0077_i2_a1_a3_route_frame_and_nonfinite_sanitization() {
    assert_eq!(InputChannelMode::Stereo.route_frame([0.6, 0.0]), [0.6, 0.0]);
    assert_eq!(InputChannelMode::MonoL.route_frame([0.6, 0.0]), [0.6, 0.6]);
    assert_eq!(InputChannelMode::MonoR.route_frame([0.6, 0.0]), [0.0, 0.0]);
    assert_eq!(
        InputChannelMode::MonoSum.route_frame([0.6, 0.0]),
        [0.3, 0.3]
    );

    for mode in [
        InputChannelMode::Stereo,
        InputChannelMode::MonoL,
        InputChannelMode::MonoR,
        InputChannelMode::MonoSum,
    ] {
        assert_eq!(mode.route_frame([0.0, 0.0]), [0.0, 0.0]);
        assert_eq!(
            mode.route_frame([f32::INFINITY, f32::NEG_INFINITY]),
            [0.0, 0.0]
        );
    }

    assert_eq!(
        InputChannelMode::MonoL.route_frame([f32::NAN, 0.4]),
        [0.0, 0.0]
    );
    assert_eq!(
        InputChannelMode::MonoR.route_frame([f32::NAN, 0.4]),
        [0.4, 0.4]
    );
    assert_eq!(
        InputChannelMode::MonoSum.route_frame([f32::NAN, 0.4]),
        [0.2, 0.2]
    );

    let max_sum = InputChannelMode::MonoSum.route_frame([f32::MAX, f32::MAX]);
    assert!(max_sum[0].is_finite() && max_sum[1].is_finite());
    assert_eq!(max_sum, [0.0, 0.0]);
}

#[test]
fn adr0077_i2_a1_a3_audio_graph_and_compiled_graph_routing() {
    // 1. Standalone CompiledAudioGraph routing
    for (mode, expected) in [
        (InputChannelMode::Stereo, [0.6, 0.0]),
        (InputChannelMode::MonoL, [0.6, 0.6]),
        (InputChannelMode::MonoR, [0.0, 0.0]),
        (InputChannelMode::MonoSum, [0.3, 0.3]),
    ] {
        let cfg = minimal_config_with_mode(mode, 0.0, true);
        let mut cg = CompiledAudioGraph::compile(&cfg, 64).unwrap();
        let in_buf: Vec<StereoFrame> = vec![[0.6, 0.0]; 64];
        let mut out_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; 64];
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];

        reset_thread_counters();
        set_thread_counting(true);
        let processed = cg.process_block(&inputs, &mut outputs, 64);
        set_thread_counting(false);

        assert_eq!(processed, 64);
        assert_eq!(thread_alloc_count(), 0);
        assert_eq!(thread_dealloc_count(), 0);
        assert!((out_buf[32][0] - expected[0]).abs() < 1e-5);
        assert!((out_buf[32][1] - expected[1]).abs() < 1e-5);
    }

    // 2. AudioGraph both with compiled graph enabled and disabled (legacy path)
    for with_graph in [true, false] {
        let cfg = minimal_config_with_mode(InputChannelMode::Stereo, 0.0, with_graph);
        let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(64);
        let (wf_tx, mut wf_rx) = WaveformRing::new(128);
        let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();

        let frames = 128;
        let in_buf: Vec<StereoFrame> = vec![[0.6, 0.0]; frames];
        let mut out_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; frames];
        let mut mon_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; frames];
        let inputs: [&[StereoFrame]; 1] = [&in_buf];

        // Switch to MonoL live via EngineCommand
        cmd_tx
            .push(EngineCommand::SetInputChannelMode {
                id: InputId(0),
                channel_mode: InputChannelMode::MonoL,
            })
            .unwrap();

        {
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            reset_thread_counters();
            set_thread_counting(true);
            graph.process_block(&inputs, &mut outputs, &mut mon_buf, frames);
            set_thread_counting(false);
        }
        assert_eq!(thread_alloc_count(), 0);
        assert_eq!(thread_dealloc_count(), 0);
        // Linear stereo balance pan at 0.0 is unity (1.0, 1.0)
        assert!(out_buf[64][0] > 0.3 && out_buf[64][1] > 0.3);
        assert!((out_buf[64][0] - out_buf[64][1]).abs() < 1e-5);

        // Drain waveform buckets for MonoL (need enough frames to emit at least 1 bucket; 1024 frames = > 21ms @48kHz)
        let long_in: Vec<StereoFrame> = vec![[0.6, 0.0]; 128];
        for _ in 0..10 {
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            let ins: [&[StereoFrame]; 1] = [&long_in];
            graph.process_block(&ins, &mut outputs, &mut mon_buf, 128);
        }
        let mut buckets = Vec::new();
        wf_rx.drain_into(|b| buckets.push(b));
        assert!(!buckets.is_empty(), "expected waveform buckets");
        let last = buckets.last().unwrap();
        assert!(last.peak_l_linear > 0.2);
        assert!(
            (last.peak_l_linear - last.peak_r_linear).abs() < 1e-4,
            "MonoL waveform L/R peaks should match: L={}, R={}",
            last.peak_l_linear,
            last.peak_r_linear
        );

        // Switch to MonoR -> [0.0, 0.0]
        cmd_tx
            .push(EngineCommand::SetInputChannelMode {
                id: InputId(0),
                channel_mode: InputChannelMode::MonoR,
            })
            .unwrap();
        {
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, &mut mon_buf, frames);
        }
        assert!(out_buf[64][0].abs() < 1e-5 && out_buf[64][1].abs() < 1e-5);

        // Switch to MonoSum -> [0.3, 0.3]
        cmd_tx
            .push(EngineCommand::SetInputChannelMode {
                id: InputId(0),
                channel_mode: InputChannelMode::MonoSum,
            })
            .unwrap();
        {
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, &mut mon_buf, frames);
        }
        assert!(out_buf[64][0] > 0.15 && out_buf[64][1] > 0.15);
        assert!((out_buf[64][0] - out_buf[64][1]).abs() < 1e-5);
    }

    // 3. MonoL + pan = +1.0 (full right) must not be overwritten to silence
    let cfg_pan = minimal_config_with_mode(InputChannelMode::MonoL, 1.0, true);
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(16);
    let (wf_tx, _wf_rx) = WaveformRing::new(32);
    let mut graph_pan = AudioGraph::from_config(&cfg_pan, cmd_rx, wf_tx).unwrap();
    let in_buf: Vec<StereoFrame> = vec![[0.8, 0.0]; 128];
    let mut out_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut mon_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let inputs: [&[StereoFrame]; 1] = [&in_buf];
    let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
    graph_pan.process_block(&inputs, &mut outputs, &mut mon_buf, 128);
    assert!(
        out_buf[64][1] > 0.5,
        "MonoL with pan +1.0 must output signal on right channel, got {:?}",
        out_buf[64]
    );
    assert!(
        out_buf[64][0].abs() < 1e-5,
        "MonoL with pan +1.0 should have near-zero left channel, got {:?}",
        out_buf[64]
    );

    let _ = RuntimeMode::HeadlessDaemon;
}
