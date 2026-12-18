use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use voxid::backend::SAMPLE_RATE_HZ;
#[cfg(target_os = "macos")]
use voxid::backend::ring::OwnedSharedRing;
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    InputSourceKind, MixerSend, NodeGroupConfig, NodePosition, OutputDevice, OutputTargetKind,
    SendTap, VoxidConfig,
};
use voxid::engine::smoothing::{
    DEFAULT_STARTUP_FADE_SAMPLES, STARTUP_FADE_MS, startup_fade_samples_for_rate,
};
use voxid::engine::{
    AudioEngineRuntime, CompiledAudioGraph, EngineCommand, GraphNodeParamKey, RuntimeMode,
    VoiceConversionProcessor,
};
use voxid::io::{DirectCallbackProcessor, IoClockMode, select_clock_plan_with_resolver};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const BLOCK_FRAMES: usize = 128;

fn make_passthrough_config(two_physical_outputs: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let mut inp = InputDevice::new("in-1", "Mic");
    inp.source_kind = InputSourceKind::PhysicalDevice;
    inp.enabled = true;
    cfg.inputs.push(inp);

    let mut out1 = OutputDevice::new("out-1", "Main");
    out1.target_kind = OutputTargetKind::PhysicalDevice;
    out1.enabled = true;
    out1.driver_device = Some("dev-1".to_string());
    cfg.outputs.push(out1);

    cfg.sends.push(MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    if two_physical_outputs {
        let mut out2 = OutputDevice::new("out-2", "Sub");
        out2.target_kind = OutputTargetKind::PhysicalDevice;
        out2.enabled = true;
        out2.driver_device = Some("dev-2".to_string());
        cfg.outputs.push(out2);
        cfg.sends.push(MixerSend {
            input_id: "in-1".to_string(),
            output_id: "out-2".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }

    cfg
}

#[test]
fn adr0134_a1_direct_callback_startup_fade_all_outputs() {
    let cfg = make_passthrough_config(true);
    let plan = select_clock_plan_with_resolver(&cfg, |_| Some("dev-1".to_string()));
    let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime")
        .into_graph();
    let mut proc_planar = DirectCallbackProcessor::from_plan(
        graph,
        &cfg,
        BLOCK_FRAMES,
        IoClockMode::FullDuplexCallback,
        &plan,
        Arc::new(AtomicU64::new(0)),
    );

    let extra_ring = proc_planar
        .extra_output_ring(1)
        .expect("extra output ring for bus 1");
    let direct_in = vec![[0.8_f32, 0.8_f32]; BLOCK_FRAMES];
    let mut master_out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut extra_buf = vec![0.0_f32; BLOCK_FRAMES * 2];

    let mut all_master = Vec::new();
    let mut all_extra = Vec::new();
    for _ in 0..10 {
        let _ = proc_planar.process_callback(Some(&direct_in), &mut master_out);
        all_master.extend_from_slice(&master_out);
        let read = extra_ring.as_view().read_frames(&mut extra_buf);
        for f in 0..read {
            all_extra.push([extra_buf[f * 2], extra_buf[f * 2 + 1]]);
        }
    }

    let expected_steady = 0.8 * std::f32::consts::FRAC_1_SQRT_2;
    assert_eq!(all_master[0], [0.0, 0.0], "master sample 0 must be 0.0");
    assert_eq!(all_extra[0], [0.0, 0.0], "extra ring sample 0 must be 0.0");
    assert!(
        (all_master[960][0] - expected_steady).abs() < 1e-3,
        "master must settle to {expected_steady} after 960 samples, got {}",
        all_master[960][0]
    );
    assert!(
        (all_extra[960][0] - expected_steady).abs() < 1e-3,
        "extra ring must settle to {expected_steady} after 960 samples, got {}",
        all_extra[960][0]
    );

    // Also verify process_callback_interleaved starts at 0.0 and reaches 0.8.
    let graph2 = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime2")
        .into_graph();
    let mut proc_interleaved = DirectCallbackProcessor::from_plan(
        graph2,
        &cfg,
        BLOCK_FRAMES,
        IoClockMode::FullDuplexCallback,
        &plan,
        Arc::new(AtomicU64::new(0)),
    );
    let mut out_interleaved = vec![0.0_f32; BLOCK_FRAMES * 2];
    let mut interleaved_samples = Vec::new();
    for _ in 0..10 {
        let _ =
            proc_interleaved.process_callback_interleaved(Some(&direct_in), &mut out_interleaved);
        interleaved_samples.extend_from_slice(&out_interleaved);
    }
    assert_eq!(interleaved_samples[0], 0.0);
    assert_eq!(interleaved_samples[1], 0.0);
    assert!(
        (interleaved_samples[960 * 2] - expected_steady).abs() < 1e-3,
        "interleaved must settle to {expected_steady} after 960 samples, got {}",
        interleaved_samples[960 * 2]
    );
}

#[test]
fn adr0134_a2_startup_fade_no_step_discontinuity_at_full_scale() {
    let cfg = make_passthrough_config(false);
    let plan = select_clock_plan_with_resolver(&cfg, |_| Some("dev-1".to_string()));
    let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime")
        .into_graph();
    let mut processor = DirectCallbackProcessor::from_plan(
        graph,
        &cfg,
        BLOCK_FRAMES,
        IoClockMode::FullDuplexCallback,
        &plan,
        Arc::new(AtomicU64::new(0)),
    );

    let direct_in = vec![[0.8_f32, 0.8_f32]; BLOCK_FRAMES];
    let mut master_out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut recorded = Vec::with_capacity(960);
    for _ in 0..8 {
        let _ = processor.process_callback(Some(&direct_in), &mut master_out);
        recorded.extend_from_slice(&master_out);
    }

    let mut max_diff = 0.0_f32;
    for i in 1..960 {
        let dl = (recorded[i][0] - recorded[i - 1][0]).abs();
        let dr = (recorded[i][1] - recorded[i - 1][1]).abs();
        max_diff = max_diff.max(dl).max(dr);
    }
    assert!(
        max_diff < 0.005,
        "startup fade max step diff {max_diff} exceeds threshold"
    );
}

#[test]
fn adr0134_a3_capture_producer_initial_frames_fade_in() {
    let slot_cfg = voxid::capture::CaptureSlotConfig::with_asrc(
        "in-1",
        SAMPLE_RATE_HZ,
        4096,
        voxid::capture::AsrcConfig {
            enabled: false,
            ..voxid::capture::AsrcConfig::for_block_frames(BLOCK_FRAMES, 4096)
        },
    )
    .with_startup_fade(true);
    let mut pool = voxid::capture::CaptureBridgePool::new(&[slot_cfg], BLOCK_FRAMES);
    let producer = pool.producer(0).expect("producer");
    let frames = vec![[0.8_f32, 0.8_f32]; 1024];
    let written = producer.push_stereo_frames(&frames);
    assert_eq!(written, 1024);

    // Consume through a passthrough AudioGraph (settled past its own startup fade first).
    let cfg = make_passthrough_config(false);
    let mut graph = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon)
        .expect("runtime")
        .into_graph();
    let silence = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut mon = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    for _ in 0..10 {
        let _ = graph.process_block(&[&silence], &mut [&mut out], &mut mon, BLOCK_FRAMES);
    }

    // Now consume from pool (which has 1024 frames ready).
    let mut recorded = Vec::with_capacity(24 * BLOCK_FRAMES);
    for _ in 0..8 {
        let _ = pool.process_graph_block(&mut graph, &mut [&mut out], &mut mon, BLOCK_FRAMES);
        recorded.extend_from_slice(&out);
    }

    let expected_steady = 0.8 * std::f32::consts::FRAC_1_SQRT_2;
    assert_eq!(recorded[0], [0.0, 0.0], "captured sample 0 must be 0.0");
    assert!(
        (recorded[960][0] - expected_steady).abs() < 1e-2,
        "captured signal must ramp toward {expected_steady} by sample 960, got {}",
        recorded[960][0]
    );
}

#[test]
fn adr0134_a4_startup_fade_samples_scaled_by_sample_rate() {
    assert!((STARTUP_FADE_MS - 20.0).abs() < f32::EPSILON);
    assert_eq!(DEFAULT_STARTUP_FADE_SAMPLES, 960);
    assert_eq!(startup_fade_samples_for_rate(44_100), 882);
    assert_eq!(startup_fade_samples_for_rate(48_000), 960);
    assert_eq!(startup_fade_samples_for_rate(96_000), 1920);
    assert!(startup_fade_samples_for_rate(1) >= 1);
}

#[test]
fn adr0134_a5_group_and_voice_conversion_unbypass_max_diff_and_peak_guard() {
    let mut cfg = make_passthrough_config(false);
    let vc_node = GraphNodeConfig {
        id: "vc-1".to_string(),
        kind: GraphNodeKind::VoiceConversion,
        label: Some("VC".to_string()),
        position: NodePosition { x: 200.0, y: 100.0 },
        enabled: true,
        bypass: true,
        device_id: None,
        params: [
            ("pitch_semitones".to_string(), toml::Value::Float(4.0)),
            ("formant_shift_st".to_string(), toml::Value::Float(1.5)),
            ("mix_pct".to_string(), toml::Value::Float(100.0)),
        ]
        .into_iter()
        .collect(),
    };
    let in_node = GraphNodeConfig {
        id: "n-in".to_string(),
        kind: GraphNodeKind::Input,
        label: Some("In".to_string()),
        position: NodePosition { x: 0.0, y: 100.0 },
        enabled: true,
        bypass: false,
        device_id: Some("in-1".to_string()),
        params: Default::default(),
    };
    let out_node = GraphNodeConfig {
        id: "n-out".to_string(),
        kind: GraphNodeKind::Output,
        label: Some("Out".to_string()),
        position: NodePosition { x: 400.0, y: 100.0 },
        enabled: true,
        bypass: false,
        device_id: Some("out-1".to_string()),
        params: Default::default(),
    };
    let group = NodeGroupConfig {
        id: "grp-1".to_string(),
        name: "Group".to_string(),
        position: NodePosition { x: 200.0, y: 100.0 },
        enabled: true,
        bypass: true,
        node_ids: vec!["vc-1".to_string()],
    };
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![in_node, vc_node, out_node],
        node_groups: vec![group],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "grp-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "grp-1".to_string(),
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

    let norm = cfg.normalized();
    let mut compiled = CompiledAudioGraph::compile(&norm, BLOCK_FRAMES).expect("compile");
    let mut input = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut output = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut phase = 0.0_f32;
    let inc = TAU * 220.0 / SAMPLE_RATE_HZ as f32;

    let mut fill_sine = |buf: &mut [StereoFrame], amp: f32| {
        for f in buf.iter_mut() {
            let s = amp * phase.sin();
            *f = [s, s];
            phase = (phase + inc) % TAU;
        }
    };

    // Start bypassed: run a few blocks.
    for _ in 0..4 {
        fill_sine(&mut input, 0.5);
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut output[..]];
        compiled.process_block(&[&input[..]], &mut out_slices, BLOCK_FRAMES);
    }

    let mut recorded = Vec::with_capacity(24 * BLOCK_FRAMES);

    set_thread_counting(true);
    reset_thread_counters();

    // Unbypass group (0) and VoiceConversion node (index 1 in topological order or group member).
    compiled.set_node_group_bypass(0, false);
    // Find vc-1 index via sorted order: n-in (0), grp-1 (group), n-out. Wait: compiled nodes are indexed by topological sort of nodes.
    // Let's toggle node 1 (vc-1) unbypass as well.
    compiled.set_node_bypass(1, false);

    for _ in 0..24 {
        fill_sine(&mut input, 0.5);
        let mut out_slices: [&mut [StereoFrame]; 1] = [&mut output[..]];
        compiled.process_block(&[&input[..]], &mut out_slices, BLOCK_FRAMES);
        recorded.extend_from_slice(&output);
    }

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);
    assert_eq!(allocs, 0, "group processing must not allocate");
    assert_eq!(deallocs, 0, "group processing must not deallocate");

    let mut max_diff = 0.0_f32;
    for i in 1..recorded.len() {
        let dl = (recorded[i][0] - recorded[i - 1][0]).abs();
        let dr = (recorded[i][1] - recorded[i - 1][1]).abs();
        max_diff = max_diff.max(dl).max(dr);
    }
    assert!(
        max_diff < 0.25,
        "group + VC unbypass max_diff {max_diff} exceeds threshold"
    );

    // Also test VoiceConversionProcessor peak guard on large transient input.
    let mut vc = VoiceConversionProcessor::new(SAMPLE_RATE_HZ);
    vc.set_param(GraphNodeParamKey::PitchSemitones, 7.0);
    vc.set_param(GraphNodeParamKey::MixPct, 100.0);
    let loud_in = vec![[3.5_f32, -3.5_f32]; BLOCK_FRAMES];
    let mut vc_out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut peak = 0.0_f32;
    for _ in 0..16 {
        vc.process_block(&loud_in, &mut vc_out, true, false);
        for &[l, r] in &vc_out {
            peak = peak.max(l.abs()).max(r.abs());
        }
    }
    assert!(
        peak <= 1.0001,
        "VoiceConversion peak guard must clamp output near [-1.0, 1.0], got {peak}"
    );
}

