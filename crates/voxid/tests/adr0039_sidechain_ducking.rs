use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, DuckingTarget, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    InputDevice, MixerSend, NodePosition, OutputDevice, SendTap, SidechainDuckingConfig,
    ValidationError, VoxidConfig,
};
use voxid::edit::{self, DuckingRuleUpdate};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, CompiledAudioGraph, EngineCommand, RuntimeMode,
};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.sends.push(MixerSend {
        input_id: "mic".to_string(),
        output_id: "stream".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.sends.push(MixerSend {
        input_id: "bgm".to_string(),
        output_id: "stream".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg
}

fn with_node_graph(mut cfg: VoxidConfig) -> VoxidConfig {
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-mic".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("mic".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 40.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-bgm".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("bgm".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 140.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("stream".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 260.0, y: 90.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-mic".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-bgm".to_string(),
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
    cfg
}

fn sample_rule(id: &str, target: DuckingTarget) -> SidechainDuckingConfig {
    SidechainDuckingConfig {
        id: id.to_string(),
        enabled: true,
        trigger_source_id: "mic".to_string(),
        target_id: target,
        threshold_db: -30.0,
        range_db: -18.0,
        ratio: 4.0,
        attack_ms: 10.0,
        hold_ms: 150.0,
        release_ms: 300.0,
    }
}

#[test]
fn adr0039_i1_a1_ducking_config_toml_roundtrip_and_validation() {
    // Empty ducking list roundtrips cleanly.
    let empty = base_config().normalized();
    empty.validate().expect("empty ducking config valid");
    let toml_empty = empty.to_toml_string().expect("serialize empty");
    let parsed_empty = VoxidConfig::from_toml_str(&toml_empty).expect("parse empty");
    assert_eq!(parsed_empty, empty);
    assert!(parsed_empty.ducking.is_empty());

    // Single and multiple rules roundtrip cleanly.
    let mut multi = base_config();
    multi.ducking.push(sample_rule(
        "rule-bus",
        DuckingTarget::OutputBus("stream".to_string()),
    ));
    multi.ducking.push(sample_rule(
        "rule-bgm",
        DuckingTarget::Input("bgm".to_string()),
    ));
    let multi = multi.normalized();
    multi.validate().expect("multi ducking config valid");
    let toml_multi = multi.to_toml_string().expect("serialize multi");
    assert!(toml_multi.contains("[[ducking]]"));
    let parsed_multi = VoxidConfig::from_toml_str(&toml_multi).expect("parse multi");
    assert_eq!(parsed_multi, multi);

    // Duplicate rule id is rejected.
    let mut dup = base_config();
    dup.ducking.push(sample_rule(
        "dup-rule",
        DuckingTarget::OutputBus("stream".to_string()),
    ));
    dup.ducking.push(sample_rule(
        "dup-rule",
        DuckingTarget::Input("bgm".to_string()),
    ));
    assert!(matches!(
        dup.validate(),
        Err(ValidationError::DuplicateId { .. })
    ));

    // Missing trigger input is rejected.
    let mut bad_trig = base_config();
    let mut r = sample_rule("r1", DuckingTarget::Input("bgm".to_string()));
    r.trigger_source_id = "missing-mic".to_string();
    bad_trig.ducking.push(r);
    assert!(matches!(
        bad_trig.validate(),
        Err(ValidationError::DanglingDuckingTrigger { .. })
    ));

    // Missing target input or output bus is rejected.
    let mut bad_target_in = base_config();
    bad_target_in.ducking.push(sample_rule(
        "r1",
        DuckingTarget::Input("missing-bgm".to_string()),
    ));
    assert!(matches!(
        bad_target_in.validate(),
        Err(ValidationError::DanglingDuckingTarget { .. })
    ));

    let mut bad_target_bus = base_config();
    bad_target_bus.ducking.push(sample_rule(
        "r1",
        DuckingTarget::OutputBus("missing-bus".to_string()),
    ));
    assert!(matches!(
        bad_target_bus.validate(),
        Err(ValidationError::DanglingDuckingTarget { .. })
    ));

    // Self-referencing rule (trigger == target input) is rejected.
    let mut self_ref = base_config();
    self_ref
        .ducking
        .push(sample_rule("r1", DuckingTarget::Input("mic".to_string())));
    assert!(matches!(
        self_ref.validate(),
        Err(ValidationError::SelfReferencingDucking { .. })
    ));

    // Out-of-bounds and non-finite parameters are rejected.
    for mutate in [
        Box::new(|r: &mut SidechainDuckingConfig| r.threshold_db = 5.0)
            as Box<dyn Fn(&mut SidechainDuckingConfig)>,
        Box::new(|r: &mut SidechainDuckingConfig| r.threshold_db = f32::NAN),
        Box::new(|r: &mut SidechainDuckingConfig| r.range_db = -75.0),
        Box::new(|r: &mut SidechainDuckingConfig| r.range_db = 1.0),
        Box::new(|r: &mut SidechainDuckingConfig| r.ratio = 0.5),
        Box::new(|r: &mut SidechainDuckingConfig| r.ratio = 25.0),
        Box::new(|r: &mut SidechainDuckingConfig| r.attack_ms = 0.0),
        Box::new(|r: &mut SidechainDuckingConfig| r.hold_ms = -1.0),
        Box::new(|r: &mut SidechainDuckingConfig| r.release_ms = 1.0),
    ] {
        let mut cfg = base_config();
        let mut rule = sample_rule("r1", DuckingTarget::Input("bgm".to_string()));
        mutate(&mut rule);
        cfg.ducking.push(rule);
        assert!(
            matches!(
                cfg.validate(),
                Err(ValidationError::InvalidDuckingParam { .. })
            ),
            "expected InvalidDuckingParam"
        );
    }

    // Pure edit helpers work as expected.
    let cfg = base_config();
    let cfg = edit::add_ducking_rule(
        &cfg,
        sample_rule("r1", DuckingTarget::OutputBus("stream".to_string())),
    )
    .expect("add rule");
    let cfg = edit::set_ducking_rule(
        &cfg,
        "r1",
        DuckingRuleUpdate {
            threshold_db: Some(-24.0),
            range_db: Some(-12.0),
            ..Default::default()
        },
    )
    .expect("set rule");
    assert_eq!(cfg.ducking[0].threshold_db, -24.0);
    assert_eq!(cfg.ducking[0].range_db, -12.0);
    let cfg = edit::set_ducking_rule_enabled(&cfg, "r1", false).expect("disable rule");
    assert!(!cfg.ducking[0].enabled);
    let cfg = edit::remove_ducking_rule(&cfg, "r1").expect("remove rule");
    assert!(cfg.ducking.is_empty());
}

#[test]
fn adr0039_i2_a2_zero_alloc_ducking_dsp_with_counting_allocator() {
    let mut cfg = with_node_graph(base_config());
    cfg.ducking.push(sample_rule(
        "mic-ducks-bgm",
        DuckingTarget::Input("bgm".to_string()),
    ));
    cfg.ducking.push(sample_rule(
        "mic-ducks-bus",
        DuckingTarget::OutputBus("stream".to_string()),
    ));

    // 1. Test CompiledAudioGraph::process_block
    let mut compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile");
    let mic_nan = vec![[f32::NAN, f32::INFINITY]; 128];
    let mic_burst = vec![[0.5_f32, 0.5_f32]; 128];
    let bgm_tone = vec![[0.4_f32, 0.4_f32]; 128];
    let mut out_buf = vec![[0.0_f32, 0.0_f32]; 128];

    // Note: normalized() sorts inputs alphabetically: "bgm" (0), "mic" (1).
    reset_thread_counters();
    set_thread_counting(true);
    for block in 0..32 {
        let mic = if block % 2 == 0 { &mic_nan } else { &mic_burst };
        compiled.process_block(&[&bgm_tone, mic], &mut [&mut out_buf], 128);
    }
    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0, "CompiledAudioGraph allocated");
    assert_eq!(thread_dealloc_count(), 0, "CompiledAudioGraph deallocated");
    assert!(
        out_buf.iter().all(|f| f[0].is_finite() && f[1].is_finite()),
        "CompiledAudioGraph produced non-finite output"
    );

    // 2. Test AudioGraph::process_block (both legacy mixer mode and reload_config)
    let mut legacy_cfg = base_config();
    legacy_cfg.ducking = cfg.ducking.clone();
    let mut runtime =
        AudioEngineRuntime::new_in_process(legacy_cfg.clone(), RuntimeMode::EmbeddedInGui)
            .expect("runtime");
    // Send ClearDuckingRules + SetDuckingRule before counting to test command drain zero-alloc.
    runtime
        .send_command(EngineCommand::ClearDuckingRules)
        .expect("send clear");
    for (index, rule) in voxid::engine::compile_ducking_rules(&legacy_cfg.normalized())
        .into_iter()
        .enumerate()
    {
        runtime
            .send_command(EngineCommand::SetDuckingRule { index, rule })
            .expect("send set");
    }

    let mut mon_buf = vec![[0.0_f32, 0.0_f32]; 128];
    reset_thread_counters();
    set_thread_counting(true);
    for block in 0..32 {
        let mic = if block % 2 == 0 { &mic_nan } else { &mic_burst };
        runtime.process_block(&[&bgm_tone, mic], &mut [&mut out_buf], &mut mon_buf, 128);
    }
    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0, "AudioGraph allocated");
    assert_eq!(thread_dealloc_count(), 0, "AudioGraph deallocated");
    assert!(
        out_buf.iter().all(|f| f[0].is_finite() && f[1].is_finite()),
        "AudioGraph produced non-finite output"
    );
    assert!(
        mon_buf.iter().all(|f| f[0].is_finite() && f[1].is_finite()),
        "AudioGraph monitor produced non-finite output"
    );
}

#[test]
fn adr0039_i3_a2_ducking_attack_hold_release_and_range_bounds() {
    // Test both AudioGraph (legacy mixer) and CompiledAudioGraph behavior.
    let mut cfg = base_config();
    // Only bgm sends to stream so we measure pure bgm attenuation without mic bleed.
    cfg.sends.retain(|s| s.input_id == "bgm");
    cfg.ducking.push(SidechainDuckingConfig {
        id: "mic-ducks-bgm".to_string(),
        enabled: true,
        trigger_source_id: "mic".to_string(),
        target_id: DuckingTarget::Input("bgm".to_string()),
        threshold_db: -30.0,
        range_db: -18.0,
        ratio: 8.0,
        attack_ms: 5.0,
        hold_ms: 50.0,
        release_ms: 50.0,
    });

    let mut graph_cfg = with_node_graph(cfg.clone());
    if let Some(ref mut g) = graph_cfg.graph {
        g.edges.retain(|e| e.from.node_id == "n-bgm");
    }
    let mut compiled = CompiledAudioGraph::compile(&graph_cfg, 128).unwrap();
    let (_cmd_tx, cmd_rx) = voxid::engine::EngineCommandQueue::new(16);
    let (wf_tx, _wf_rx) = voxid::ui_state::WaveformRing::new(64);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();

    let bgm_level = 0.5_f32;
    let graph_unity = bgm_level * std::f32::consts::FRAC_1_SQRT_2;
    let bgm_buf = vec![[bgm_level, bgm_level]; 128];
    let silent_mic = vec![[0.0_f32, 0.0_f32]; 128];
    // -40 dB is below -30 dB threshold -> should not duck.
    let quiet_mic = vec![[0.01_f32, 0.01_f32]; 128];
    // 0 dBFS burst -> well above -30 dB threshold -> should duck down to range_db (-18 dB).
    let loud_mic = vec![[0.9_f32, 0.9_f32]; 128];

    let mut out_compiled = vec![[0.0_f32, 0.0_f32]; 128];
    let mut out_graph = vec![[0.0_f32, 0.0_f32]; 128];
    let mut mon_graph = vec![[0.0_f32, 0.0_f32]; 128];

    // Phase 1: Below threshold -> unity gain (no attenuation).
    for _ in 0..4 {
        compiled.process_block(&[&bgm_buf, &quiet_mic], &mut [&mut out_compiled], 128);
        graph.process_block(
            &[&bgm_buf, &quiet_mic],
            &mut [&mut out_graph],
            &mut mon_graph,
            128,
        );
    }
    let last_c = out_compiled[127][0];
    let last_g = out_graph[127][0];
    assert!(
        (last_c - bgm_level).abs() < 1e-4,
        "below threshold compiled expected {bgm_level}, got {last_c}"
    );
    assert!(
        (last_g - graph_unity).abs() < 1e-3,
        "below threshold graph expected {graph_unity}, got {last_g}"
    );

    // Phase 2: Loud trigger burst (~53 ms = 20 blocks of 128 frames at 48 kHz) -> ducking engages,
    // bounded below by range_db (-18 dB => ~0.1259 * bgm_level).
    let min_gain = voxid::mixer::db_to_linear(-18.0);
    for _ in 0..20 {
        compiled.process_block(&[&bgm_buf, &loud_mic], &mut [&mut out_compiled], 128);
        graph.process_block(
            &[&bgm_buf, &loud_mic],
            &mut [&mut out_graph],
            &mut mon_graph,
            128,
        );
    }
    let ducked_c = out_compiled[127][0];
    let ducked_g = out_graph[127][0];
    assert!(
        ducked_c < bgm_level * 0.35,
        "expected compiled ducking attenuation, got {ducked_c}"
    );
    assert!(
        ducked_c >= bgm_level * min_gain - 1e-4,
        "compiled ducking exceeded range_db floor: {ducked_c} < {}",
        bgm_level * min_gain
    );
    assert!(
        ducked_g < graph_unity * 0.35,
        "expected graph ducking attenuation, got {ducked_g}"
    );
    assert!(
        ducked_g >= graph_unity * min_gain - 1e-4,
        "graph ducking exceeded range_db floor: {ducked_g} < {}",
        graph_unity * min_gain
    );

    // Phase 3: Silence during hold period (~21 ms = 8 blocks < 50 ms hold) -> attenuation is held.
    for _ in 0..8 {
        compiled.process_block(&[&bgm_buf, &silent_mic], &mut [&mut out_compiled], 128);
        graph.process_block(
            &[&bgm_buf, &silent_mic],
            &mut [&mut out_graph],
            &mut mon_graph,
            128,
        );
    }
    let held_c = out_compiled[127][0];
    let held_g = out_graph[127][0];
    assert!(
        (held_c - ducked_c).abs() < 0.02,
        "compiled should hold attenuation during hold_ms: ducked={ducked_c}, held={held_c}"
    );
    assert!(
        (held_g - ducked_g).abs() < 0.02,
        "graph should hold attenuation during hold_ms: ducked={ducked_g}, held={held_g}"
    );

    // Phase 4: Continued silence past hold + release (~533 ms = 200 blocks) -> returns to unity gain.
    for _ in 0..200 {
        compiled.process_block(&[&bgm_buf, &silent_mic], &mut [&mut out_compiled], 128);
        graph.process_block(
            &[&bgm_buf, &silent_mic],
            &mut [&mut out_graph],
            &mut mon_graph,
            128,
        );
    }
    let recovered_c = out_compiled[127][0];
    let recovered_g = out_graph[127][0];
    assert!(
        (recovered_c - bgm_level).abs() < 0.01,
        "compiled should recover to unity {bgm_level}, got {recovered_c}"
    );
    assert!(
        (recovered_g - graph_unity).abs() < 0.01,
        "graph should recover to unity {graph_unity}, got {recovered_g}"
    );
}
