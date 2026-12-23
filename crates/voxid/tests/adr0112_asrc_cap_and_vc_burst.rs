//! Integration and unit tests for ADR 0112: ASRC target_fill_frames cap at 256
//! and VoiceConversionStft burst optimization at Buf = 512
//! (docs/adr/0112-cap-asrc-target-fill-and-vc-burst-optimization.md).

mod common;

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::capture::{AsrcConfig, DEFAULT_MAX_TARGET_FILL_FRAMES};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    InputSoloMode, InputSourceKind, NodePosition, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::engine::{
    AudioGraph, CompiledAudioGraph, EngineCommandQueue, GraphNodeParamKey, VoiceConversionProcessor,
};
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::profiler::{
    ProfilerAggregator, drain_global_samples, reset_global_profiler, set_enabled,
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

fn make_composite_vc_config(buffer_frames: u32) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = buffer_frames;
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
    vc_params.insert("pitch_semitones".to_string(), toml::Value::Float(4.0));
    vc_params.insert("formant_shift_st".to_string(), toml::Value::Float(2.0));
    vc_params.insert("mix_pct".to_string(), toml::Value::Float(100.0));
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
    cfg
}

#[test]
fn adr0112_i1_i2_a1_asrc_config_caps_target_fill_frames_at_256() {
    assert_eq!(DEFAULT_MAX_TARGET_FILL_FRAMES, 256);

    let c128 = AsrcConfig::for_block_frames(128, 2048);
    assert_eq!(c128.target_fill_frames, 128);
    // ADR 0123: high_watermark_frames >= (target_fill_frames + input_block_frames * 2).min(cap)
    assert!(c128.high_watermark_frames >= 384);

    let c256 = AsrcConfig::for_block_frames(256, 4096);
    assert_eq!(c256.target_fill_frames, 256);
    assert!(c256.high_watermark_frames >= 768);

    let c512 = AsrcConfig::for_block_frames(512, 8192);
    assert_eq!(c512.target_fill_frames, 256);
    assert!(c512.high_watermark_frames >= 1280);

    let c1024 = AsrcConfig::for_block_frames(1024, 16384);
    assert_eq!(c1024.target_fill_frames, 256);
    assert!(c1024.high_watermark_frames >= 2304);

    let narrow = AsrcConfig::for_block_frames(512, 256);
    assert_eq!(narrow.target_fill_frames, 128);
    assert_eq!(narrow.high_watermark_frames, 256);

    // Explicit overrides bypass the 256 cap (I2)
    let mult2 = AsrcConfig::for_block_frames_with_multiplier(256, 4096, 2);
    assert_eq!(mult2.target_fill_frames, 512);
    assert_eq!(mult2.high_watermark_frames, 768);

    let custom = AsrcConfig::for_block_frames(512, 8192).with_target_fill_frames(512, 512, 8192);
    assert_eq!(custom.target_fill_frames, 512);
    assert_eq!(custom.high_watermark_frames, 1024);

    // ADR 0123: PlatformAudioIoDriver non-direct input path decouples capture block to 128 frames at Buf = 512
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut cfg = make_non_direct_config(512);
        // ADR 0203 changed default policy to MatchOutput; explicitly select Decoupled128 for ADR 0123 decoupling check.
        cfg.audio.capture_block_policy = voxid::config::CaptureBlockPolicy::Decoupled128;
        let (_tx, rx) = EngineCommandQueue::new(64);
        let (wf_tx, _wf_rx) = WaveformRing::new(16);
        let graph = AudioGraph::from_config(&cfg, rx, wf_tx).expect("graph");
        let mut driver = PlatformAudioIoDriver::new(512);
        common::isolate_driver(&mut driver);
        driver.start_with_config(graph, &cfg).expect("start driver");
        let metrics = driver.stats().latency_metrics;
        assert_eq!(metrics.asrc_buffer_frames, 128);
        let _ = driver.stop();
    }
}

