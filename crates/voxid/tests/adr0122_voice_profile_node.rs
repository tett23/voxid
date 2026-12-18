//! Unit and integration tests for ADR 0122 (`VoiceProfile` node)
//! (docs/adr/0122-node-editor-voice-profile-node.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, GraphValidationError, InputDevice, NodeGroupConfig, NodePosition, OutputDevice,
    ValidationError, VoxidConfig,
};
use voxid::edit::apply_voice_profile_to_node;
use voxid::engine::{CompiledAudioGraph, GraphNodeParamKey, VoiceConversionProcessor};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    x: f32,
    y: f32,
    params: BTreeMap<String, toml::Value>,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x, y },
        params,
    }
}

fn edge_cfg(from_id: &str, from_port: &str, to_id: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_id.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_id.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn base_voice_profile_graph(params: BTreeMap<String, toml::Value>) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in",
                GraphNodeKind::Input,
                Some("in-1"),
                0.0,
                0.0,
                BTreeMap::new(),
            ),
            node_cfg(
                "n-vp",
                GraphNodeKind::VoiceProfile,
                None,
                160.0,
                0.0,
                params,
            ),
            node_cfg(
                "n-out",
                GraphNodeKind::Output,
                Some("out-1"),
                320.0,
                0.0,
                BTreeMap::new(),
            ),
        ],
        edges: vec![
            edge_cfg("n-in", "out", "n-vp", "in"),
            edge_cfg("n-vp", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });
    cfg
}

#[test]
fn adr0122_i1_i2_voice_profile_kind_ports_and_toml_roundtrip() {
    assert_eq!(
        GraphNodeKind::VoiceProfile.ports(),
        (&["in"][..], &["out"][..])
    );
    assert_eq!(GraphNodeKind::VoiceProfile.display_name(), "Voice Profile");
    assert!(GraphNodeKind::intermediate_kinds().contains(&GraphNodeKind::VoiceProfile));

    let mut params = BTreeMap::new();
    params.insert(
        "profile_id".to_string(),
        toml::Value::String("moe-voice".to_string()),
    );
    let mut cfg = base_voice_profile_graph(params);
    cfg.graph.as_mut().unwrap().edges = vec![
        edge_cfg("n-in", "out", "grp-1", "in"),
        edge_cfg("grp-1", "out", "n-out", "in"),
    ];
    cfg.graph.as_mut().unwrap().node_groups = vec![NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "FX".to_string(),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 140.0, y: 0.0 },
        node_ids: vec!["n-vp".to_string()],
    }];
    cfg.validate()
        .expect("grouped VoiceProfile node should validate");

    let serialized = toml::to_string_pretty(&cfg).expect("serialize config");
    assert!(
        serialized.contains("kind = \"voice_profile\""),
        "expected snake_case kind = \"voice_profile\" in:\n{serialized}"
    );
    let roundtrip: VoxidConfig = toml::from_str(&serialized).expect("deserialize roundtrip");
    roundtrip
        .validate()
        .expect("roundtrip config should validate");
    assert_eq!(roundtrip, cfg);

    // I2: legacy config without any VoiceProfile node still deserializes and validates.
    let mut legacy = VoxidConfig::default();
    legacy.inputs.push(InputDevice::new("in-1", "Mic 1"));
    legacy.outputs.push(OutputDevice::new("out-1", "Stream"));
    legacy.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in",
                GraphNodeKind::Input,
                Some("in-1"),
                0.0,
                0.0,
                BTreeMap::new(),
            ),
            node_cfg(
                "n-vc",
                GraphNodeKind::VoiceConversion,
                None,
                160.0,
                0.0,
                BTreeMap::new(),
            ),
            node_cfg(
                "n-out",
                GraphNodeKind::Output,
                Some("out-1"),
                320.0,
                0.0,
                BTreeMap::new(),
            ),
        ],
        edges: vec![
            edge_cfg("n-in", "out", "n-vc", "in"),
            edge_cfg("n-vc", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });
    let legacy_toml = toml::to_string_pretty(&legacy).unwrap();
    let legacy_back: VoxidConfig = toml::from_str(&legacy_toml).unwrap();
    legacy_back.validate().unwrap();
    assert_eq!(legacy_back, legacy);
}

#[test]
fn adr0122_i3_rejects_invalid_profile_id() {
    // Missing profile_id is valid (neutral passthrough).
    base_voice_profile_graph(BTreeMap::new())
        .validate()
        .expect("empty params should be valid neutral passthrough");

    for invalid_val in [
        toml::Value::String(String::new()),
        toml::Value::String("../secret".to_string()),
        toml::Value::String("a/b".to_string()),
        toml::Value::Integer(42),
    ] {
        let mut params = BTreeMap::new();
        params.insert("profile_id".to_string(), invalid_val.clone());
        let err = base_voice_profile_graph(params)
            .validate()
            .expect_err(&format!(
                "expected invalid profile_id {invalid_val:?} to fail"
            ));
        assert!(
            matches!(
                err,
                ValidationError::InvalidGraph(GraphValidationError::InvalidParameter {
                    ref key,
                    ..
                }) if key == "profile_id"
            ),
            "unexpected error for {invalid_val:?}: {err:?}"
        );
    }
}

