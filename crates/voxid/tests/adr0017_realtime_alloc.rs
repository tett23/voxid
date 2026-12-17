//! Real-time zero-allocation tests for ADR 0017
//! (docs/adr/0017-embedded-profiler-and-telemetry.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::CompiledAudioGraph;
use voxid::profile_scope;
use voxid::profiler::SpanId;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, set_thread_kind,
    thread_alloc_count, thread_dealloc_count,
};
use voxid::profiler::{ThreadKind, set_enabled};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_graph_config() -> VoxidConfig {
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
                enabled: true,
                bypass: false,
                params,
                position: NodePosition { x: 240.0, y: 80.0 },
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                params: BTreeMap::new(),
                position: NodePosition { x: 440.0, y: 80.0 },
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

#[test]
fn adr0017_i1_disabled_feature_performs_zero_overhead() {
    reset_thread_counters();
    set_thread_counting(true);

    for _ in 0..1_000 {
        profile_scope!(SpanId(1));
    }

    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);

    #[cfg(not(feature = "profiling"))]
    {
        use voxid::profiler::{ProfilerAggregator, drain_global_samples, reset_global_profiler};
        reset_global_profiler();
        set_enabled(true);
        for _ in 0..1_000 {
            profile_scope!(SpanId(1));
        }
        set_enabled(false);
        let mut agg = ProfilerAggregator::new(2_666_667);
        drain_global_samples(&mut agg);
        assert!(
            agg.report(10).hotspots.is_empty(),
            "disabled profiling feature must not record any span samples"
        );
    }
}

#[test]
fn adr0017_i2_a2_audio_thread_profiling_zero_alloc_and_lock_free() {
    let cfg = make_graph_config();
    let mut graph = CompiledAudioGraph::compile(&cfg, 128).unwrap();

    let in_buf = [[0.5_f32, -0.5_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];

    set_enabled(true);
    set_thread_kind(ThreadKind::AudioRealtime);
    reset_thread_counters();
    set_thread_counting(true);

    for _ in 0..32 {
        profile_scope!(SpanId(1));
        graph.process_block(&inputs, &mut outputs, 128);
    }

    set_thread_counting(false);
    set_thread_kind(ThreadKind::Other);
    set_enabled(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "audio thread profiling must perform zero heap allocations"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "audio thread profiling must perform zero heap deallocations"
    );
}
