mod common;

use voxid::backend::SAMPLE_RATE_HZ;
use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    AudioSettings, CaptureBlockPolicy, InputDevice, InputSourceKind, OutputDevice, VoxidConfig,
};
use voxid::engine::smoothing::{RING_BOUNDARY_FADE_MS, ring_boundary_fade_frames_for_rate};
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::io::{
    CaptureStreamLatencyReport, build_asrc_slot_configs_for_policy,
    capture_block_frames_for_policy, capture_latency_warnings,
};
use voxid::ui_state::DeviceLatencyMetrics;

#[test]
fn adr0188_i3_smoothing_boundary_fade_frames() {
    assert!((RING_BOUNDARY_FADE_MS - 3.0).abs() < f32::EPSILON);
    assert_eq!(ring_boundary_fade_frames_for_rate(48_000), 144);
    assert_eq!(ring_boundary_fade_frames_for_rate(0), 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0188_i2_a2_capture_latency_report_warns_on_mismatch_and_short_cycle() {
    // 1. Default policy is MatchOutput (ADR 0203) with output block_frames = 512.
    let mut driver = PlatformAudioIoDriver::new(512);
    common::isolate_driver(&mut driver);
    assert_eq!(driver.capture_actual_buffer_frames(), 0);
    assert!(driver.capture_stream_metrics().is_empty());

    // actual = 512 != requested = 128 -> mismatch warning only (not shorter than 512).
    let report_mismatch = CaptureStreamLatencyReport {
        input_id: "sys-audio".to_string(),
        source_kind: InputSourceKind::SystemAudio,
        requested_buffer_frames: 128,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 512,
            device_latency_frames: 48,
            safety_offset_frames: 16,
            ..Default::default()
        },
    };
    driver.record_capture_stream_metrics(report_mismatch.clone());
    assert_eq!(driver.capture_stream_metrics(), &[report_mismatch]);
    assert_eq!(driver.capture_actual_buffer_frames(), 512);

    let w1 = driver.take_warnings();
    assert_eq!(w1.len(), 1, "expected only mismatch warning, got {w1:?}");
    assert!(w1[0].contains("sys-audio"), "missing input id: {}", w1[0]);
    assert!(
        w1[0].contains("requested_buffer_frames"),
        "missing requested token: {}",
        w1[0]
    );
    assert!(w1[0].contains("128"), "missing requested value: {}", w1[0]);
    assert!(
        w1[0].contains("actual_buffer_frames"),
        "missing actual token: {}",
        w1[0]
    );
    assert!(w1[0].contains("512"), "missing actual value: {}", w1[0]);

    // actual = 128 == requested = 128, < output 512 -> Decoupled128 short-cycle warning.
    let report_short = CaptureStreamLatencyReport {
        input_id: "app-audio".to_string(),
        source_kind: InputSourceKind::Application,
        requested_buffer_frames: 128,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 128,
            device_latency_frames: 24,
            safety_offset_frames: 12,
            ..Default::default()
        },
    };
    driver.record_capture_stream_metrics(report_short.clone());
    assert_eq!(driver.capture_stream_metrics().len(), 2);
    assert_eq!(driver.capture_actual_buffer_frames(), 512);
    assert!(
        driver.take_warnings().is_empty(),
        "default MatchOutput policy must not emit Decoupled128 short-cycle warning"
    );

    let w2 = capture_latency_warnings(&report_short, 512, CaptureBlockPolicy::Decoupled128);
    assert_eq!(w2.len(), 1, "expected only short-cycle warning, got {w2:?}");
    assert!(w2[0].contains("app-audio"), "missing input id: {}", w2[0]);
    assert!(
        w2[0].contains("actual_buffer_frames"),
        "missing actual token: {}",
        w2[0]
    );
    assert!(w2[0].contains("128"), "missing actual value: {}", w2[0]);
    assert!(
        w2[0].contains("block_frames"),
        "missing block_frames token: {}",
        w2[0]
    );
    assert!(
        w2[0].contains("512"),
        "missing block_frames value: {}",
        w2[0]
    );
    assert!(
        w2[0].contains("capture_block_policy = \"match_output\""),
        "missing match_output suggestion: {}",
        w2[0]
    );

    // MatchOutput with actual = 128, requested = 512, output = 512 -> mismatch warning ONLY (no condition 2).
    let match_report = CaptureStreamLatencyReport {
        input_id: "sys-match".to_string(),
        source_kind: InputSourceKind::SystemAudio,
        requested_buffer_frames: 512,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 128,
            device_latency_frames: 32,
            safety_offset_frames: 8,
            ..Default::default()
        },
    };
    let w3 = capture_latency_warnings(&match_report, 512, CaptureBlockPolicy::MatchOutput);
    assert_eq!(
        w3.len(),
        1,
        "MatchOutput must only warn on mismatch, not short-cycle: {w3:?}"
    );
    assert!(w3[0].contains("sys-match"));
    assert!(w3[0].contains("requested_buffer_frames"));
    assert!(w3[0].contains("actual_buffer_frames"));
    assert!(!w3[0].contains("capture_block_policy = \"match_output\""));

    // Verify stop() clears capture_stream_metrics even when starting via TimerFallback.
    let mut cfg = VoxidConfig {
        audio: AudioSettings {
            sample_rate: SAMPLE_RATE_HZ,
            buffer_frames: 512,
            capture_block_policy: CaptureBlockPolicy::MatchOutput,
        },
        ..VoxidConfig::default()
    };
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    let (_tx, rx) =
        voxid::engine::EngineCommandQueue::new(voxid::engine::DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = voxid::ui_state::WaveformRing::new(16);
    let graph = voxid::engine::AudioGraph::from_config(&cfg, rx, wf_tx).expect("graph");
    #[cfg(unix)]
    driver.set_virtual_slots(voxid::engine::VirtualSlotTable::default().assign(&cfg));
    driver
        .start_timer_fallback(graph, &cfg)
        .map_err(|(_, err)| err)
        .expect("timer fallback start");
    assert!(driver.capture_stream_metrics().is_empty());
    driver.record_capture_stream_metrics(match_report);
    assert_eq!(driver.capture_actual_buffer_frames(), 128);
    assert_eq!(driver.take_warnings().len(), 1);
    let _ = driver.stop().expect("stop");
    assert!(driver.capture_stream_metrics().is_empty());
    assert_eq!(driver.capture_actual_buffer_frames(), 0);

    // Verify MacOsProcessTapStream field storage and MacOsCaptureStream::ProcessTap accessors.
    #[cfg(target_os = "macos")]
    {
        let expected = DeviceLatencyMetrics {
            actual_buffer_frames: 256,
            device_latency_frames: 64,
            safety_offset_frames: 16,
            ..Default::default()
        };
        let (metrics, actual, dev_latency) =
            voxid::io_macos::mac_os_process_tap_stream_metrics_for_test(expected, Some(128));
        assert_eq!(metrics, expected);
        assert_eq!(actual, 256);
        assert_eq!(dev_latency, 64);
    }
}

