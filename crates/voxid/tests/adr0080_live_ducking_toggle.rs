use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, DuckingTarget, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    InputDevice, MixerSend, NodePosition, OutputDevice, SendTap, SidechainDuckingConfig,
    VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, CompiledAudioGraph, EngineCommand, EngineCommandQueue,
    MAX_DUCKING_RULES, RuntimeMode,
};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn base_ducking_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    // Only bgm sends to stream so we can measure pure bgm attenuation.
    cfg.sends.push(MixerSend {
        input_id: "bgm".to_string(),
        output_id: "stream".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    for i in 0..MAX_DUCKING_RULES {
        cfg.ducking.push(SidechainDuckingConfig {
            id: format!("rule-{i:02}"),
            enabled: true,
            trigger_source_id: "mic".to_string(),
            target_id: DuckingTarget::Input("bgm".to_string()),
            threshold_db: -30.0,
            range_db: -18.0,
            ratio: 8.0,
            attack_ms: 2.0,
            hold_ms: 50.0,
            release_ms: 50.0,
        });
    }
    cfg.normalized()
}

fn with_node_graph(mut cfg: VoxidConfig) -> VoxidConfig {
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-bgm".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("bgm".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-mic".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("mic".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 180.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("stream".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 240.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-bgm".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn avg_abs_l(buf: &[[f32; 2]]) -> f32 {
    buf.iter().map(|f| f[0].abs()).sum::<f32>() / buf.len() as f32
}

#[test]
fn adr0080_i2_i3_a2_zero_alloc_live_ducking_toggle_in_graph_and_compiled() {
    let legacy_cfg = base_ducking_config();
    let graph_cfg = with_node_graph(legacy_cfg.clone());

    let runtime =
        AudioEngineRuntime::new_in_process(legacy_cfg.clone(), RuntimeMode::EmbeddedInGui)
            .expect("runtime");
    assert_eq!(runtime.ducking_rule_index("rule-00"), Some(0));
    assert_eq!(
        runtime.ducking_rule_index(&format!("rule-{:02}", MAX_DUCKING_RULES - 1)),
        Some(MAX_DUCKING_RULES - 1)
    );
    assert_eq!(runtime.ducking_rule_index("missing-rule"), None);

    let bgm_level = 0.5_f32;
    let bgm_tone = vec![[bgm_level, bgm_level]; 128];
    let mic_loud = vec![[0.8_f32, 0.8_f32]; 128];
    let mut out_buf = vec![[0.0_f32, 0.0_f32]; 128];
    let mut mon_buf = vec![[0.0_f32, 0.0_f32]; 128];

    // 1. CompiledAudioGraph (node graph path)
    let mut compiled = CompiledAudioGraph::compile(&graph_cfg, 128).expect("compile");
    for _ in 0..8 {
        compiled.process_block(&[&bgm_tone, &mic_loud], &mut [&mut out_buf], 128);
    }
    let compiled_ducked = avg_abs_l(&out_buf);
    assert!(
        compiled_ducked < bgm_level * 0.5,
        "expected compiled graph ducking attenuation, got {compiled_ducked}"
    );

    reset_thread_counters();
    set_thread_counting(true);
    for idx in 0..MAX_DUCKING_RULES {
        compiled.set_ducking_rule_enabled(idx, false);
    }
    compiled.set_ducking_rule_enabled(MAX_DUCKING_RULES, false);
    for _ in 0..5 {
        compiled.process_block(&[&bgm_tone, &mic_loud], &mut [&mut out_buf], 128);
    }
    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "CompiledAudioGraph allocated on disable"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "CompiledAudioGraph deallocated on disable"
    );

    let rule0 = compiled.ducking_rules()[0];
    assert!(!rule0.enabled);
    assert_eq!(rule0.envelope, 0.0);
    assert_eq!(rule0.hold_remaining, 0);
    assert_eq!(rule0.current_gain, 1.0);
    let rule_last = compiled.ducking_rules()[MAX_DUCKING_RULES - 1];
    assert!(!rule_last.enabled);
    assert_eq!(rule_last.current_gain, 1.0);

    let compiled_unity = avg_abs_l(&out_buf);
    assert!(
        (compiled_unity - bgm_level).abs() < 1e-4,
        "expected unity gain {bgm_level} when disabled, got {compiled_unity}"
    );

    reset_thread_counters();
    set_thread_counting(true);
    compiled.set_ducking_rule_enabled(0, true);
    for _ in 0..8 {
        compiled.process_block(&[&bgm_tone, &mic_loud], &mut [&mut out_buf], 128);
    }
    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "CompiledAudioGraph allocated on re-enable"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "CompiledAudioGraph deallocated on re-enable"
    );
    let compiled_reducked = avg_abs_l(&out_buf);
    assert!(
        compiled_reducked < bgm_level * 0.5,
        "expected ducking to resume on re-enable, got {compiled_reducked}"
    );

    // 2. AudioGraph (legacy mixer path + command drain)
    let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(256);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    let mut graph = AudioGraph::from_config(&legacy_cfg, cmd_rx, wf_tx).expect("graph");

    for _ in 0..8 {
        graph.process_block(
            &[&bgm_tone, &mic_loud],
            &mut [&mut out_buf],
            &mut mon_buf,
            128,
        );
    }
    let graph_ducked = avg_abs_l(&out_buf);
    let expected_graph_unity = bgm_level * std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        graph_ducked < expected_graph_unity * 0.5,
        "expected AudioGraph ducking attenuation, got {graph_ducked}"
    );

    for idx in 0..MAX_DUCKING_RULES {
        cmd_tx
            .push(EngineCommand::SetDuckingRuleEnabled {
                index: idx,
                enabled: false,
            })
            .expect("push disable");
    }
    cmd_tx
        .push(EngineCommand::SetDuckingRuleEnabled {
            index: MAX_DUCKING_RULES,
            enabled: false,
        })
        .expect("push oob");

    reset_thread_counters();
    set_thread_counting(true);
    for _ in 0..5 {
        graph.process_block(
            &[&bgm_tone, &mic_loud],
            &mut [&mut out_buf],
            &mut mon_buf,
            128,
        );
    }
    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0, "AudioGraph allocated on disable");
    assert_eq!(
        thread_dealloc_count(),
        0,
        "AudioGraph deallocated on disable"
    );

    let g_rule0 = graph.ducking_rules()[0];
    assert!(!g_rule0.enabled);
    assert_eq!(g_rule0.envelope, 0.0);
    assert_eq!(g_rule0.hold_remaining, 0);
    assert_eq!(g_rule0.current_gain, 1.0);
    let g_rule_last = graph.ducking_rules()[MAX_DUCKING_RULES - 1];
    assert!(!g_rule_last.enabled);
    assert_eq!(g_rule_last.current_gain, 1.0);

    let graph_unity = avg_abs_l(&out_buf);
    assert!(
        (graph_unity - expected_graph_unity).abs() < 1e-4,
        "expected AudioGraph unity gain {expected_graph_unity}, got {graph_unity}"
    );

    cmd_tx
        .push(EngineCommand::SetDuckingRuleEnabled {
            index: 0,
            enabled: true,
        })
        .expect("push re-enable");
    reset_thread_counters();
    set_thread_counting(true);
    for _ in 0..8 {
        graph.process_block(
            &[&bgm_tone, &mic_loud],
            &mut [&mut out_buf],
            &mut mon_buf,
            128,
        );
    }
    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0, "AudioGraph allocated on re-enable");
    assert_eq!(
        thread_dealloc_count(),
        0,
        "AudioGraph deallocated on re-enable"
    );
    let graph_reducked = avg_abs_l(&out_buf);
    assert!(
        graph_reducked < expected_graph_unity * 0.5,
        "expected AudioGraph ducking to resume on re-enable, got {graph_reducked}"
    );
}