#[test]
fn adr0134_a6_stream_preserving_graph_swap_and_stop_fade() {
    let cfg = make_passthrough_config(false);
    let mut rt = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime");
    let mut graph = rt.take_graph().expect("graph");

    let input = vec![[0.8_f32, 0.8_f32]; BLOCK_FRAMES];
    let mut out = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    let mut mon = vec![[0.0_f32, 0.0_f32]; BLOCK_FRAMES];
    // Settle initial startup fade.
    for _ in 0..10 {
        let _ = graph.process_block(&[&input], &mut [&mut out], &mut mon, BLOCK_FRAMES);
    }
    let expected_steady = 0.8 * std::f32::consts::FRAC_1_SQRT_2;
    assert!((out[0][0] - expected_steady).abs() < 1e-3);

    // Send SwapCompiledGraph and verify 10 ms (480 samples) fade-in from 0.0.
    let compiled = CompiledAudioGraph::compile(&cfg.normalized(), BLOCK_FRAMES).expect("compile");
    rt.send_command(EngineCommand::SwapCompiledGraph(compiled))
        .expect("send swap");
    let mut swapped_samples = Vec::new();
    for _ in 0..5 {
        let _ = graph.process_block(&[&input], &mut [&mut out], &mut mon, BLOCK_FRAMES);
        swapped_samples.extend_from_slice(&out);
    }
    assert_eq!(swapped_samples[0], [0.0, 0.0], "swap sample 0 must be 0.0");
    assert!(
        swapped_samples[480][0] > 0.5,
        "swap must settle within 480 samples (10 ms), got {}",
        swapped_samples[480][0]
    );

    // Verify DirectCallbackProcessor stop fade-out settles to 0.0 over 10 ms.
    let plan = select_clock_plan_with_resolver(&cfg, |_| Some("dev-1".to_string()));
    let mut processor = DirectCallbackProcessor::from_plan(
        graph,
        &cfg,
        BLOCK_FRAMES,
        IoClockMode::FullDuplexCallback,
        &plan,
        Arc::new(AtomicU64::new(0)),
    );
    for _ in 0..10 {
        let _ = processor.process_callback(Some(&input), &mut out);
    }
    processor.begin_fade_out();
    let mut fade_out_samples = Vec::new();
    for _ in 0..5 {
        let _ = processor.process_callback(Some(&input), &mut out);
        fade_out_samples.extend_from_slice(&out);
    }
    assert!(processor.is_fade_out_settled());
    assert!(
        fade_out_samples[480][0].abs() < 1e-4,
        "stop fade-out must reach 0.0 within 480 samples, got {}",
        fade_out_samples[480][0]
    );
}

