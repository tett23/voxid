//! Allocation test for root ADR 0237 (docs/adr/0237-live-recording-waveform-row.md).
//!
//! Keep this file to a single test: it reads the process-wide allocation counters, because the
//! recording writer runs on its own thread.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::time::{Duration, Instant};

use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::engine::{
    AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommand, EngineCommandQueue,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{CountingAllocator, snapshot};
use voxid::recording::{
    DEFAULT_RECORDING_RING_FRAMES, RECORDING_WAVEFORM_RING_BUCKETS, RecordingProducer,
    RecordingRing, RecordingTap, RecordingWriter,
};
use voxid::telemetry::{RECORDING_CHANNEL_ID, WaveformConsumer, WaveformRing};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const BLOCK_FRAMES: usize = 128;

/// Allocations and reallocations of the whole process so far.
fn allocations() -> u64 {
    let counts = snapshot();
    counts.alloc_count + counts.realloc_count
}

/// Runs the graph for `blocks` blocks and returns the graph buckets seen; panics on a
/// recording bucket.
fn run_graph(
    graph: &mut AudioGraph,
    graph_buckets: &mut WaveformConsumer,
    input: &[StereoFrame],
    out: &mut [StereoFrame],
    monitor: &mut [StereoFrame],
    blocks: usize,
) -> usize {
    let mut seen = 0;
    for _ in 0..blocks {
        graph.process_block(&[input], &mut [&mut *out], monitor, BLOCK_FRAMES);
        graph_buckets.drain_into(|bucket| {
            assert_ne!(bucket.channel_id, RECORDING_CHANNEL_ID);
            seen += 1;
        });
    }
    seen
}

/// Waits without allocating until `expected` recording buckets have arrived.
fn wait_for_buckets(buckets: &mut WaveformConsumer, expected: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = 0;
    while seen < expected {
        assert!(Instant::now() < deadline, "only {seen} of {expected}");
        buckets.drain_into(|bucket| {
            assert_eq!(bucket.channel_id, RECORDING_CHANNEL_ID);
            seen += 1;
        });
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(seen, expected);
}

#[test]
fn root_adr0237_i3_recording_buckets_add_no_allocation() {
    let mut config = VoxidConfig::default();
    config.inputs.push(InputDevice::new("mic", "Mic"));
    config.outputs.push(OutputDevice::new("main", "Main"));
    let (mut commands, command_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (graph_tx, mut graph_buckets) = WaveformRing::new(64);
    let mut graph = AudioGraph::from_config(&config, command_rx, graph_tx).unwrap();

    let (producer, consumer, _): (RecordingProducer, _, _) =
        RecordingRing::new(DEFAULT_RECORDING_RING_FRAMES);
    graph.set_recording_producer(producer);
    let dir = std::env::temp_dir().join(format!("voxid-adr0237-i3-{}", std::process::id()));
    let (tx, mut buckets) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
    let writer = RecordingWriter::start_with_waveform(consumer, &dir, tx).unwrap();
    commands
        .push(EngineCommand::StartRecording {
            tap: RecordingTap::MonitorOutput,
        })
        .ok()
        .unwrap();

    let input = vec![[0.25f32, -0.5]; BLOCK_FRAMES];
    let mut out = vec![[0.0f32; 2]; BLOCK_FRAMES];
    let mut monitor = vec![[0.0f32; 2]; BLOCK_FRAMES];
    let mut run = |blocks| {
        run_graph(
            &mut graph,
            &mut graph_buckets,
            &input,
            &mut out,
            &mut monitor,
            blocks,
        )
    };

    // Warm up the writer thread, then record 60,000 frames, which includes a header update.
    run(3);
    wait_for_buckets(&mut buckets, 4);
    let before = allocations();
    let mut graph_seen = 0;
    for _ in 0..157 {
        graph_seen += run(3);
        wait_for_buckets(&mut buckets, 4);
    }
    let during = allocations() - before;

    // A full waveform ring: nobody reads it while 2 more than its capacity are produced.
    let before_full = allocations();
    for _ in 0..(RECORDING_WAVEFORM_RING_BUCKETS + 2).div_ceil(4) {
        graph_seen += run(3);
    }
    std::thread::sleep(Duration::from_millis(200));
    let during_full = allocations() - before_full;

    let (_, summary) = writer.stop().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(graph_seen > 0, "the graph must keep measuring its channels");
    assert_eq!(summary.dropped_frames, 0);
    assert_eq!(during, 0, "allocations while recording");
    assert_eq!(during_full, 0, "allocations with a full waveform ring");
}
