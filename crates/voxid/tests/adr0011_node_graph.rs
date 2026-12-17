use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GraphValidationError, InputDevice, MixerSend, NodePosition, OutputDevice, PortDirection,
    SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, CompiledAudioGraph, RuntimeMode};
use voxid::mixer::StereoFrame;

fn pos(x: f32, y: f32) -> NodePosition {
    NodePosition { x, y }
}

fn node(id: &str, kind: GraphNodeKind, x: f32, y: f32) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: match kind {
            GraphNodeKind::Input => Some("in-1".to_string()),
            GraphNodeKind::Output => Some("out-1".to_string()),
            _ => None,
        },
        enabled: true,
        bypass: false,
        position: pos(x, y),
        params: BTreeMap::new(),
    }
}

fn edge(from_node: &str, from_port: &str, to_node: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_node.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_node.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn base_io_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream Bus"));
    cfg
}

#[test]
fn adr0011_i1_rejects_self_loop_and_cycle_and_sorts_dag() {
    // 1. Empty graph
    let empty = AudioGraphConfig::default();
    let order = empty.validate_and_sort(&[], &[]).unwrap();
    assert_eq!(order.len(), 0);

    // 2. Serial + branch/merge DAG
    let dag = AudioGraphConfig {
        nodes: vec![
            node("n-out", GraphNodeKind::Output, 500.0, 100.0),
            node("n-mix", GraphNodeKind::Mixer, 350.0, 100.0),
            node("n-gain", GraphNodeKind::GainPan, 200.0, 50.0),
            node("n-delay", GraphNodeKind::Delay, 200.0, 150.0),
            node("n-in", GraphNodeKind::Input, 50.0, 100.0),
        ],
        edges: vec![
            edge("n-in", "out", "n-gain", "in"),
            edge("n-in", "out", "n-delay", "in"),
            edge("n-gain", "out", "n-mix", "in"),
            edge("n-delay", "out", "n-mix", "in_a"),
            edge("n-mix", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    };
    let cfg = base_io_config();
    let sorted = dag.validate_and_sort(&cfg.inputs, &cfg.outputs).unwrap();
    assert_eq!(sorted.len(), dag.nodes.len());
    assert_eq!(sorted[0], "n-in");
    assert_eq!(sorted[sorted.len() - 1], "n-out");

    // 3. Self-loop rejected
    let self_loop = AudioGraphConfig {
        nodes: vec![node("n-gain", GraphNodeKind::GainPan, 100.0, 100.0)],
        edges: vec![edge("n-gain", "out", "n-gain", "in")],
        node_groups: Vec::new(),
    };
    assert_eq!(
        self_loop.validate_and_sort(&[], &[]),
        Err(GraphValidationError::SelfLoop {
            node_id: "n-gain".to_string()
        })
    );

    // 4. 3-node cycle A -> B -> C -> A rejected
    let cycle = AudioGraphConfig {
        nodes: vec![
            node("a", GraphNodeKind::GainPan, 0.0, 0.0),
            node("b", GraphNodeKind::Delay, 100.0, 0.0),
            node("c", GraphNodeKind::Limiter, 200.0, 0.0),
        ],
        edges: vec![
            edge("a", "out", "b", "in"),
            edge("b", "out", "c", "in"),
            edge("c", "out", "a", "in"),
        ],
        node_groups: Vec::new(),
    };
    let err = cycle.validate_and_sort(&[], &[]).unwrap_err();
    assert!(matches!(err, GraphValidationError::CycleDetected { .. }));
}

#[test]
fn adr0011_i2_validates_node_port_existence_and_direction() {
    let nodes = vec![
        node("a", GraphNodeKind::GainPan, 0.0, 0.0),
        node("b", GraphNodeKind::Delay, 100.0, 0.0),
    ];

    // Unknown node
    let g_unknown_node = AudioGraphConfig {
        nodes: nodes.clone(),
        edges: vec![edge("a", "out", "missing", "in")],
        node_groups: Vec::new(),
    };
    assert_eq!(
        g_unknown_node.validate_and_sort(&[], &[]),
        Err(GraphValidationError::UnknownNodeReference(
            "missing".to_string()
        ))
    );

    // Unknown port
    let g_unknown_port = AudioGraphConfig {
        nodes: nodes.clone(),
        edges: vec![edge("a", "nonexistent_port", "b", "in")],
        node_groups: Vec::new(),
    };
    assert_eq!(
        g_unknown_port.validate_and_sort(&[], &[]),
        Err(GraphValidationError::UnknownPortReference {
            node_id: "a".to_string(),
            port: "nonexistent_port".to_string(),
        })
    );

    // Output -> Output (invalid direction on destination)
    let g_out_to_out = AudioGraphConfig {
        nodes: nodes.clone(),
        edges: vec![edge("a", "out", "b", "out")],
        node_groups: Vec::new(),
    };
    assert_eq!(
        g_out_to_out.validate_and_sort(&[], &[]),
        Err(GraphValidationError::InvalidPortDirection {
            node_id: "b".to_string(),
            port: "out".to_string(),
            expected: PortDirection::Input,
        })
    );

    // Input -> Input (invalid direction on source)
    let g_in_to_in = AudioGraphConfig {
        nodes,
        edges: vec![edge("a", "in", "b", "in")],
        node_groups: Vec::new(),
    };
    assert_eq!(
        g_in_to_in.validate_and_sort(&[], &[]),
        Err(GraphValidationError::InvalidPortDirection {
            node_id: "a".to_string(),
            port: "in".to_string(),
            expected: PortDirection::Output,
        })
    );
}

#[test]
fn adr0011_i3_position_only_update_preserves_audio_output() {
    let mut cfg = base_io_config();
    let mut gain_node = node("n-gain", GraphNodeKind::GainPan, 200.0, 100.0);
    gain_node
        .params
        .insert("gain_db".to_string(), toml::Value::Float(-6.0));
    gain_node
        .params
        .insert("pan".to_string(), toml::Value::Float(0.25));

    let graph = AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, 50.0, 100.0),
            gain_node,
            node("n-out", GraphNodeKind::Output, 400.0, 100.0),
        ],
        edges: vec![
            edge("n-in", "out", "n-gain", "in"),
            edge("n-gain", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    };

    // NaN / Infinity positions rejected
    let mut bad_nan = graph.clone();
    bad_nan.nodes[0].position.x = f32::NAN;
    assert_eq!(
        bad_nan.validate_and_sort(&cfg.inputs, &cfg.outputs),
        Err(GraphValidationError::NonFinitePosition {
            node_id: "n-in".to_string()
        })
    );

    let mut bad_inf = graph.clone();
    bad_inf.nodes[1].position.y = f32::INFINITY;
    assert_eq!(
        bad_inf.validate_and_sort(&cfg.inputs, &cfg.outputs),
        Err(GraphValidationError::NonFinitePosition {
            node_id: "n-gain".to_string()
        })
    );

    // Valid position update preserves audio output identically
    cfg.graph = Some(graph.clone());
    let mut compiled_a = CompiledAudioGraph::compile(&cfg, 128).unwrap();

    let mut moved = graph;
    moved.nodes[1].position = pos(999.0, -250.0);
    cfg.graph = Some(moved);
    let mut compiled_b = CompiledAudioGraph::compile(&cfg, 128).unwrap();

    let in_block = vec![[0.5_f32, -0.25_f32]; 64];
    let mut out_a = vec![[0.0_f32, 0.0_f32]; 64];
    let mut out_b = vec![[0.0_f32, 0.0_f32]; 64];
    compiled_a.process_block(&[&in_block], &mut [&mut out_a], 64);
    compiled_b.process_block(&[&in_block], &mut [&mut out_b], 64);
    assert_eq!(out_a, out_b);
}

#[test]
fn adr0011_i4_toml_roundtrip_is_deterministic() {
    let mut params_a = BTreeMap::new();
    params_a.insert("threshold_db".to_string(), toml::Value::Float(-45.0));
    params_a.insert("release_ms".to_string(), toml::Value::Float(120.0));

    let mut gate_a = node("n-gate", GraphNodeKind::NoiseGate, 250.0, 120.0);
    gate_a.params = params_a;

    let mut cfg1 = base_io_config();
    cfg1.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-out", GraphNodeKind::Output, 500.0, 120.0),
            gate_a.clone(),
            node("n-in", GraphNodeKind::Input, 50.0, 120.0),
        ],
        edges: vec![
            edge("n-gate", "out", "n-out", "in"),
            edge("n-in", "out", "n-gate", "in"),
        ],
        node_groups: Vec::new(),
    });

    let mut cfg2 = base_io_config();
    cfg2.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, 50.0, 120.0),
            gate_a,
            node("n-out", GraphNodeKind::Output, 500.0, 120.0),
        ],
        edges: vec![
            edge("n-in", "out", "n-gate", "in"),
            edge("n-gate", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });

    let toml1 = cfg1.to_toml_string().unwrap();
    let toml2 = cfg2.to_toml_string().unwrap();
    assert_eq!(toml1, toml2);

    let decoded = VoxidConfig::from_toml_str(&toml1).unwrap();
    assert_eq!(decoded.to_toml_string().unwrap(), toml1);
    assert_eq!(decoded.normalized(), cfg1.normalized());
}

