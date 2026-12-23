//! Integration and zero-allocation tests for ADR 0022:
//! callback-driven low-latency audio I/O (I1..I5, A1..A3).

mod common;

use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind,
    SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::io::{DirectCallbackProcessor, IoClockMode, select_clock_mode};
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

#[test]
fn adr0022_i1_i5_a1_a2_direct_callback_drives_graph_without_sleep_or_alloc() {
    let mut cfg = VoxidConfig {
        monitor_device: Some("out-dac-uid".to_string()),
        ..Default::default()
    };
    cfg.inputs.push(physical_input("mic", Some("in-mic-uid")));
    cfg.outputs
        .push(output_device("main", OutputTargetKind::Virtual, None, true));
    cfg.sends.push(send_post("mic", "main"));

    assert_eq!(select_clock_mode(&cfg), IoClockMode::OutputCallbackDirect);

    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let graph = runtime.take_graph().unwrap();

    let mut processor =
        DirectCallbackProcessor::from_config(graph, &cfg, 128, IoClockMode::OutputCallbackDirect);
    common::isolate_processor(&mut processor, &cfg);
    assert!(!processor.uses_timer_thread());
    assert_eq!(processor.clock_mode(), IoClockMode::OutputCallbackDirect);

    let producer = processor.input_producer(0).unwrap();
    let input_frames: [StereoFrame; 128] = [[0.25, -0.25]; 128];
    assert!(producer.push_stereo_frames(&input_frames) >= 128);

    let mut master_out: [StereoFrame; 128] = [[0.0, 0.0]; 128];

    // Warm up one block outside measurement, then verify zero allocations/deallocations.
    let _ = processor.process_callback(None, &mut master_out);
    assert!(producer.push_stereo_frames(&input_frames) >= 128);

    reset_thread_counters();
    set_thread_counting(true);

    let processed = processor.process_callback(None, &mut master_out);

    set_thread_counting(false);

    assert_eq!(processed, 128);
    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);
    assert!(
        master_out
            .iter()
            .any(|&[l, r]| l.abs() > 0.1 && r.abs() > 0.1),
        "direct output callback must drive AudioGraph and produce audio"
    );
    assert_eq!(processor.callbacks_processed(), 2);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0022_i2_a1_virtual_only_uses_timer_fallback() {
    let mut cfg = VoxidConfig {
        monitor_device: None,
        ..Default::default()
    };
    cfg.inputs.push(InputDevice {
        id: "virt-in".to_string(),
        name: "Virtual In".to_string(),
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
    cfg.outputs.push(output_device(
        "virt-out",
        OutputTargetKind::Virtual,
        None,
        true,
    ));
    cfg.sends.push(send_post("virt-in", "virt-out"));

    assert_eq!(select_clock_mode(&cfg), IoClockMode::TimerFallback);

    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let graph = runtime.take_graph().unwrap();

    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    driver.start_with_config(graph, &cfg).unwrap();

    assert_eq!(driver.stats().clock_mode, IoClockMode::TimerFallback);
    assert!(driver.uses_timer_thread());

    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while std::time::Instant::now() < deadline && driver.stats().callbacks_processed < 1 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let stats = driver.stats();
    assert!(
        stats.callbacks_processed >= 1,
        "timer fallback must process blocks periodically"
    );

    let recovered = driver.stop().unwrap();
    assert!(recovered.is_some());
}

#[test]
fn adr0022_i3_i5_a1_a2_same_device_full_duplex_bypasses_input_ring_zero_alloc() {
    let mut cfg = VoxidConfig {
        monitor_device: Some("ur22-uid".to_string()),
        ..Default::default()
    };
    cfg.inputs.push(physical_input("mic", Some("ur22-uid")));
    cfg.outputs
        .push(output_device("main", OutputTargetKind::Virtual, None, true));
    cfg.sends.push(send_post("mic", "main"));

    assert_eq!(select_clock_mode(&cfg), IoClockMode::FullDuplexCallback);

    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let graph = runtime.take_graph().unwrap();

    let mut processor =
        DirectCallbackProcessor::from_config(graph, &cfg, 128, IoClockMode::FullDuplexCallback);
    common::isolate_processor(&mut processor, &cfg);
    assert!(!processor.uses_timer_thread());
    assert_eq!(processor.clock_mode(), IoClockMode::FullDuplexCallback);
    assert!(processor.is_direct_input_slot(0));

    // Do NOT push anything into input SPSC ring; supply direct_input synchronously.
    let direct_in: [StereoFrame; 128] = [[0.4, -0.4]; 128];
    let mut master_out: [StereoFrame; 128] = [[0.0, 0.0]; 128];

    // Warm up one block, then measure steady-state zero-alloc.
    let _ = processor.process_callback(Some(&direct_in), &mut master_out);

    reset_thread_counters();
    set_thread_counting(true);

    let processed = processor.process_callback(Some(&direct_in), &mut master_out);

    set_thread_counting(false);

    assert_eq!(processed, 128);
    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);
    assert!(
        master_out.iter().any(|&[l, r]| l > 0.2 && r < -0.2),
        "full-duplex callback must pass direct input without SPSC ring"
    );
}

#[test]
fn adr0022_i4_a1_mixed_same_and_async_inputs_merge_in_full_duplex() {
    let mut cfg = VoxidConfig {
        monitor_device: Some("ur22-uid".to_string()),
        ..Default::default()
    };
    cfg.inputs.push(physical_input("ur22-in", Some("ur22-uid")));
    cfg.inputs
        .push(physical_input("usb-mic", Some("other-mic-uid")));
    cfg.outputs
        .push(output_device("main", OutputTargetKind::Virtual, None, true));
    cfg.sends.push(send_post("ur22-in", "main"));
    cfg.sends.push(send_post("usb-mic", "main"));

    assert_eq!(select_clock_mode(&cfg), IoClockMode::FullDuplexCallback);

    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let graph = runtime.take_graph().unwrap();

    let mut processor =
        DirectCallbackProcessor::from_config(graph, &cfg, 128, IoClockMode::FullDuplexCallback);
    common::isolate_processor(&mut processor, &cfg);
    assert!(processor.is_direct_input_slot(0));
    assert!(!processor.is_direct_input_slot(1));

    let async_producer = processor.input_producer(1).unwrap();
    let async_in: [StereoFrame; 128] = [[0.2, 0.2]; 128];
    assert!(async_producer.push_stereo_frames(&async_in) >= 128);

    let direct_in: [StereoFrame; 128] = [[0.3, -0.1]; 128];
    let mut master_out: [StereoFrame; 128] = [[0.0, 0.0]; 128];

    // Run two blocks so SmoothedParam settles.
    let _ = processor.process_callback(Some(&direct_in), &mut master_out);
    assert!(async_producer.push_stereo_frames(&async_in) >= 128);
    let processed = processor.process_callback(Some(&direct_in), &mut master_out);
    assert_eq!(processed, 128);

    // Mixed output sums direct (0.3, -0.1) and async (0.2, 0.2) => (0.5, 0.1),
    // with unity center pan (1.0, 1.0).
    let expected_l = 0.5;
    let expected_r = 0.1;
    let last = master_out[127];
    assert!(
        (last[0] - expected_l).abs() < 0.05 && (last[1] - expected_r).abs() < 0.05,
        "expected mixed ~[{expected_l}, {expected_r}], got {last:?}"
    );
}

#[cfg(all(target_os = "macos", not(target_family = "wasm")))]
#[test]
fn adr0022_a3_macos_direct_and_full_duplex_stream_handles_missing_device() {
    let mut cfg = VoxidConfig {
        monitor_device: Some("non-existent-voxid-device-uid-99999".to_string()),
        ..Default::default()
    };
    cfg.outputs
        .push(output_device("main", OutputTargetKind::Virtual, None, true));

    let mut rt1 =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let proc1 = DirectCallbackProcessor::from_config(
        rt1.take_graph().unwrap(),
        &cfg,
        128,
        IoClockMode::OutputCallbackDirect,
    );
    let direct_res = voxid::io_macos::MacOsDirectOutputDriver::open(
        Some("non-existent-voxid-device-uid-99999"),
        proc1,
        128,
    );
    assert!(
        direct_res.is_err(),
        "missing device UID must return Err instead of panicking or falling back"
    );

    let mut rt2 =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let proc2 = DirectCallbackProcessor::from_config(
        rt2.take_graph().unwrap(),
        &cfg,
        128,
        IoClockMode::FullDuplexCallback,
    );
    let duplex_res = voxid::io_macos::MacOsFullDuplexStream::open(
        Some("non-existent-voxid-device-uid-99999"),
        proc2,
        128,
    );
    assert!(
        duplex_res.is_err(),
        "missing device UID must return Err for full-duplex stream"
    );
}