#[test]
fn adr0188_i4_a4_capture_block_policy_toml_compat_and_match_output_asrc() {
    // ADR 0203 changed omitted capture_block_policy default to MatchOutput.
    let toml_omitted = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 512
"#;
    let parsed_omitted: VoxidConfig = toml::from_str(toml_omitted).expect("parse omitted policy");
    assert_eq!(
        parsed_omitted.audio.capture_block_policy,
        CaptureBlockPolicy::MatchOutput
    );

    // Explicit decoupled128 parses as Decoupled128 for backward compatibility.
    let toml_decoupled = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 512
capture_block_policy = "decoupled128"
"#;
    let parsed_decoupled: VoxidConfig =
        toml::from_str(toml_decoupled).expect("parse decoupled128 policy");
    assert_eq!(
        parsed_decoupled.audio.capture_block_policy,
        CaptureBlockPolicy::Decoupled128
    );

    // Explicit match_output parses as MatchOutput.
    let toml_match = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 512
capture_block_policy = "match_output"
"#;
    let parsed_match: VoxidConfig = toml::from_str(toml_match).expect("parse match_output policy");
    assert_eq!(
        parsed_match.audio.capture_block_policy,
        CaptureBlockPolicy::MatchOutput
    );

    // Block size helpers.
    assert_eq!(
        capture_block_frames_for_policy(512, CaptureBlockPolicy::Decoupled128),
        128
    );
    assert_eq!(
        capture_block_frames_for_policy(512, CaptureBlockPolicy::MatchOutput),
        512
    );
    assert_eq!(
        capture_block_frames_for_policy(32, CaptureBlockPolicy::MatchOutput),
        64
    );
    assert_eq!(
        capture_block_frames_for_policy(8192, CaptureBlockPolicy::MatchOutput),
        4096
    );

    // Matched ASRC config for 512 / 512 / 8192.
    let asrc = AsrcConfig::for_matched_io_block_frames(512, 512, 8192);
    assert_eq!(asrc.target_fill_frames, 512);
    assert!(asrc.high_watermark_frames >= 2048);
    assert_eq!(asrc.sawtooth_offset_frames, 0);

    // build_asrc_slot_configs_for_policy wires MatchOutput vs Decoupled128.
    let mut cfg = parsed_match;
    cfg.inputs.push(InputDevice::new("sys", "System"));
    let matched_slots =
        build_asrc_slot_configs_for_policy(&cfg, 512, false, CaptureBlockPolicy::MatchOutput);
    assert_eq!(matched_slots[0].asrc.target_fill_frames, 512);
    let decoupled_slots =
        build_asrc_slot_configs_for_policy(&cfg, 512, false, CaptureBlockPolicy::Decoupled128);
    assert_eq!(decoupled_slots[0].asrc.target_fill_frames, 128);

    // 2,000-block ASRC simulation with both consumer_first orders must have 0 xruns.
    for consumer_first in [true, false] {
        let block = 512;
        let cap = 8192;
        let asrc_cfg = AsrcConfig::for_matched_io_block_frames(block, block, cap);
        let mut sim_cfg = VoxidConfig {
            audio: AudioSettings {
                sample_rate: SAMPLE_RATE_HZ,
                buffer_frames: block as u32,
                capture_block_policy: CaptureBlockPolicy::MatchOutput,
            },
            ..VoxidConfig::default()
        };
        sim_cfg.inputs.push(InputDevice::new("sys", "System"));
        sim_cfg.outputs.push(OutputDevice::new("main", "Main"));
        let (_tx, rx) =
            voxid::engine::EngineCommandQueue::new(voxid::engine::DEFAULT_COMMAND_QUEUE_CAPACITY);
        let (wf_tx, _wf_rx) = voxid::ui_state::WaveformRing::new(16);
        let mut graph = voxid::engine::AudioGraph::from_config(&sim_cfg, rx, wf_tx).expect("graph");

        let slot_cfg = CaptureSlotConfig::with_asrc("sys", SAMPLE_RATE_HZ, cap, asrc_cfg)
            .with_enabled(true)
            .with_startup_fade(false)
            .with_prime_wait(false);
        let mut pool = CaptureBridgePool::new(&[slot_cfg], block);
        let mut producer = pool.producer(0).expect("producer");
        producer.set_source_sample_rate_hz(SAMPLE_RATE_HZ);
        let input = vec![0.25_f32; block * 2];
        let mut out_main = vec![[0.0_f32; 2]; block];
        let mut out_mon = vec![[0.0_f32; 2]; block];

        // Prime target fill so consumer_first = true does not underrun on tick 0.
        let prime_blocks = if consumer_first { 2 } else { 1 };
        for _ in 0..prime_blocks {
            assert!(producer.push_interleaved_frames(&input, 2) >= block);
        }
        for _ in 0..2000 {
            if consumer_first {
                pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block);
                let _ = producer.push_interleaved_frames(&input, 2);
            } else {
                let _ = producer.push_interleaved_frames(&input, 2);
                pool.process_graph_block(&mut graph, &mut [&mut out_main], &mut out_mon, block);
            }
        }
        assert_eq!(
            pool.xrun_count(),
            0,
            "expected 0 xruns for MatchOutput 512/512 (consumer_first={consumer_first})"
        );
    }
}
