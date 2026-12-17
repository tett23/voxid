//! Real-time zero-allocation tests for ADR 0061 node grouping
//! (docs/adr/0061-node-editor-node-grouping-and-arity.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::CompiledAudioGraph;
use voxid::profiler::ThreadKind;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, set_thread_kind,
    thread_alloc_count, thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_grouped_config(
    group_enabled: bool,
    group_bypass: bool,
    member_enabled: bool,
) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));

    let mut params = BTreeMap::new();
    params.insert("gain_db".to_string(), toml::Value::Float(-3.0));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-gain".to_string(),
                kind: GraphNodeKind::GainPan,
                label: None,
                device_id: None,
                enabled: member_enabled,
                bypass: false,
                params,
                position: NodePosition { x: 240.0, y: 80.0 },
            },
            GraphNodeConfig {
                id: "n-comp".to_string(),
                kind: GraphNodeKind::Compressor,
                label: None,
                device_id: None,
                enabled: true,
                bypass: false,
                params: BTreeMap::new(),
                position: NodePosition { x: 440.0, y: 80.0 },
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                params: BTreeMap::new(),
                position: NodePosition { x: 640.0, y: 80.0 },
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-gain".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-comp".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-comp".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-fx".to_string(),
            name: "FX".to_string(),
            node_ids: vec!["n-gain".to_string(), "n-comp".to_string()],
            enabled: group_enabled,
            bypass: group_bypass,
        }],
    });
    cfg
}

#[test]
fn adr0061_a2_group_processing_is_zero_alloc() {
    let cases = [
        (true, false, true),
        (false, false, true),
        (true, true, true),
        (true, false, false),
    ];

    let in_buf = [[0.25_f32, -0.25_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];

    for (enabled, bypass, member_enabled) in cases {
        let cfg = make_grouped_config(enabled, bypass, member_enabled);
        let mut graph = CompiledAudioGraph::compile(&cfg, 128).unwrap();

        set_thread_kind(ThreadKind::AudioRealtime);
        reset_thread_counters();
        set_thread_counting(true);

        for _ in 0..16 {
            let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, 128);
        }

        set_thread_counting(false);
        set_thread_kind(ThreadKind::Other);

        assert_eq!(thread_alloc_count(), 0);
        assert_eq!(thread_dealloc_count(), 0);
    }
}
