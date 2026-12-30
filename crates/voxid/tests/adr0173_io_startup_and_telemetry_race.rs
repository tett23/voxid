#![cfg(all(unix, not(target_arch = "wasm32")))]

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
    SHM_ARENA_INPUT_SLOTS, ShmArena, VirtualDeviceSpec,
};
use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, RuntimeMode, TELEMETRY_SHM_CAPACITY, TelemetryShmReader, TelemetryShmWriter,
};
use voxid::io::{AudioIoDriver, IoClockMode, PlatformAudioIoDriver};
use voxid::ui_state::{ChannelId, WaveformBucket};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx173-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn make_bucket(channel: u32, seq: u64, clipped: bool) -> WaveformBucket {
    let v = (seq as f32) * 0.001;
    WaveformBucket {
        channel_id: ChannelId(channel),
        seq,
        peak_l_linear: v,
        peak_r_linear: v + 0.1,
        rms_l_linear: v * 0.5,
        rms_r_linear: v * 0.6,
        true_peak_dbtp: -6.0 + (seq % 10) as f32,
        lufs_momentary: -18.0 + (seq % 5) as f32,
        clipped,
    }
}

#[test]
fn adr0173_i1_i3_a2_start_with_config_and_fallback_handles_missing_and_running_driver() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    let mut out = OutputDevice::new("main", "Main");
    out.target_kind = OutputTargetKind::PhysicalDevice;
    out.driver_device = Some("nonexistent-voxid-output-device-uid-0173".to_string());
    out.enabled = true;
    cfg.outputs.push(out);
    cfg.monitor_device = Some("nonexistent-voxid-output-device-uid-0173".to_string());

    let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime init")
        .into_graph();

    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    let outcome = driver.start_with_config_and_fallback(graph, &cfg, "adr0173 startup");
    assert!(
        outcome.unrecovered_graph.is_none(),
        "fallback startup should recover into timer mode"
    );
    assert!(driver.is_running(), "driver must be running after startup");

    #[cfg(target_os = "macos")]
    {
        assert_eq!(
            driver.stats().clock_mode,
            IoClockMode::TimerFallback,
            "missing physical output UID must fall back to TimerFallback on macOS"
        );
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("adr0173 startup failed") && w.contains("timer mode")),
            "expected fallback warning, got {:?}",
            outcome.warnings
        );
    }

    // Calling start_with_config_and_fallback on an already-running driver must fail
    // both config startup and timer fallback, returning the AudioGraph intact.
    let graph2 = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime2 init")
        .into_graph();
    let outcome2 = driver.start_with_config_and_fallback(graph2, &cfg, "adr0173 duplicate");
    assert!(
        outcome2.unrecovered_graph.is_some(),
        "already-running driver must return unrecovered_graph"
    );
    assert!(
        outcome2
            .warnings
            .iter()
            .any(|w| w.contains("adr0173 duplicate failed")),
        "expected startup failure warning, got {:?}",
        outcome2.warnings
    );
    assert!(
        outcome2
            .warnings
            .iter()
            .any(|w| w.contains("adr0173 duplicate timer fallback failed")),
        "expected fallback failure warning, got {:?}",
        outcome2.warnings
    );

    let _ = driver.stop().expect("stop driver");
}