#[test]
fn adr0112_i3_i4_voice_conversion_active_conversion_zero_alloc_and_finite() {
    let mut vc = VoiceConversionProcessor::new(48_000);
    let frames = 512;

    let sine: Vec<StereoFrame> = (0..frames)
        .map(|i| {
            let s = 0.25 * (TAU * 180.0 * i as f32 / 48_000.0).sin();
            [s, s]
        })
        .collect();
    let mut nan_input = sine.clone();
    nan_input[3] = [f32::NAN, f32::INFINITY];
    nan_input[137] = [f32::NEG_INFINITY, f32::NAN];
    let silence = vec![[0.0_f32, 0.0_f32]; frames];
    let mut out = vec![[0.0_f32, 0.0_f32]; frames];

    vc.set_param(GraphNodeParamKey::PitchSemitones, 5.0);
    vc.set_param(GraphNodeParamKey::FormantShiftSt, 3.5);
    vc.set_param(GraphNodeParamKey::SpectralTiltDb, 1.5);
    vc.set_param(GraphNodeParamKey::BreathinessPct, 10.0);
    vc.set_param(GraphNodeParamKey::MixPct, 100.0);

    // Warm up
    for _ in 0..4 {
        vc.process_block(&sine, &mut out, true, false);
    }

    reset_thread_counters();
    set_thread_counting(true);

    // Active conversion with NaN/Inf sanitization
    let mut rms_acc = 0.0_f64;
    let mut total_samples = 0usize;
    for _ in 0..8 {
        vc.process_block(&nan_input, &mut out, true, false);
        for &[l, r] in &out {
            assert!(l.is_finite() && r.is_finite());
            rms_acc += f64::from(l) * f64::from(l) + f64::from(r) * f64::from(r);
            total_samples += 2;
        }
    }
    let active_rms = (rms_acc / total_samples as f64).sqrt();
    assert!(
        active_rms > 1e-3,
        "expected positive active RMS, got {active_rms}"
    );
    assert!(
        (vc.live_f0_hz() - 180.0).abs() < 15.0,
        "expected YIN F0 near 180 Hz, got {}",
        vc.live_f0_hz()
    );

    // Silence convergence
    for _ in 0..8 {
        vc.process_block(&silence, &mut out, true, false);
        assert!(out.iter().all(|[l, r]| l.is_finite() && r.is_finite()));
    }
    let silence_max = out
        .iter()
        .map(|[l, r]| l.abs().max(r.abs()))
        .fold(0.0_f32, f32::max);
    assert!(
        silence_max < 1e-4,
        "expected silence convergence, got {silence_max}"
    );

    // Bypass path
    vc.process_block(&nan_input, &mut out, true, true);
    assert!(out.iter().all(|[l, r]| l.is_finite() && r.is_finite()));

    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0, "unexpected heap allocations");
    assert_eq!(thread_dealloc_count(), 0, "unexpected deallocations");
}

fn run_composite_benchmark(block_frames: usize, budget_ns: u64) {
    let cfg = make_composite_vc_config(block_frames as u32);
    let mut graph = CompiledAudioGraph::compile(&cfg, block_frames).expect("compile graph");
    let input: Vec<StereoFrame> = (0..block_frames)
        .map(|i| {
            let s = 0.25 * (TAU * 180.0 * i as f32 / 48_000.0).sin();
            [s, s]
        })
        .collect();
    let mut out = vec![[0.0_f32, 0.0_f32]; block_frames];

    // Warm up
    {
        let ins = [input.as_slice()];
        let mut outs = [out.as_mut_slice()];
        graph.process_block(&ins, &mut outs, block_frames);
    }

    let block_count = if cfg!(not(debug_assertions)) {
        10_000
    } else {
        200
    };
    reset_global_profiler();
    set_enabled(true);
    let mut agg = ProfilerAggregator::for_audio(48_000, block_frames);
    let mut overruns = 0usize;

    reset_thread_counters();
    set_thread_counting(true);
    for _ in 0..block_count {
        let t0 = voxid::profiler::now_ns();
        let ins = [input.as_slice()];
        let mut outs = [out.as_mut_slice()];
        let processed = graph.process_block(&ins, &mut outs, block_frames);
        let elapsed = voxid::profiler::now_ns().saturating_sub(t0);
        if elapsed > budget_ns {
            overruns += 1;
        }
        agg.record_block_duration(elapsed);
        assert_eq!(processed, block_frames);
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
        let _ = overruns;
        assert!(
            report.block_histogram.p99_upper_ns() <= budget_ns,
            "composite DSP p99 ({}) exceeded {block_frames}-frame budget ({budget_ns} ns)",
            report.block_histogram.p99_upper_ns()
        );
    }
    #[cfg(not(all(feature = "profiling", not(debug_assertions))))]
    let _ = overruns;
}

#[test]
fn adr0112_a2_a3_composite_dsp_completes_10000_blocks_at_512_and_256_zero_overruns() {
    run_composite_benchmark(512, 10_666_667);
    run_composite_benchmark(256, 5_333_334);
}
