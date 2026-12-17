//! Real-time zero-allocation tests for ADR 0024
//! (docs/adr/0024-audio-workgroup-and-rt-scheduling.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::CompiledAudioGraph;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, set_thread_kind,
    thread_alloc_count, thread_dealloc_count,
};
use voxid::profiler::{BlockTimeHistogram, ThreadKind};
use voxid::rt_workgroup::{NoopAudioWorkgroup, RtScheduleConfig, RtWorkgroupGuard};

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
fn adr0024_i3_a1_zero_heap_alloc_during_rt_processing_and_histogram() {
    let cfg = make_graph_config();
    let mut graph = CompiledAudioGraph::compile(&cfg, 64).unwrap();
    let mut hist = BlockTimeHistogram::for_audio(48_000, 64);

    let in_buf = [[0.25_f32, -0.25_f32]; 64];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 64];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];

    let rt_cfg = RtScheduleConfig {
        sample_rate_hz: 48_000,
        block_frames: 64,
        rt_priority: 70,
    };
    let _guard = RtWorkgroupGuard::enter(NoopAudioWorkgroup::new(), &rt_cfg);

    set_thread_kind(ThreadKind::AudioRealtime);
    reset_thread_counters();
    set_thread_counting(true);

    for i in 0..64 {
        graph.process_block(&inputs, &mut outputs, 64);
        hist.record(10_000 + (i as u64) * 100);
        let p99 = hist.p99_upper_ns();
        std::hint::black_box(p99);
    }

    set_thread_counting(false);
    set_thread_kind(ThreadKind::Other);

    assert_eq!(
        thread_alloc_count(),
        0,
        "audio thread processing and histogram p99 must perform zero heap allocations"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "audio thread processing and histogram p99 must perform zero heap deallocations"
    );
}
