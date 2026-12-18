use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandQueue, RuntimeMode,
};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0025_i5_a2_asrc_producer_and_consumer_zero_alloc() {
    let block_frames = 128;
    let ring_capacity = 2048;
    let asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);

    let mut cfg = VoxidConfig::default();
    for (id, name) in [("mic-44k", "Mic 44.1k"), ("app-48k", "App 48k")] {
        cfg.inputs.push(InputDevice {
            id: id.to_string(),
            name: name.to_string(),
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
    }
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

    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(64);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();
    let mut pool = CaptureBridgePool::new(
        &[
            CaptureSlotConfig {
                id: "mic-44k".to_string(),
                source_sample_rate_hz: 44_100,
                ring_capacity_frames: ring_capacity,
                asrc,
            },
            CaptureSlotConfig {
                id: "app-48k".to_string(),
                source_sample_rate_hz: 48_000,
                ring_capacity_frames: ring_capacity,
                asrc,
            },
        ],
        block_frames,
    );

    let mic_producer = pool.producer(0).unwrap();
    let app_producer = pool.producer(1).unwrap();

    let stereo_44k = vec![[0.25_f32, 0.25_f32]; 128];
    let interleaved_48k = vec![0.5_f32; 128 * 2];
    let mut out_main = vec![[0.0_f32; 2]; block_frames];
    let mut out_mon = vec![[0.0_f32; 2]; block_frames];

    reset_thread_counters();
    set_thread_counting(true);

    mic_producer.push_stereo_frames(&stereo_44k);
    app_producer.push_interleaved_frames(&interleaved_48k, 2);
    pool.process_runtime_block(
        &mut runtime,
        &mut [&mut out_main],
        &mut out_mon,
        block_frames,
    );

    mic_producer.push_stereo_frames(&stereo_44k);
    app_producer.push_interleaved_frames(&interleaved_48k, 2);
    pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block_frames);

    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "ASRC producer/consumer must perform 0 heap allocations"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "ASRC producer/consumer must perform 0 heap deallocations"
    );
}
