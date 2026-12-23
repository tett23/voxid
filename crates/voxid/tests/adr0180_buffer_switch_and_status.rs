//! Integration and zero-allocation tests for ADR 0180:
//! buffer size switch crackling, `DEGRADED` misreporting, and latency metrics zeroing
//! (`I1`, `I2`, `I3`, `A1`, `A2`).

#![cfg(not(target_arch = "wasm32"))]

mod common;

use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind,
    SendTap, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineError, RuntimeMode, commit_config_on_runtime_with_crossfade,
};
use voxid::io::{AudioIoDriver, DirectCallbackProcessor, IoClockMode, PlatformAudioIoDriver};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn physical_input(id: &str, uid: Option<&str>) -> InputDevice {
    InputDevice {
        id: id.to_string(),
        name: id.to_string(),
        enabled: true,
        source_kind: InputSourceKind::PhysicalDevice,
        app_selector: None,
        driver_device: uid.map(str::to_string),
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
    }
}

fn output_device(
    id: &str,
    kind: OutputTargetKind,
    uid: Option<&str>,
    monitor: bool,
) -> OutputDevice {
    OutputDevice {
        id: id.to_string(),
        name: id.to_string(),
        enabled: true,
        target_kind: kind,
        driver_device: uid.map(str::to_string),
        gain_db: 0.0,
        mute: false,
        monitor,
        eq: Default::default(),
    }
}

fn send_post(input_id: &str, output_id: &str) -> MixerSend {
    MixerSend {
        input_id: input_id.to_string(),
        output_id: output_id.to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    }
}

fn timer_fallback_config(buffer_frames: u32) -> VoxidConfig {
    let mut cfg = VoxidConfig {
        monitor_device: None,
        ..Default::default()
    };
    cfg.audio.buffer_frames = buffer_frames;
    cfg.outputs
        .push(output_device("virt", OutputTargetKind::Virtual, None, true));
    cfg
}

#[test]
fn adr0180_i1_set_block_frames_clamps_when_idle_and_rejects_while_running() {
    let mut driver = PlatformAudioIoDriver::new(512);
    common::isolate_driver(&mut driver);
    assert_eq!(driver.block_frames(), 512);
    assert_eq!(driver.stats().latency_metrics.actual_buffer_frames, 512);

    assert_eq!(driver.set_block_frames(64), Ok(()));
    assert_eq!(driver.block_frames(), 64);
    assert_eq!(driver.stats().latency_metrics.actual_buffer_frames, 64);

    assert_eq!(driver.set_block_frames(256), Ok(()));
    assert_eq!(driver.block_frames(), 256);
    assert_eq!(driver.stats().latency_metrics.actual_buffer_frames, 256);

    assert_eq!(driver.set_block_frames(1), Ok(()));
    assert_eq!(driver.block_frames(), 64);
    assert_eq!(driver.stats().latency_metrics.actual_buffer_frames, 64);

    assert_eq!(driver.set_block_frames(16384), Ok(()));
    assert_eq!(driver.block_frames(), 4096);
    assert_eq!(driver.stats().latency_metrics.actual_buffer_frames, 4096);

    let cfg = timer_fallback_config(256);
    assert_eq!(driver.set_block_frames(256), Ok(()));
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let graph = rt.take_graph().unwrap();
    driver
        .start_timer_fallback(graph, &cfg)
        .map_err(|(_, err)| err)
        .expect("start timer fallback");

    assert_eq!(
        driver.set_block_frames(512),
        Err(EngineError::AlreadyRunning)
    );
    assert_eq!(driver.block_frames(), 256);
    assert_eq!(driver.stats().latency_metrics.actual_buffer_frames, 256);

    let _ = driver.stop();
}

