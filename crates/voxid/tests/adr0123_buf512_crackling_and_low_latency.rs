//! Integration and unit tests for ADR 0123: Buf = 512 crackling fix
//! (capture block decoupling + ASRC sawtooth compensation) and 16 ms low-latency VC mode
//! (docs/adr/0123-fix-buf-512-crackling-and-low-latency.md).

mod common;

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    InputSoloMode, InputSourceKind, NodePosition, OutputDevice, OutputTargetKind,
    VoiceConversionLatencyMode, VoiceConversionParams, VoxidConfig,
};
use voxid::engine::{AudioGraph, EngineCommandQueue, GraphNodeParamKey, VoiceConversionProcessor};
use voxid::io::DeviceLatencyMetrics;
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_non_direct_config(buffer_frames: u32) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = buffer_frames;
    cfg.inputs.push(InputDevice {
        id: "mic".to_string(),
        name: "Mic".to_string(),
        enabled: true,
        source_kind: InputSourceKind::PhysicalDevice,
        app_selector: None,
        driver_device: Some("test-mic-uid".to_string()),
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
        name: "Main".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: true,
        eq: Default::default(),
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("In".to_string()),
                enabled: true,
                bypass: false,
                device_id: Some("mic".to_string()),
                position: NodePosition { x: 0.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "out".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Out".to_string()),
                enabled: true,
                bypass: false,
                device_id: Some("main".to_string()),
                position: NodePosition { x: 200.0, y: 0.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }],
        node_groups: Vec::new(),
    });
    cfg
}