#[test]
fn adr0122_i4_apply_profile_to_node_is_isolated() {
    let mut cfg = VoxidConfig {
        active_profile: Some("custom-active".to_string()),
        ..Default::default()
    };
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));

    let mut vp1_params = BTreeMap::new();
    vp1_params.insert(
        "profile_id".to_string(),
        toml::Value::String("moe-voice".to_string()),
    );
    let mut vp2_params = BTreeMap::new();
    vp2_params.insert(
        "profile_id".to_string(),
        toml::Value::String("other-profile".to_string()),
    );
    let mut vc_params = BTreeMap::new();
    vc_params.insert("pitch_semitones".to_string(), toml::Value::Float(1.5));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg(
                "n-in",
                GraphNodeKind::Input,
                Some("in-1"),
                0.0,
                0.0,
                BTreeMap::new(),
            ),
            node_cfg(
                "vp-1",
                GraphNodeKind::VoiceProfile,
                None,
                120.0,
                0.0,
                vp1_params,
            ),
            node_cfg(
                "vp-2",
                GraphNodeKind::VoiceProfile,
                None,
                240.0,
                0.0,
                vp2_params.clone(),
            ),
            node_cfg(
                "vc-1",
                GraphNodeKind::VoiceConversion,
                None,
                360.0,
                0.0,
                vc_params.clone(),
            ),
            node_cfg(
                "n-out",
                GraphNodeKind::Output,
                Some("out-1"),
                480.0,
                0.0,
                BTreeMap::new(),
            ),
        ],
        edges: vec![
            edge_cfg("n-in", "out", "vp-1", "in"),
            edge_cfg("vp-1", "out", "vp-2", "in"),
            edge_cfg("vp-2", "out", "vc-1", "in"),
            edge_cfg("vc-1", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });

    let ikemen = BuiltInVoicePreset::IkemenVoice.to_profile_config();
    let updated = apply_voice_profile_to_node(&cfg, "vp-1", &ikemen)
        .expect("apply_voice_profile_to_node should succeed");

    assert_eq!(updated.active_profile.as_deref(), Some("custom-active"));

    let graph = updated.graph.as_ref().unwrap();
    let vp1 = graph.nodes.iter().find(|n| n.id == "vp-1").unwrap();
    assert_eq!(
        vp1.params.get("profile_id").and_then(toml::Value::as_str),
        Some("ikemen-voice")
    );
    assert_eq!(
        vp1.params.get("profile_name").and_then(toml::Value::as_str),
        Some("イケボ")
    );
    assert_eq!(
        vp1.params
            .get("pitch_semitones")
            .and_then(toml::Value::as_float),
        Some(-2.0)
    );
    assert_eq!(
        vp1.params
            .get("formant_shift_st")
            .and_then(toml::Value::as_float),
        Some(-2.0)
    );

    let vp2 = graph.nodes.iter().find(|n| n.id == "vp-2").unwrap();
    assert_eq!(vp2.params, vp2_params);

    let vc1 = graph.nodes.iter().find(|n| n.id == "vc-1").unwrap();
    assert_eq!(vc1.params, vc_params);
}

#[test]
fn adr0122_i6_compiled_graph_latency_and_live_param() {
    let mut params = BTreeMap::new();
    params.insert(
        "profile_id".to_string(),
        toml::Value::String("moe-voice".to_string()),
    );
    let cfg = base_voice_profile_graph(params);
    let mut compiled = CompiledAudioGraph::compile(&cfg, 48_000).expect("compile");
    let expected_latency = VoiceConversionProcessor::new(48_000).latency_samples();
    assert!(expected_latency > 0);
    assert_eq!(compiled.latency_frames(), expected_latency as u32);

    let vp_idx = compiled.node_index("n-vp").expect("vp node index");
    let proc = compiled
        .voice_conversion_processor(vp_idx)
        .expect("VoiceProfile node should preallocate VoiceConversionProcessor");
    assert!((proc.params().pitch_semitones - 8.5).abs() < 1e-4);

    // Zero allocations during process_block and set_node_param.
    let input = [[0.1_f32, 0.1_f32]; 128];
    let mut output = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&input];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut output];

    // Warm up once before counting allocations.
    compiled.process_block(&inputs, &mut outputs, 128);

    reset_thread_counters();
    set_thread_counting(true);
    compiled.set_node_param(vp_idx, GraphNodeParamKey::PitchSemitones, -3.0);
    compiled.process_block(&inputs, &mut outputs, 128);
    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "unexpected heap alloc in audio path"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "unexpected heap dealloc in audio path"
    );

    let proc_after = compiled.voice_conversion_processor(vp_idx).unwrap();
    assert!((proc_after.params().pitch_semitones - (-3.0)).abs() < 1e-4);

    // Bypassed node has zero own_latency.
    let mut bypassed_cfg = cfg;
    bypassed_cfg.graph.as_mut().unwrap().nodes[1].bypass = true;
    let compiled_bypassed =
        CompiledAudioGraph::compile(&bypassed_cfg, 48_000).expect("compile bypassed");
    assert_eq!(compiled_bypassed.latency_frames(), 0);
}
