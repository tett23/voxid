//! Real-time zero-allocation tests for ADR 0091 empty groups and vertical serial groups
//! (docs/adr/0091-node-editor-empty-group-button.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig, default_group_position,
};
use voxid::engine::CompiledAudioGraph;
use voxid::profiler::ThreadKind;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, set_thread_kind,
    thread_alloc_count, thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_empty_group_config(enabled: bool, bypass: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));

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
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 520.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "grp-empty".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "grp-empty".to_string(),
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
            id: "grp-empty".to_string(),
            name: "Empty".to_string(),
            node_ids: Vec::new(),
            enabled,
            bypass,
            position: default_group_position(),
        }],
    });
    cfg
}

#[test]
fn adr0091_a2_empty_group_processing_is_zero_alloc() {
    let in_buf = [[0.25_f32, -0.25_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];

    for (enabled, bypass) in [(true, false), (true, true), (false, false)] {
        let cfg = make_empty_group_config(enabled, bypass);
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