#[test]
fn adr0123_i1_i2_asrc_config_target_fill_and_high_watermark() {
    let c128 = AsrcConfig::for_block_frames(128, 8192);
    assert_eq!(c128.target_fill_frames, 128);
    assert!(c128.high_watermark_frames >= 384);

    let c256 = AsrcConfig::for_block_frames(256, 8192);
    assert_eq!(c256.target_fill_frames, 256);
    assert!(c256.high_watermark_frames >= 768);

    let io_wide = AsrcConfig::for_io_block_frames(128, 512, 8192);
    assert_eq!(io_wide.target_fill_frames, 128);
    assert!(io_wide.high_watermark_frames >= 896);

    let io_tight = AsrcConfig::for_io_block_frames(128, 512, 512);
    assert_eq!(io_tight.target_fill_frames, 128);
    assert_eq!(io_tight.high_watermark_frames, 512);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0123_i3_capture_block_decoupled_to_128_at_buf_512() {
    let mut cfg = make_non_direct_config(512);
    // ADR 0203 changed default policy to MatchOutput; explicitly select Decoupled128 for ADR 0123 I3.
    cfg.audio.capture_block_policy = voxid::config::CaptureBlockPolicy::Decoupled128;
    let (_tx, rx) = EngineCommandQueue::new(64);
    let (wf_tx, _wf_rx) = WaveformRing::new(16);
    let graph = AudioGraph::from_config(&cfg, rx, wf_tx).expect("graph");
    let mut driver = PlatformAudioIoDriver::new(512);
    common::isolate_driver(&mut driver);
    driver.start_with_config(graph, &cfg).expect("start driver");
    let metrics = driver.stats().latency_metrics;
    assert_eq!(metrics.asrc_buffer_frames, 128);
    assert!(metrics.total_latency_ms(48_000) <= 13.34);
    let _ = driver.stop();
}

fn run_buf512_asrc_simulation(consumer_first: bool) -> u64 {
    let input_block_frames = 128usize;
    let output_block_frames = 512usize;
    let ring_capacity = output_block_frames * 16;
    let asrc =
        AsrcConfig::for_io_block_frames(input_block_frames, output_block_frames, ring_capacity);
    assert_eq!(asrc.target_fill_frames, 128);
    assert!(asrc.high_watermark_frames >= 896);

    let cfg = make_non_direct_config(output_block_frames as u32);
    let (_tx, rx) = EngineCommandQueue::new(64);
    let (wf_tx, _wf_rx) = WaveformRing::new(16);
    let mut graph = AudioGraph::from_config(&cfg, rx, wf_tx).expect("graph");

    let slot_cfg = CaptureSlotConfig::with_asrc("mic", 48_000, ring_capacity, asrc);
    let mut pool = CaptureBridgePool::new(&[slot_cfg], output_block_frames);
    let producer = pool.producer(0).expect("producer");

    let in_chunk = vec![[0.25_f32, -0.25_f32]; input_block_frames];
    let mut out_main = vec![[0.0_f32; 2]; output_block_frames];
    let mut out_mon = vec![[0.0_f32; 2]; output_block_frames];

    // Prime the ring to match startup before steady-state callbacks.
    if consumer_first {
        // Consumer reads `output_block_frames` first, leaving `target_fill_frames`.
        let prime_blocks = (asrc.target_fill_frames + output_block_frames) / input_block_frames;
        for _ in 0..prime_blocks {
            producer.push_stereo_frames(&in_chunk);
        }
    } else {
        producer.push_stereo_frames(&vec![[0.25_f32, -0.25_f32]; asrc.target_fill_frames]);
    }

    let chunks_per_output = output_block_frames / input_block_frames;
    for _ in 0..2000 {
        if consumer_first {
            pool.process_graph_block(
                &mut graph,
                &mut [&mut out_main],
                &mut out_mon,
                output_block_frames,
            );
            for _ in 0..chunks_per_output {
                producer.push_stereo_frames(&in_chunk);
            }
        } else {
            for _ in 0..chunks_per_output {
                producer.push_stereo_frames(&in_chunk);
            }
            pool.process_graph_block(
                &mut graph,
                &mut [&mut out_main],
                &mut out_mon,
                output_block_frames,
            );
        }
    }

    pool.xrun_count()
}

#[test]
fn adr0123_a1_buf_512_asrc_simulation_zero_xruns() {
    assert_eq!(
        run_buf512_asrc_simulation(true),
        0,
        "consumer_first = true must have 0 xruns over 2000 blocks"
    );
    assert_eq!(
        run_buf512_asrc_simulation(false),
        0,
        "consumer_first = false must have 0 xruns over 2000 blocks"
    );
}

#[test]
fn adr0123_i4_a2_voice_conversion_low_latency_fft_256() {
    // Backward compatibility: TOML without latency_mode deserializes to Standard.
    let parsed_default: VoiceConversionParams = toml::from_str("").expect("toml default");
    assert_eq!(
        parsed_default.latency_mode,
        VoiceConversionLatencyMode::Standard
    );

    let mut params_map = BTreeMap::new();
    params_map.insert(
        "latency_mode".to_string(),
        toml::Value::String("low_latency".to_string()),
    );
    let mut vc = VoiceConversionProcessor::from_params(&params_map, 48_000);
    assert_eq!(vc.fft_size(), 256);
    assert_eq!(vc.hop_size(), 64);
    assert_eq!(vc.latency_samples(), 256);
    assert!((vc.latency_ms() - (256.0 * 1000.0 / 48_000.0)).abs() < 1e-4);

    vc.set_param(GraphNodeParamKey::PitchSemitones, 4.0);
    vc.set_param(GraphNodeParamKey::FormantShiftSt, 2.0);
    vc.set_param(GraphNodeParamKey::MixPct, 100.0);

    let mut in_block = [[0.0_f32; 2]; 512];
    let mut out_block = [[0.0_f32; 2]; 512];
    set_thread_counting(true);
    reset_thread_counters();
    for blk_idx in 0..8usize {
        for (i, frame) in in_block.iter_mut().enumerate() {
            let t = (blk_idx * 512 + i) as f32 / 48_000.0;
            let s = 0.25 * (TAU * 220.0 * t).sin();
            *frame = [s, s];
        }
        vc.process_block(&in_block, &mut out_block, true, false);
        for [l, r] in out_block {
            assert!(l.is_finite() && r.is_finite());
        }
    }
    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);
    assert_eq!(allocs, 0, "expected 0 audio-thread allocs");
    assert_eq!(deallocs, 0, "expected 0 audio-thread deallocs");

    // A2: Total algorithm + buffer latency at Buf = 512 (48 kHz)
    let full_duplex_low_lat = DeviceLatencyMetrics {
        actual_buffer_frames: 512,
        asrc_buffer_frames: 0,
        graph_latency_frames: vc.latency_samples() as u32,
        ..DeviceLatencyMetrics::default()
    };
    assert!((full_duplex_low_lat.total_latency_ms(48_000) - 16.0).abs() < 1e-4);

    let non_direct_no_vc = DeviceLatencyMetrics {
        actual_buffer_frames: 512,
        asrc_buffer_frames: 128,
        graph_latency_frames: 0,
        ..DeviceLatencyMetrics::default()
    };
    assert!(non_direct_no_vc.total_latency_ms(48_000) <= 13.34);
}