#[test]
fn adr0134_a7_capture_pool_burst_watermark_and_priming_fade_in() {
    let asrc = voxid::capture::AsrcConfig::for_io_block_frames(64, 64, 4096);
    assert!(
        asrc.high_watermark_frames > asrc.target_fill_frames + 512 * 2,
        "high_watermark_frames ({}) must exceed target_fill_frames ({}) + 1024",
        asrc.high_watermark_frames,
        asrc.target_fill_frames
    );

    let slot_cfg = voxid::capture::CaptureSlotConfig::with_asrc("in-1", SAMPLE_RATE_HZ, 4096, asrc)
        .with_prime_wait(true);
    let mut pool = voxid::capture::CaptureBridgePool::new(&[slot_cfg], 64);
    let producer = pool.producer(0).expect("producer");

    let cfg = make_passthrough_config(false);
    let mut graph = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon)
        .expect("runtime")
        .into_graph();
    let silence = vec![[0.0_f32, 0.0_f32]; 64];
    let mut out = vec![[0.0_f32, 0.0_f32]; 64];
    let mut mon = vec![[0.0_f32, 0.0_f32]; 64];
    for _ in 0..20 {
        let _ = graph.process_block(&[&silence], &mut [&mut out], &mut mon, 64);
    }

    // Push 64 frames (< target_fill_frames + 64 = 128): consume_slots must wait and output 0.0.
    let small = vec![[0.5_f32, 0.5_f32]; 64];
    let _ = producer.push_stereo_frames(&small);
    let _ = pool.process_graph_block(&mut graph, &mut [&mut out], &mut mon, 64);
    assert_eq!(out[0], [0.0, 0.0], "must wait for priming before reading");

    // Push a 512-frame burst: must NOT trigger discard_frames, and must fade in from 0.0.
    let burst = vec![[0.5_f32, 0.5_f32]; 512];
    let _ = producer.push_stereo_frames(&burst);
    let mut primed_samples = Vec::new();
    for _ in 0..9 {
        let _ = pool.process_graph_block(&mut graph, &mut [&mut out], &mut mon, 64);
        primed_samples.extend_from_slice(&out);
    }
    assert_eq!(pool.xrun_count(), 0, "512-frame burst must not cause xruns");
    assert_eq!(
        primed_samples[0],
        [0.0, 0.0],
        "primed first sample must be 0.0"
    );
    assert!(
        primed_samples[480][0] > 0.15,
        "primed output must fade in from 0.0 over 10 ms, got {}",
        primed_samples[480][0]
    );

    // Also test MacOsOutputStream's PrimedOutputRingReader on macOS.
    #[cfg(target_os = "macos")]
    {
        let ring = Arc::new(OwnedSharedRing::new(4096));
        ring.reset(true);
        let mut reader = voxid::io_macos::PrimedOutputRingReader::new(Arc::clone(&ring));
        let mut dst = vec![0.0_f32; 128 * 2];

        // Below target_fill_frames + 128 (256): must output silence while waiting.
        let one_block = vec![0.6_f32; 128 * 2];
        assert_eq!(ring.as_view().write_frames(&one_block), 128);
        reader.read_interleaved(&mut dst);
        assert!(
            dst.iter().all(|&s| s == 0.0),
            "output reader must wait for prime"
        );

        // Supply enough frames to prime, then verify 10 ms fade-in from 0.0.
        for _ in 0..5 {
            let _ = ring.as_view().write_frames(&one_block);
        }
        let mut out_samples = Vec::new();
        for _ in 0..5 {
            reader.read_interleaved(&mut dst);
            out_samples.extend_from_slice(&dst);
        }
        assert_eq!(
            out_samples[0], 0.0,
            "output reader first sample must be 0.0"
        );
        assert!(
            out_samples[480 * 2] > 0.5,
            "output reader must fade in by 480 samples, got {}",
            out_samples[480 * 2]
        );
    }
}