#[test]
fn adr0011_i5_legacy_sends_conversion_and_atomic_rollback() {
    let mut cfg = base_io_config();
    cfg.sends.push(MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    assert!(cfg.graph.is_none());

    let converted = AudioGraphConfig::from_legacy_sends(&cfg);
    assert_eq!(converted.nodes.len(), 2);
    assert_eq!(converted.edges.len(), 1);
    converted
        .validate_and_sort(&cfg.inputs, &cfg.outputs)
        .unwrap();

    // Runtime starts with valid graph, then rejects invalid graph edit atomically.
    let mut valid_cfg = cfg.clone();
    valid_cfg.graph = Some(converted);
    let mut runtime =
        AudioEngineRuntime::new_in_process(valid_cfg.clone(), RuntimeMode::EmbeddedInGui).unwrap();

    let mut invalid_cfg = valid_cfg.clone();
    if let Some(g) = invalid_cfg.graph.as_mut() {
        g.edges.push(edge("in-in-1", "out", "in-in-1", "in"));
    }
    assert!(runtime.reload_config(invalid_cfg).is_err());
    assert_eq!(runtime.config(), &valid_cfg.normalized());
}

#[test]
fn adr0011_i7_bypass_and_multi_input_produce_finite_stereo() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("in-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));

    let mut gain = node("n-gain", GraphNodeKind::GainPan, 250.0, 100.0);
    gain.params
        .insert("gain_db".to_string(), toml::Value::Float(-6.0));
    gain.bypass = true;

    let mut in2 = node("n-in-2", GraphNodeKind::Input, 50.0, 200.0);
    in2.device_id = Some("in-2".to_string());

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in-1", GraphNodeKind::Input, 50.0, 50.0),
            in2,
            gain,
            node("n-out", GraphNodeKind::Output, 450.0, 100.0),
        ],
        edges: vec![
            edge("n-in-1", "out", "n-gain", "in"),
            edge("n-in-2", "out", "n-gain", "in"),
            edge("n-gain", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });

    let mut compiled = CompiledAudioGraph::compile(&cfg, 64).unwrap();
    let buf1 = vec![[0.25_f32, 0.25_f32]; 64];
    let buf2 = vec![[0.50_f32, -0.25_f32]; 64];
    let mut out = vec![[0.0_f32, 0.0_f32]; 64];
    compiled.process_block(&[&buf1, &buf2], &mut [&mut out], 64);

    for frame in &out {
        assert!(frame[0].is_finite() && frame[1].is_finite());
        // With bypass=true, multi-input sum should pass through unchanged: 0.25 + 0.50 = 0.75, 0.25 - 0.25 = 0.0
        assert!((frame[0] - 0.75).abs() < 1e-5);
        assert!((frame[1] - 0.0).abs() < 1e-5);
    }

    // Even with NaN input, output must remain finite
    let nan_buf: Vec<StereoFrame> = vec![[f32::NAN, f32::INFINITY]; 64];
    let mut out_sanitized = vec![[0.0_f32, 0.0_f32]; 64];
    compiled.process_block(&[&nan_buf, &buf2], &mut [&mut out_sanitized], 64);
    for frame in &out_sanitized {
        assert!(frame[0].is_finite() && frame[1].is_finite());
    }
}

