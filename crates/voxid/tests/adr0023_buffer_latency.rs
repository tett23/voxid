mod common;

use voxid::config::{AudioSettings, ValidationError, VoxidConfig};
#[cfg(not(target_arch = "wasm32"))]
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
use voxid::io::DeviceLatencyMetrics;
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::ui_state::AudioEngineStatus;

#[test]
fn adr0023_i1_a1_validates_power_of_two_buffer_frames_in_range() {
    let mut cfg = VoxidConfig::default();
    assert_eq!(cfg.audio.buffer_frames, 256);

    for valid in [64, 128, 256, 512, 1024, 2048, 4096] {
        cfg.audio.buffer_frames = valid;
        assert!(
            AudioSettings::is_valid_buffer_frames(valid),
            "{valid} should be valid"
        );
        assert_eq!(cfg.validate(), Ok(()), "{valid} should pass validate()");
    }

    for invalid in [0, 32, 63, 100, 5000, 8192] {
        cfg.audio.buffer_frames = invalid;
        assert!(
            !AudioSettings::is_valid_buffer_frames(invalid),
            "{invalid} should be invalid"
        );
        assert_eq!(
            cfg.validate(),
            Err(ValidationError::InvalidBufferFrames {
                buffer_frames: invalid
            }),
            "{invalid} should fail validate()"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0023_i2_a2_bridge_and_driver_respect_config_buffer_frames() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 64;
    cfg.validate().expect("64 frames is valid");

    let rt = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime init");
    let status = rt.status();
    assert_eq!(status.block_size_frames, 64);
    assert_eq!(status.latency_metrics.actual_buffer_frames, 64);

    let driver = PlatformAudioIoDriver::new(rt.config().audio.buffer_frames as usize);
    assert_eq!(driver.block_frames(), 64);
    assert_eq!(driver.stats().latency_metrics.actual_buffer_frames, 64);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0023_i3_a3_device_latency_metrics_clamps_and_handles_invalid_device() {
    let small = PlatformAudioIoDriver::new(32);
    assert_eq!(small.block_frames(), 64);
    let large = PlatformAudioIoDriver::new(16384);
    assert_eq!(large.block_frames(), 4096);

    // Simulated driver rounding/clamping: requested 64, device applied 128.
    let clamped_metrics = DeviceLatencyMetrics {
        actual_buffer_frames: 128,
        device_latency_frames: 0,
        safety_offset_frames: 0,
        graph_latency_frames: 0,
        ..Default::default()
    };
    assert_eq!(clamped_metrics.actual_buffer_frames, 128);

    #[cfg(target_os = "macos")]
    {
        let zero_dev = voxid::io_macos::configure_device_buffer_and_query_metrics(0, 64, false);
        assert_eq!(zero_dev.actual_buffer_frames, 64);
        assert_eq!(zero_dev.device_latency_frames, 0);
        assert_eq!(zero_dev.safety_offset_frames, 0);

        let invalid_dev =
            voxid::io_macos::configure_device_buffer_and_query_metrics(u32::MAX, 64, false);
        assert_eq!(invalid_dev.actual_buffer_frames, 64);
        assert_eq!(invalid_dev.device_latency_frames, 0);
        assert_eq!(invalid_dev.safety_offset_frames, 0);
    }
}

#[test]
fn adr0023_i4_a3_estimated_latency_ms_sums_device_safety_and_graph_frames() {
    let metrics = DeviceLatencyMetrics {
        actual_buffer_frames: 64,
        device_latency_frames: 48,
        safety_offset_frames: 16,
        graph_latency_frames: 0,
        ..Default::default()
    };
    let ms = metrics.total_latency_ms(48_000);
    let expected = (128.0_f64 * 1000.0 / 48_000.0) as f32;
    assert!(
        (ms - expected).abs() < 1e-4,
        "got {ms}, expected {expected}"
    );

    let with_graph = DeviceLatencyMetrics {
        graph_latency_frames: 32,
        ..metrics
    };
    let ms_graph = with_graph.total_latency_ms(48_000);
    let expected_graph = (160.0_f64 * 1000.0 / 48_000.0) as f32;
    assert!((ms_graph - expected_graph).abs() < 1e-4);

    let zero_sr = metrics.total_latency_ms(0);
    assert!(zero_sr.is_finite() && zero_sr >= 0.0);

    // Verify backward-compatible deserialization when latency_metrics is omitted.
    let legacy_toml = r#"
        running = true
        sample_rate_hz = 48000
        block_size_frames = 256
        estimated_latency_ms = 5.33
    "#;
    let decoded: AudioEngineStatus = toml::from_str(legacy_toml).expect("deserialize legacy");
    assert_eq!(decoded.latency_metrics, DeviceLatencyMetrics::default());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0023_i5_a2_buffer_size_change_reinitializes_outside_rt_thread() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 256;
    let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime init")
        .into_graph();

    let mut driver = PlatformAudioIoDriver::new(256);
    common::isolate_driver(&mut driver);
    driver.start_with_config(graph, &cfg).expect("start 256");
    let deadline_256 = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while std::time::Instant::now() < deadline_256 && driver.stats().callbacks_processed == 0 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let mut recovered = driver
        .stop()
        .expect("stop 256")
        .expect("recovered AudioGraph");
    recovered.set_max_block_frames(64);
    cfg.audio.buffer_frames = 64;

    let mut next_driver = PlatformAudioIoDriver::new(64);
    common::isolate_driver(&mut next_driver);
    next_driver
        .start_with_config(recovered, &cfg)
        .expect("start 64");
    assert_eq!(next_driver.block_frames(), 64);
    assert_eq!(next_driver.stats().latency_metrics.actual_buffer_frames, 64);
    let deadline_64 = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while std::time::Instant::now() < deadline_64 && next_driver.stats().callbacks_processed == 0 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(next_driver.stats().callbacks_processed > 0);
    let _ = next_driver.stop().expect("stop 64");
}

#[test]
fn adr0087_i2_a2_audio_graph_preallocates_max_buffer_frames_zero_realloc() {
    use std::collections::BTreeMap;
    use voxid::config::{
        AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
        InputDevice, MAX_BUFFER_FRAMES, NodePosition, OutputDevice, SeQueueConfig,
    };
    use voxid::engine::{AudioGraph, EngineCommandQueue};
    use voxid::ui_state::WaveformRing;

    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 64;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.se_queues.push(SeQueueConfig {
        id: "se0".to_string(),
        name: "SE 0".to_string(),
        max_queue_len: 8,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("mic".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("main".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 240.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "n-in".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "n-out".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }],
        node_groups: Vec::new(),
    });

    let (_, cmd_rx) = EngineCommandQueue::new(16);
    let (wf_tx, _) = WaveformRing::new(16);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph from_config");
    assert_eq!(graph.max_block_frames(), 64);

    let initial_snapshot = graph.work_buffer_capacities_and_ptrs();
    assert!(!initial_snapshot.is_empty());
    for &(cap, _) in &initial_snapshot {
        assert!(
            cap >= MAX_BUFFER_FRAMES as usize,
            "expected preallocated capacity >= {}, got {cap}",
            MAX_BUFFER_FRAMES
        );
    }

    for frames in [64_usize, 128, 512, 4096] {
        graph.set_max_block_frames(frames);
        assert_eq!(graph.max_block_frames(), frames);
        let in_buf = vec![[0.1_f32, -0.1_f32]; frames];
        let mut out_buf = vec![[0.0_f32, 0.0_f32]; frames];
        let mut monitor = vec![[0.0_f32, 0.0_f32]; frames];
        let inputs: [&[[f32; 2]]; 1] = [&in_buf];
        let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, &mut monitor, frames);

        let after_snapshot = graph.work_buffer_capacities_and_ptrs();
        assert_eq!(
            after_snapshot, initial_snapshot,
            "work buffer capacity or pointer changed for frames={frames}"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0087_i3_a3_start_with_config_recoverable_preserves_graph_on_missing_device() {
    use voxid::config::{InputDevice, OutputDevice};

    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.monitor_device = Some("nonexistent-voxid-output-device-uid-0087".to_string());

    let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime init")
        .into_graph();

    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    let err_res = driver.start_with_config_recoverable(graph, &cfg);
    match err_res {
        Err((recovered_graph, _err)) => {
            driver
                .start_timer_fallback(recovered_graph, &cfg)
                .map_err(|(_, e)| e)
                .expect("start_timer_fallback should succeed");
            std::thread::sleep(std::time::Duration::from_millis(30));
            assert!(driver.stats().callbacks_processed > 0);
            let _ = driver.stop().expect("stop timer fallback");
        }
        Ok(()) => {
            // On non-macOS targets where clock plan falls back to TimerFallback automatically,
            // verify the driver is running and can be stopped cleanly.
            #[cfg(target_os = "macos")]
            panic!("expected missing device UID to fail on macOS");
            #[cfg(not(target_os = "macos"))]
            {
                let _ = driver.stop().expect("stop");
            }
        }
    }
}