#[test]
fn adr0173_i2_i4_virtual_shm_arena_survives_restart_and_transfers_pcm() {
    let dir = temp_dir("shm-restart");
    let path = dir.join("voxid-shm-io-0173");
    let _ = fs::remove_file(&path);

    let mut backend = MacOsShmAudioBackend::open_file(&path).expect("open_file");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Virtual In".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add virtual in");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "Virtual Out".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add virtual out");

    let arena = Arc::new(ShmArena::open_existing_file(&path).expect("open existing arena"));

    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 128;
    let mut inp = InputDevice::new("in-virt", "Virtual In");
    inp.source_kind = InputSourceKind::Virtual;
    inp.enabled = true;
    cfg.inputs.push(inp);

    let mut out = OutputDevice::new("out-virt", "Virtual Out");
    out.target_kind = OutputTargetKind::Virtual;
    out.enabled = true;
    cfg.outputs.push(out);

    cfg.sends.push(MixerSend {
        input_id: "in-virt".to_string(),
        output_id: "out-virt".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    let graph = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime init")
        .into_graph();

    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    driver.set_virtual_shm_arena(Arc::clone(&arena));
    driver.set_virtual_slots(voxid::engine::VirtualSlotTable::default().assign(&cfg));
    assert!(
        driver
            .virtual_shm_arena()
            .is_some_and(|a| Arc::ptr_eq(a, &arena)),
        "arena must match before start"
    );

    let outcome = driver.start_with_config_and_fallback(graph, &cfg, "adr0173 virtual");
    assert!(outcome.unrecovered_graph.is_none());
    assert_eq!(driver.stats().clock_mode, IoClockMode::TimerFallback);

    let in_slot = arena.slot(0).expect("input slot 0");
    let out_slot = arena.slot(SHM_ARENA_INPUT_SLOTS).expect("output slot 0");
    let in_samples = vec![0.5_f32; 128 * 2];
    let mut out_samples = vec![0.0_f32; 128 * 2];
    let mut transferred = false;
    // The first use of CoreAudio in a process stops the timer thread after its first block, for
    // 0.1 to over 0.7 s on a busy machine. The limit is far above that and only ends a test that
    // would fail anyway.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !transferred && Instant::now() < deadline {
        let _ = in_slot.write_frames(&in_samples);
        std::thread::sleep(Duration::from_millis(5));
        let _ = out_slot.read_frames_or_silence(&mut out_samples);
        transferred = out_samples.iter().any(|&s| s.abs() > 1e-4);
    }
    assert!(
        transferred,
        "virtual-only config in TimerFallback must transfer non-zero PCM through virtual_shm_arena"
    );

    let recovered = driver
        .stop()
        .expect("stop driver")
        .expect("graph recovered from stop");
    assert!(
        driver
            .virtual_shm_arena()
            .is_some_and(|a| Arc::ptr_eq(a, &arena)),
        "arena must be preserved after stop"
    );

    let outcome2 = driver.start_with_config_and_fallback(recovered, &cfg, "adr0173 restart");
    assert!(outcome2.unrecovered_graph.is_none());
    assert!(
        driver
            .virtual_shm_arena()
            .is_some_and(|a| Arc::ptr_eq(a, &arena)),
        "arena must be preserved after restart"
    );

    let _ = driver.stop().expect("stop driver after restart");
    drop(arena);
    drop(backend);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0173_i5_a3_telemetry_drain_into_does_not_skip_concurrent_push() {
    let dir = temp_dir("shm-race");

    // 1. Concurrent push within capacity must not be skipped.
    let path = dir.join("telemetry-race.shm");
    let mut writer = TelemetryShmWriter::create_file(&path).expect("create telemetry file");
    let mut reader = TelemetryShmReader::open_file(&path).expect("open telemetry reader");

    let b0 = make_bucket(1, 0, false);
    assert_eq!(writer.push(b0), 0);

    let mut pushed_mid_drain = false;
    let mut batch1 = Vec::new();
    let count1 = reader.drain_into(|bucket| {
        batch1.push(bucket);
        if !pushed_mid_drain {
            pushed_mid_drain = true;
            assert_eq!(writer.push(make_bucket(1, 1, true)), 1);
        }
    });
    assert_eq!(count1, 1);
    assert_eq!(batch1, vec![b0]);
    assert_eq!(
        reader.last_seq(),
        1,
        "last_seq must stop at pre-push write_seq (1), not skip the concurrent bucket"
    );

    let mut batch2 = Vec::new();
    let count2 = reader.drain_into(|bucket| batch2.push(bucket));
    assert_eq!(count2, 1, "second drain must receive the concurrent push");
    assert_eq!(batch2.len(), 1);
    assert_eq!(batch2[0].seq, 1);
    assert!(batch2[0].clipped);
    assert_eq!(reader.last_seq(), 2);

    // 2. Concurrent overflow (exact capacity = 4096 and capacity + 1 = 4097) must not panic
    //    and must track the latest capacity window.
    for extra in [
        TELEMETRY_SHM_CAPACITY as u64,
        (TELEMETRY_SHM_CAPACITY as u64) + 1,
    ] {
        let ov_path = dir.join(format!("telemetry-race-ov-{extra}.shm"));
        let mut w_ov = TelemetryShmWriter::create_file(&ov_path).expect("create ov shm");
        let mut r_ov = TelemetryShmReader::open_file(&ov_path).expect("open ov reader");
        w_ov.push(make_bucket(2, 0, false));

        let mut did_burst = false;
        let mut seen = Vec::new();
        r_ov.drain_into(|bucket| {
            seen.push(bucket.seq);
            if !did_burst {
                did_burst = true;
                for i in 1..=extra {
                    w_ov.push(make_bucket(2, i, false));
                }
            }
        });
        assert!(!seen.is_empty());

        let mut after_burst = Vec::new();
        r_ov.drain_into(|bucket| after_burst.push(bucket.seq));
        let last_seen = after_burst.last().or_else(|| seen.last()).copied().unwrap();
        assert_eq!(
            last_seen, extra,
            "reader must observe the latest bucket ({extra}) after concurrent burst"
        );
        assert_eq!(r_ov.last_seq(), extra + 1);
    }

    let _ = fs::remove_dir_all(&dir);
}