#[test]
fn compiled_graph_applies_input_and_bus_gain_and_mute() {
    use voxid::engine::EngineCommand;
    use voxid::mixer::{BusId, InputId};

    let mut cfg = VoxidConfig {
        inputs: vec![InputDevice::new("in-1", "In 1")],
        outputs: vec![OutputDevice::new("out-1", "Out 1")],
        ..VoxidConfig::default()
    };
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("in-1", GraphNodeKind::Input, 0.0, 0.0),
            node("out-1", GraphNodeKind::Output, 200.0, 0.0),
        ],
        edges: vec![edge("in-1", "out", "out-1", "in")],
        node_groups: Vec::new(),
    });

    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    rt.send_command(EngineCommand::SetInputGainDb {
        id: InputId(0),
        gain_db: -6.0206,
    })
    .unwrap();

    let in_buf = vec![[1.0_f32, 1.0_f32]; 64];
    let mut out_buf = vec![[0.0_f32, 0.0_f32]; 64];
    let mut mon = vec![[0.0_f32, 0.0_f32]; 64];

    for _ in 0..20 {
        rt.process_block(&[&in_buf], &mut [&mut out_buf], &mut mon, 64);
    }
    let last = out_buf[63][0];
    let expected = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        (last - expected).abs() < 0.05,
        "expected ~{expected} (-6 dB with center pan) after gain command, got {last}"
    );

    rt.send_command(EngineCommand::SetBusMute {
        id: BusId(0),
        muted: true,
    })
    .unwrap();
    for _ in 0..20 {
        rt.process_block(&[&in_buf], &mut [&mut out_buf], &mut mon, 64);
    }
    assert!(out_buf[63][0].abs() < 1e-4, "expected muted output");
}
