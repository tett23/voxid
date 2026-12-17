use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, CompiledAudioGraph, EngineCommand, RuntimeMode};

struct CountingAllocator;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static DEALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.with(|c| {
            if c.get() {
                ALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        COUNTING.with(|c| {
            if c.get() {
                DEALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_config(gain_db: f32) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));

    let mut params = BTreeMap::new();
    params.insert(
        "gain_db".to_string(),
        toml::Value::Float(f64::from(gain_db)),
    );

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
                position: NodePosition { x: 240.0, y: 80.0 },
                params,
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 440.0, y: 80.0 },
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
    });
    cfg
}

#[test]
fn adr0011_i6_audio_thread_graph_swap_zero_alloc() {
    let cfg_a = make_config(0.0);
    let cfg_b = make_config(-6.0);
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg_a, RuntimeMode::EmbeddedInGui).unwrap();
    let new_graph = CompiledAudioGraph::compile(&cfg_b, 256).unwrap();

    // Control thread queues the swap command before audio-thread counting starts.
    runtime
        .send_command(EngineCommand::SwapCompiledGraph(new_graph))
        .unwrap();

    let in_buf = vec![[0.5_f32, 0.5_f32]; 128];
    let mut out_buf = vec![[0.0_f32, 0.0_f32]; 128];
    let mut mon_buf = vec![[0.0_f32, 0.0_f32]; 128];

    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    // Audio thread processes block, swaps to new_graph, and pushes old graph to return SPSC queue
    // without allocating or deallocating.
    runtime.process_block(&[&in_buf], &mut [&mut out_buf], &mut mon_buf, 128);

    // Also test zero-alloc parameter update on the audio thread
    runtime.process_block(&[&in_buf], &mut [&mut out_buf], &mut mon_buf, 128);

    COUNTING.with(|c| c.set(false));

    let allocs = ALLOC_COUNT.with(|n| n.get());
    let deallocs = DEALLOC_COUNT.with(|n| n.get());
    assert_eq!(
        allocs, 0,
        "audio thread graph swap/process must not allocate"
    );
    assert_eq!(
        deallocs, 0,
        "audio thread graph swap/process must not deallocate"
    );

    // Control thread reclaims and drops the old graph.
    let reclaimed = runtime.drain_returned_graphs();
    assert_eq!(reclaimed, 1);
}
