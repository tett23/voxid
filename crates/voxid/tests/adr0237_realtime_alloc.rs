//! Allocation test for root ADR 0237 (docs/adr/0237-live-recording-waveform-row.md).
//!
//! Keep this file to a single test: it counts the allocations of every thread, because the
//! recording writer runs on its own thread. Only the main thread of the test harness is left
//! out; it waits for the test and may allocate at any time.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::engine::{
    AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommand, EngineCommandQueue,
};
use voxid::mixer::StereoFrame;
use voxid::recording::{
    DEFAULT_RECORDING_RING_FRAMES, RECORDING_WAVEFORM_RING_BUCKETS, RecordingProducer,
    RecordingRing, RecordingTap, RecordingWriter,
};
use voxid::telemetry::{RECORDING_CHANNEL_ID, WaveformConsumer, WaveformRing};

/// Identifies the main thread, which makes the first allocation of the process.
static MAIN_THREAD: AtomicUsize = AtomicUsize::new(0);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Its address identifies the thread; `true` makes the main thread count as well, which
    /// matters when the harness runs the test there (`--test-threads=1`).
    static ALWAYS_COUNT: Cell<bool> = const { Cell::new(false) };
}

struct TestThreadsAllocator;

fn count_allocation() {
    let (this_thread, always) =
        ALWAYS_COUNT.with(|always| (ptr::from_ref(always).addr(), always.get()));
    let main_thread = MAIN_THREAD
        .compare_exchange(0, this_thread, Ordering::Relaxed, Ordering::Relaxed)
        .map_or_else(|main| main, |_| this_thread);
    if always || this_thread != main_thread {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for TestThreadsAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        // Safety: delegated to the system allocator with the same arguments.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // Safety: `ptr` and `layout` come from `System`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count_allocation();
        // Safety: delegated to the system allocator with the same arguments.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: TestThreadsAllocator = TestThreadsAllocator;

const BLOCK_FRAMES: usize = 128;

/// Allocations and reallocations of the counted threads so far.
fn allocations() -> u64 {
    ALLOCATIONS.load(Ordering::Relaxed)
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
    ALWAYS_COUNT.set(true);
    // The counter sees the test thread and other threads.
    let before = allocations();
    std::thread::spawn(|| drop(std::hint::black_box(Box::new(1u8))))
        .join()
        .unwrap();
    assert!(allocations() > before + 1);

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