#[test]
fn adr0180_i2_a1_commit_config_updates_driver_block_frames_across_sizes() {
    let initial_cfg = timer_fallback_config(512);
    let mut rt =
        AudioEngineRuntime::new_in_process(initial_cfg.clone(), RuntimeMode::HeadlessDaemon)
            .unwrap();
    let mut driver = PlatformAudioIoDriver::new(512);
    common::isolate_driver(&mut driver);
    let graph = rt.take_graph().unwrap();
    driver
        .start_timer_fallback(graph, &initial_cfg)
        .map_err(|(_, err)| err)
        .expect("start initial timer fallback");

    for target in [256_u32, 128, 64, 1024, 512] {
        let desired = timer_fallback_config(target);
        commit_config_on_runtime_with_crossfade(&mut rt, desired.clone(), Some(&mut driver), None)
            .expect("commit config with new buffer_frames");

        assert_eq!(
            driver.block_frames(),
            target as usize,
            "driver.block_frames must follow target {target}"
        );
        assert_eq!(
            driver.stats().latency_metrics.actual_buffer_frames,
            target,
            "driver latency_metrics.actual_buffer_frames must follow target {target}"
        );

        let recovered = driver
            .stop()
            .expect("stop driver")
            .expect("recovered graph");
        assert_eq!(
            recovered.max_block_frames(),
            target as usize,
            "recovered graph.max_block_frames must match target {target}"
        );
        driver
            .start_timer_fallback(recovered, rt.config())
            .map_err(|(_, err)| err)
            .expect("restart timer fallback");
    }

    let _ = driver.stop();
}

#[test]
fn adr0180_i3_a2_direct_callback_processor_handles_smaller_graph_max_block_without_stale_tail() {
    let mut cfg = VoxidConfig {
        monitor_device: Some("out-dac-uid".to_string()),
        ..Default::default()
    };
    cfg.audio.buffer_frames = 512;
    cfg.inputs.push(physical_input("mic", Some("in-mic-uid")));
    cfg.outputs
        .push(output_device("main", OutputTargetKind::Virtual, None, true));
    cfg.sends.push(send_post("mic", "main"));

    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph = rt.take_graph().unwrap();
    graph.set_max_block_frames(256);
    assert_eq!(graph.max_block_frames(), 256);

    let mut processor =
        DirectCallbackProcessor::from_config(graph, &cfg, 512, IoClockMode::OutputCallbackDirect);
    common::isolate_processor(&mut processor, &cfg);
    assert_eq!(processor.max_block_frames(), 512);

    let producer = processor.input_producer(0).unwrap();

    // Warm up one block outside allocation measurement, using a full 512-frame impulse block.
    let warmup: Vec<StereoFrame> = (0..512).map(|_| [0.1, -0.1]).collect();
    assert!(producer.push_stereo_frames(&warmup) >= 512);
    let mut interleaved = vec![0.99_f32; 512 * 2];
    let _ = processor.process_callback_interleaved(None, &mut interleaved);

    // Push 512 frames with distinct positive amplitudes in the first and second 256-frame halves
    // to verify chunk splitting consumes all 512 frames without dropping the second half.
    let mut input_frames: Vec<StereoFrame> = Vec::with_capacity(512);
    for _ in 0..256 {
        input_frames.push([0.25, -0.25]);
    }
    for _ in 0..256 {
        input_frames.push([0.5, -0.5]);
    }
    assert!(producer.push_stereo_frames(&input_frames) >= 512);

    // Pre-fill output with a sentinel value that must be completely overwritten.
    interleaved.fill(0.875);

    reset_thread_counters();
    set_thread_counting(true);
    let processed = processor.process_callback_interleaved(None, &mut interleaved);
    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "process_callback_interleaved must not allocate on RT path"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "process_callback_interleaved must not deallocate on RT path"
    );
    assert_eq!(
        processed, 512,
        "all 512 frames must be processed across 256-frame chunks"
    );

    // Verify no sentinel values remain anywhere in 0..512 and both halves carry valid signal.
    for frame in 0..512 {
        let l = interleaved[frame * 2];
        let r = interleaved[frame * 2 + 1];
        assert!(
            l.is_finite() && r.is_finite(),
            "frame {frame} must be finite, got ({l}, {r})"
        );
        assert!(
            (l - 0.875).abs() > 1e-4 && (r - 0.875).abs() > 1e-4,
            "frame {frame} retained stale sentinel ({l}, {r})"
        );
        assert!(
            l.abs() > 0.05 && r.abs() > 0.05,
            "frame {frame} must carry valid audio signal, got ({l}, {r})"
        );
    }

    // Second half must reflect the 0.5 input amplitude rather than zero or stale tail.
    let first_half_peak = interleaved[..256 * 2]
        .iter()
        .copied()
        .fold(0.0_f32, |acc, s| acc.max(s.abs()));
    let second_half_peak = interleaved[256 * 2..]
        .iter()
        .copied()
        .fold(0.0_f32, |acc, s| acc.max(s.abs()));
    assert!(
        second_half_peak > first_half_peak + 0.1,
        "second half must contain the 0.5 chunk (not dropped/stale): first_peak={first_half_peak}, second_peak={second_half_peak}"
    );
}
