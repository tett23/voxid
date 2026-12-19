use voxid::backend::SAMPLE_RATE_HZ;
use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::engine::{AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandQueue};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0183_i6_a4_crossfade_and_burst_zero_alloc() {
    let block_frames = 128;
    let ring_capacity = 4096;
    let mut asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);
    asrc.target_fill_frames = 256;
    asrc.high_watermark_frames = 600;

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic".to_string(),
        name: "Mic".to_string(),
        enabled: true,
        source_kind: InputSourceKind::PhysicalDevice,
        app_selector: None,
        driver_device: Some("test-uid".to_string()),
        audio_file: None,
        gain_db: 0.0,
        pan: 0.0,
        mute: false,
        solo: InputSoloMode::Off,
        phase_invert: false,
        delay_ms: 0.0,
        bypass: false,
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
    });
    cfg.outputs.push(OutputDevice {
        id: "main".to_string(),
        name: "Main Out".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: true,
        eq: Default::default(),
    });

    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");
    let mut pool = CaptureBridgePool::new(
        &[CaptureSlotConfig::with_asrc(
            "mic",
            SAMPLE_RATE_HZ,
            ring_capacity,
            asrc,
        )],
        block_frames,
    );
    let producer = pool.producer(0).expect("producer");

    let burst_1024 = vec![0.6_f32; 1024 * 2];
    let recovery_256 = vec![-0.4_f32; 256 * 2];
    let mut out_main = vec![[0.0_f32; 2]; block_frames];
    let mut out_mon = vec![[0.0_f32; 2]; block_frames];

    // Initialize slot before counting.
    producer.push_interleaved_frames(&burst_1024[..512 * 2], 2);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);

    reset_thread_counters();
    set_thread_counting(true);

    // 1. 1024-frame burst triggers steady-state high-watermark discard crossfade.
    producer.push_interleaved_frames(&burst_1024, 2);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);
    // Finish crossfade across next block.
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);

    // 2. Drain to trigger underrun fade-out and silence.
    for _ in 0..4 {
        pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);
    }

    // 3. Recovery fade-in.
    producer.push_interleaved_frames(&recovery_256, 2);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);

    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "crossfade, underrun fade, recovery, and 1024-frame burst must perform 0 allocations"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "crossfade, underrun fade, recovery, and 1024-frame burst must perform 0 deallocations"
    );
}
