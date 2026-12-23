//! Integration and unit tests for ADR 0108: latency reduction, metrics,
//! profiler recording, and VoiceConversionStft CPU optimization
//! (docs/adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md).

mod common;

use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::sync::{Mutex, MutexGuard, PoisonError};

use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    InputSoloMode, InputSourceKind, NodePosition, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::engine::{
    AudioGraph, CompiledAudioGraph, EngineCommandQueue, GraphNodeParamKey, VoiceConversionProcessor,
};
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::io::{DirectCallbackProcessor, IoClockMode};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::profiler::{
    ProfilerAggregator, drain_global_samples, reset_global_profiler, set_enabled,
};
use voxid::ui_state::{AudioEngineStatus, DeviceLatencyMetrics, WaveformRing};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// Serializes the tests that reset, enable, or drain the process-wide profiler.
fn lock_profiler() -> MutexGuard<'static, ()> {
    static PROFILER: Mutex<()> = Mutex::new(());
    PROFILER.lock().unwrap_or_else(PoisonError::into_inner)
}

fn make_vc_graph_config(sample_rate: u32, buffer_frames: u32, delay_ms: f32) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = sample_rate;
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

    let mut vc_params = BTreeMap::new();
    vc_params.insert("pitch_semitones".to_string(), toml::Value::Float(5.0));
    vc_params.insert("formant_shift_st".to_string(), toml::Value::Float(3.5));
    vc_params.insert("breathiness_pct".to_string(), toml::Value::Float(10.0));
    vc_params.insert("spectral_tilt_db".to_string(), toml::Value::Float(1.5));

    let mut delay_params = BTreeMap::new();
    delay_params.insert(
        "delay_ms".to_string(),
        toml::Value::Float(f64::from(delay_ms)),
    );

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("In".to_string()),
                enabled: true,
                bypass: false,
                device_id: Some("mic".to_string()),
                position: NodePosition { x: 0.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-vc".to_string(),
                kind: GraphNodeKind::VoiceConversion,
                label: Some("VC".to_string()),
                enabled: true,
                bypass: false,
                device_id: None,
                position: NodePosition { x: 100.0, y: 0.0 },
                params: vc_params,
            },
            GraphNodeConfig {
                id: "n-delay".to_string(),
                kind: GraphNodeKind::Delay,
                label: Some("Delay".to_string()),
                enabled: delay_ms > 0.0,
                bypass: false,
                device_id: None,
                position: NodePosition { x: 200.0, y: 0.0 },
                params: delay_params,
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Out".to_string()),
                enabled: true,
                bypass: false,
                device_id: Some("main".to_string()),
                position: NodePosition { x: 300.0, y: 0.0 },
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
                    node_id: "n-vc".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-delay".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-delay".to_string(),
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
fn adr0108_i1_asrc_config_defaults_target_fill_frames_to_block_frames() {
    let normal = AsrcConfig::for_block_frames(256, 4096);
    assert_eq!(normal.target_fill_frames, 256);
    // ADR 0123: high_watermark_frames >= (target_fill_frames + input_block_frames * 2).min(cap)
    assert!(normal.high_watermark_frames >= 768);
    assert!(normal.target_fill_frames >= 1);
    assert!(normal.target_fill_frames <= normal.high_watermark_frames);
    assert!(normal.high_watermark_frames <= 4096);

    // Boundary case: ring_capacity_frames < 2 * block_frames
    let small_ring = AsrcConfig::for_block_frames(128, 128);
    assert_eq!(small_ring.target_fill_frames, 64);
    assert_eq!(small_ring.high_watermark_frames, 128);
    assert!(small_ring.target_fill_frames >= 1);
    assert!(small_ring.target_fill_frames <= small_ring.high_watermark_frames);

    // Configurable multiplier and frame override
    let mult2 = AsrcConfig::for_block_frames_with_multiplier(256, 4096, 2);
    assert_eq!(mult2.target_fill_frames, 512);
    assert_eq!(mult2.high_watermark_frames, 768);

    let custom = AsrcConfig::for_block_frames(256, 4096).with_target_fill_frames(384, 256, 4096);
    assert_eq!(custom.target_fill_frames, 384);
    assert_eq!(custom.high_watermark_frames, 640);
}

#[test]
fn adr0108_i2_i3_device_latency_metrics_sums_all_fields_and_detects_high_latency() {
    let zero = DeviceLatencyMetrics::default();
    assert!((zero.total_latency_ms(48_000) - 0.0).abs() < 1e-6);

    let full = DeviceLatencyMetrics {
        actual_buffer_frames: 256,
        device_latency_frames: 7680,
        safety_offset_frames: 0,
        graph_latency_frames: 512,
        input_device_latency_frames: 128,
        asrc_buffer_frames: 256,
    };
    let expected_ms = (8832.0_f64 * 1000.0 / 48_000.0) as f32;
    assert!(
        (full.total_latency_ms(48_000) - expected_ms).abs() < 1e-4,
        "got {}, expected {expected_ms}",
        full.total_latency_ms(48_000)
    );

    let at_threshold = DeviceLatencyMetrics {
        device_latency_frames: 480,
        ..Default::default()
    };
    assert!(!at_threshold.is_high_output_device_latency(48_000));

    let above_threshold = DeviceLatencyMetrics {
        device_latency_frames: 481,
        ..Default::default()
    };
    assert!(above_threshold.is_high_output_device_latency(48_000));

    // Backward-compatible TOML deserialization when new fields are omitted
    let legacy_toml = r#"
        running = true
        sample_rate_hz = 48000
        block_size_frames = 256
        estimated_latency_ms = 5.33
        [latency_metrics]
        actual_buffer_frames = 256
        device_latency_frames = 0
        safety_offset_frames = 0
        graph_latency_frames = 0
    "#;
    let decoded: AudioEngineStatus = toml::from_str(legacy_toml).expect("legacy toml");
    assert_eq!(decoded.latency_metrics.input_device_latency_frames, 0);
    assert_eq!(decoded.latency_metrics.asrc_buffer_frames, 0);
}

#[test]
fn adr0108_i4_voice_conversion_bypasses_silence_and_identity_zero_alloc() {
    let mut vc = VoiceConversionProcessor::new(48_000);
    let frames = 256;
    let silence = vec![[0.0_f32, 0.0_f32]; frames];
    let mut nan_input: Vec<StereoFrame> = (0..frames)
        .map(|i| {
            let s = 0.2 * (TAU * 180.0 * i as f32 / 48_000.0).sin();
            [s, s]
        })
        .collect();
    nan_input[5] = [f32::NAN, f32::INFINITY];
    nan_input[42] = [f32::NEG_INFINITY, f32::NAN];
    let mut out = vec![[0.0_f32, 0.0_f32]; frames];

    // Warm up
    vc.process_block(&nan_input, &mut out, true, false);

    reset_thread_counters();
    set_thread_counting(true);

    // 1. Silence bypass
    for _ in 0..8 {
        vc.process_block(&silence, &mut out, true, false);
        assert!(out.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
    }

    // 2. mix_pct = 0.0 bypass
    vc.set_param(GraphNodeParamKey::PitchSemitones, 5.0);
    vc.set_param(GraphNodeParamKey::MixPct, 0.0);
    for _ in 0..8 {
        vc.process_block(&nan_input, &mut out, true, false);
        assert!(out.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
    }

    // 3. Identity transform bypass (all transform params 0, mix 100)
    vc.set_param(GraphNodeParamKey::PitchSemitones, 0.0);
    vc.set_param(GraphNodeParamKey::MixPct, 100.0);
    for _ in 0..8 {
        vc.process_block(&nan_input, &mut out, true, false);
        assert!(out.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
    }

    // 4. Active transform with YIN decimation & skipped hops
    vc.set_param(GraphNodeParamKey::PitchSemitones, 5.0);
    vc.set_param(GraphNodeParamKey::FormantShiftSt, 3.5);
    for _ in 0..12 {
        vc.process_block(&nan_input, &mut out, true, false);
        assert!(out.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
    }

    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0, "unexpected heap allocations");
    assert_eq!(thread_dealloc_count(), 0, "unexpected deallocations");
}

#[test]
fn adr0108_i5_a4_direct_callback_processor_records_block_duration() {
    let _profiler = lock_profiler();
    let cfg = make_vc_graph_config(48_000, 256, 0.0);
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(64);
    let (wf_tx, _wf_rx) = WaveformRing::new(16);
    let graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");
    let mut proc =
        DirectCallbackProcessor::from_config(graph, &cfg, 256, IoClockMode::OutputCallbackDirect);
    common::isolate_processor(&mut proc, &cfg);

    reset_global_profiler();
    set_enabled(true);

    let input = vec![[0.1_f32, -0.1_f32]; 256];
    for _ in 0..10 {
        let processed = proc.process_single_chunk(Some(&input), 256);
        assert_eq!(processed, 256);
    }

    let mut agg = ProfilerAggregator::for_audio(48_000, 256);
    drain_global_samples(&mut agg);
    let report = agg.report(15);

    #[cfg(feature = "profiling")]
    assert_eq!(
        report.block_histogram.total_blocks, 10,
        "expected exactly 10 recorded blocks for 10 process_single_chunk calls"
    );
    #[cfg(not(feature = "profiling"))]
    assert_eq!(report.block_histogram.total_blocks, 0);

    set_enabled(false);
    reset_global_profiler();
}

#[test]
fn adr0108_a3_audio_graph_latency_and_asrc_buffer_frames_reflected() {
    let mut cfg_vc = make_vc_graph_config(48_000, 256, 0.0);
    // ADR 0203 changed default policy to MatchOutput; explicitly select Decoupled128 for ADR 0123 decoupling check.
    cfg_vc.audio.capture_block_policy = voxid::config::CaptureBlockPolicy::Decoupled128;
    let (_tx1, rx1) = EngineCommandQueue::new(64);
    let (wf_tx1, _wf_rx1) = WaveformRing::new(16);
    let graph_vc = AudioGraph::from_config(&cfg_vc, rx1, wf_tx1).expect("graph_vc");
    assert!(
        graph_vc.latency_frames() >= 512,
        "expected VoiceConversion graph latency >= 512, got {}",
        graph_vc.latency_frames()
    );

    let cfg_vc_delay = make_vc_graph_config(48_000, 256, 10.0);
    let (_tx2, rx2) = EngineCommandQueue::new(64);
    let (wf_tx2, _wf_rx2) = WaveformRing::new(16);
    let graph_vc_delay =
        AudioGraph::from_config(&cfg_vc_delay, rx2, wf_tx2).expect("graph_vc_delay");
    assert_eq!(graph_vc_delay.latency_frames(), 512 + 480);

    // Non-direct ASRC pool reflects 1 * block_frames
    let slot_cfg =
        CaptureSlotConfig::with_asrc("mic", 48_000, 4096, AsrcConfig::for_block_frames(256, 4096));
    let pool = CaptureBridgePool::new(&[slot_cfg], 256);
    assert_eq!(pool.asrc_buffer_frames(&[false]), 256);
    assert_eq!(pool.asrc_buffer_frames(&[true]), 0);

    // PlatformAudioIoDriver reflects graph_latency_frames and asrc_buffer_frames
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut driver = PlatformAudioIoDriver::new(256);
        common::isolate_driver(&mut driver);
        driver
            .start_with_config(graph_vc, &cfg_vc)
            .expect("start driver");
        let metrics = driver.stats().latency_metrics;
        assert!(metrics.graph_latency_frames >= 512);
        // ADR 0123: non-direct capture block is decoupled to 128 frames.
        assert_eq!(metrics.asrc_buffer_frames, 128);
        let _ = driver.stop();
    }
}

#[test]
fn adr0108_a5_composite_dsp_completes_blocks_at_256_frames_zero_alloc() {
    let _profiler = lock_profiler();
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 256;
    cfg.inputs.push(InputDevice {
        id: "mic".to_string(),
        name: "Mic".to_string(),
        enabled: true,
        source_kind: InputSourceKind::Virtual,
        app_selector: None,
        driver_device: None,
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

    let mut vc_params = BTreeMap::new();
    vc_params.insert("pitch_semitones".to_string(), toml::Value::Float(5.0));
    vc_params.insert("formant_shift_st".to_string(), toml::Value::Float(3.5));
    vc_params.insert("breathiness_pct".to_string(), toml::Value::Float(10.0));
    vc_params.insert("spectral_tilt_db".to_string(), toml::Value::Float(1.5));

    let node = |id: &str, kind: GraphNodeKind, dev: Option<&str>, params| GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: Some(id.to_string()),
        enabled: true,
        bypass: false,
        device_id: dev.map(str::to_string),
        position: NodePosition { x: 0.0, y: 0.0 },
        params,
    };
    let edge = |from: &str, to: &str| GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    };

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("in", GraphNodeKind::Input, Some("mic"), BTreeMap::new()),
            node("ns", GraphNodeKind::NoiseSuppressor, None, BTreeMap::new()),
            node("eq", GraphNodeKind::Equalizer, None, BTreeMap::new()),
            node("vc", GraphNodeKind::VoiceConversion, None, vc_params),
            node("comp", GraphNodeKind::Compressor, None, BTreeMap::new()),
            node("lim", GraphNodeKind::Limiter, None, BTreeMap::new()),
            node("out", GraphNodeKind::Output, Some("main"), BTreeMap::new()),
        ],
        edges: vec![
            edge("in", "ns"),
            edge("ns", "eq"),
            edge("eq", "vc"),
            edge("vc", "comp"),
            edge("comp", "lim"),
            edge("lim", "out"),
        ],
        node_groups: Vec::new(),
    });

    let mut graph = CompiledAudioGraph::compile(&cfg, 256).expect("compile composite graph");
    let input: Vec<StereoFrame> = (0..256)
        .map(|i| {
            let s = 0.25 * (TAU * 180.0 * i as f32 / 48_000.0).sin();
            [s, s]
        })
        .collect();
    let mut out = vec![[0.0_f32, 0.0_f32]; 256];

    // Warm up
    {
        let ins = [input.as_slice()];
        let mut outs = [out.as_mut_slice()];
        graph.process_block(&ins, &mut outs, 256);
    }

    let block_count = if cfg!(not(debug_assertions)) {
        10_000
    } else {
        200
    };
    reset_global_profiler();
    set_enabled(true);
    let mut agg = ProfilerAggregator::for_audio(48_000, 256);

    reset_thread_counters();
    set_thread_counting(true);
    for _ in 0..block_count {
        let t0 = voxid::profiler::now_ns();
        let ins = [input.as_slice()];
        let mut outs = [out.as_mut_slice()];
        let processed = graph.process_block(&ins, &mut outs, 256);
        let elapsed = voxid::profiler::now_ns().saturating_sub(t0);
        agg.record_block_duration(elapsed);
        assert_eq!(processed, 256);
        assert!(out.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
    }
    set_thread_counting(false);
    set_enabled(false);
    drain_global_samples(&mut agg);
    assert_eq!(thread_alloc_count(), 0, "composite DSP must not allocate");
    assert_eq!(
        thread_dealloc_count(),
        0,
        "composite DSP must not deallocate"
    );
    #[cfg(all(feature = "profiling", not(debug_assertions)))]
    {
        let report = agg.report(15);
        assert_eq!(report.block_histogram.total_blocks, 10_000);
        assert!(
            report.block_histogram.p99_upper_ns() <= 5_333_334,
            "composite DSP p99 ({}) exceeded 256-frame budget (5,333,334 ns)",
            report.block_histogram.p99_upper_ns()
        );
    }
}
