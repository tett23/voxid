//! Tests for ADR 0021: howling detection and auto protection
//! (docs/adr/0021-howling-detection-and-auto-protection.md).

use std::f32::consts::TAU;

use voxid::config::{
    AudioSettings, HowlingGuardConfig, HowlingProtectionMode, InputDevice, InputSoloMode,
    MixerSend, OutputDevice, SendTap, ValidationError, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommand,
    EngineCommandQueue, RuntimeMode,
};
use voxid::mixer::{StereoFrame, db_to_linear};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn sample_config(mode: HowlingProtectionMode) -> VoxidConfig {
    VoxidConfig {
        schema_version: 1,
        audio: AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 128,
            ..Default::default()
        },
        active_snapshot: None,
        active_profile: None,
        monitor_device: None,
        inputs: vec![InputDevice {
            id: "in-0".to_string(),
            name: "Mic 1".to_string(),
            enabled: true,
            source_kind: voxid::config::InputSourceKind::Virtual,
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
        }],
        outputs: vec![OutputDevice {
            id: "bus-0".to_string(),
            name: "Main".to_string(),
            enabled: true,
            target_kind: voxid::config::OutputTargetKind::Virtual,
            driver_device: None,
            gain_db: 0.0,
            mute: false,
            monitor: true,
            eq: Default::default(),
        }],
        groups: Vec::new(),
        sends: vec![MixerSend {
            input_id: "in-0".to_string(),
            output_id: "bus-0".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        }],
        graph: None,
        assets: Default::default(),
        howling_guard: HowlingGuardConfig {
            mode,
            ..HowlingGuardConfig::default()
        },
        window_bounds: None,
        recording: Default::default(),
        ducking: Vec::new(),
        master_eq: Default::default(),
        ..Default::default()
    }
}

fn fill_sine(buf: &mut [StereoFrame], freq_hz: f32, sample_rate: f32, amp: f32, phase: &mut f32) {
    let step = TAU * freq_hz / sample_rate;
    for frame in buf.iter_mut() {
        let s = amp * phase.sin();
        *frame = [s, s];
        *phase = (*phase + step) % TAU;
    }
}

fn run_blocks(
    graph: &mut AudioGraph,
    in_block: &[StereoFrame],
    out_block: &mut [StereoFrame],
    mon_block: &mut [StereoFrame],
    blocks: usize,
) {
    for _ in 0..blocks {
        let ins: [&[StereoFrame]; 1] = [in_block];
        let mut outs: [&mut [StereoFrame]; 1] = [out_block];
        graph.process_block(&ins, &mut outs, mon_block, in_block.len());
    }
}

#[test]
fn adr0021_i1_realtime_zero_alloc_process_block() {
    let cfg = sample_config(HowlingProtectionMode::AutoAttenuate);
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph = rt.take_graph().unwrap();

    let n = 128;
    let silence = vec![[0.0_f32, 0.0]; n];
    let nan_block = vec![[f32::NAN, f32::INFINITY]; n];
    let mut sine = vec![[0.0_f32, 0.0]; n];
    let mut out = vec![[0.0_f32, 0.0]; n];
    let mut mon = vec![[0.0_f32, 0.0]; n];
    let mut phase = 0.0_f32;

    // Warm up one block before measuring.
    run_blocks(&mut graph, &silence, &mut out, &mut mon, 1);

    reset_thread_counters();
    set_thread_counting(true);

    // 1. Silence
    run_blocks(&mut graph, &silence, &mut out, &mut mon, 4);

    // 2. Sustained 1 kHz sine >= 80 ms (~30 blocks at 128/48kHz = 80 ms, run 40 blocks)
    for _ in 0..40 {
        fill_sine(&mut sine, 1000.0, 48_000.0, 1.3, &mut phase);
        let ins: [&[StereoFrame]; 1] = [&sine];
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out];
        graph.process_block(&ins, &mut outs, &mut mon, n);
    }

    // 3. Mode switch + Reset
    rt.send_command(EngineCommand::SetHowlingProtectionMode(
        HowlingProtectionMode::AutoDisable,
    ))
    .unwrap();
    run_blocks(&mut graph, &silence, &mut out, &mut mon, 2);
    rt.send_command(EngineCommand::ResetHowlingGuard).unwrap();
    run_blocks(&mut graph, &silence, &mut out, &mut mon, 2);

    // 4. Non-finite samples must sanitize without allocating.
    run_blocks(&mut graph, &nan_block, &mut out, &mut mon, 2);

    set_thread_counting(false);
    assert_eq!(
        thread_alloc_count(),
        0,
        "process_block must perform 0 heap allocations"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "process_block must perform 0 heap deallocations"
    );
}

#[test]
fn adr0021_i2_short_speech_transient_does_not_trip() {
    let cfg = sample_config(HowlingProtectionMode::AutoAttenuate);
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph = rt.take_graph().unwrap();

    let n = 128; // ~2.667 ms per block at 48 kHz; 80 ms = 3840 samples = 30 blocks
    let mut burst = vec![[0.0_f32, 0.0]; n];
    let silence = vec![[0.0_f32, 0.0]; n];
    let mut out = vec![[0.0_f32, 0.0]; n];
    let mut mon = vec![[0.0_f32, 0.0]; n];
    let mut phase = 0.0_f32;

    // 10 blocks (~26.7 ms < 80 ms) of loud sine, followed by silence
    for _ in 0..10 {
        fill_sine(&mut burst, 1000.0, 48_000.0, 1.3, &mut phase);
        let ins: [&[StereoFrame]; 1] = [&burst];
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out];
        graph.process_block(&ins, &mut outs, &mut mon, n);
    }
    assert!(!rt.status().howling_tripped);
    assert_eq!(rt.status().current_attenuation_db, 0.0);

    run_blocks(&mut graph, &silence, &mut out, &mut mon, 35);
    assert!(!rt.status().howling_tripped);
    assert_eq!(rt.status().current_attenuation_db, 0.0);
}

#[test]
fn adr0021_i3_a1_auto_attenuate_reduces_gain_and_clamps_ceiling() {
    let cfg = sample_config(HowlingProtectionMode::AutoAttenuate);
    let ceiling = db_to_linear(cfg.howling_guard.safety_ceiling_dbfs);
    let expected_atten_db = cfg.howling_guard.attenuation_db;

    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph = rt.take_graph().unwrap();

    let n = 128;
    let mut sine = vec![[0.0_f32, 0.0]; n];
    let mut out = vec![[0.0_f32, 0.0]; n];
    let mut mon = vec![[0.0_f32, 0.0]; n];
    let mut phase = 0.0_f32;

    // Sustain 1 kHz sine at 0.9 (~ -0.9 dBFS > -3.0 dBFS) for > 80 ms
    for _ in 0..40 {
        fill_sine(&mut sine, 1000.0, 48_000.0, 1.3, &mut phase);
        let ins: [&[StereoFrame]; 1] = [&sine];
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out];
        graph.process_block(&ins, &mut outs, &mut mon, n);
    }

    let status = rt.status();
    assert!(status.howling_tripped);
    assert!((status.current_attenuation_db - expected_atten_db).abs() < 0.01);

    // Even with +6 dBFS (2.0) square wave after trip, output & monitor stay <= safety_ceiling.
    let square = vec![[2.0_f32, -2.0_f32]; n];
    run_blocks(&mut graph, &square, &mut out, &mut mon, 4);
    for (o, m) in out.iter().zip(mon.iter()) {
        assert!(o[0].abs() <= ceiling + 1e-6);
        assert!(o[1].abs() <= ceiling + 1e-6);
        assert!(m[0].abs() <= ceiling + 1e-6);
        assert!(m[1].abs() <= ceiling + 1e-6);
    }
}

#[test]
fn adr0021_i4_a2_auto_disable_mutes_until_reset() {
    let cfg = sample_config(HowlingProtectionMode::AutoDisable);
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph = rt.take_graph().unwrap();

    let n = 128;
    let mut sine = vec![[0.0_f32, 0.0]; n];
    let mut out = vec![[0.0_f32, 0.0]; n];
    let mut mon = vec![[0.0_f32, 0.0]; n];
    let mut phase = 0.0_f32;

    for _ in 0..40 {
        fill_sine(&mut sine, 1000.0, 48_000.0, 1.3, &mut phase);
        let ins: [&[StereoFrame]; 1] = [&sine];
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out];
        graph.process_block(&ins, &mut outs, &mut mon, n);
    }

    assert!(rt.status().howling_tripped);
    for (o, m) in out.iter().zip(mon.iter()) {
        assert_eq!(*o, [0.0, 0.0]);
        assert_eq!(*m, [0.0, 0.0]);
    }

    // Remains muted even on quiet signal until ResetHowlingGuard.
    let quiet = vec![[0.25_f32, 0.25_f32]; n];
    run_blocks(&mut graph, &quiet, &mut out, &mut mon, 5);
    assert!(rt.status().howling_tripped);
    for (o, m) in out.iter().zip(mon.iter()) {
        assert_eq!(*o, [0.0, 0.0]);
        assert_eq!(*m, [0.0, 0.0]);
    }

    // Send ResetHowlingGuard and verify output resumes.
    rt.send_command(EngineCommand::ResetHowlingGuard).unwrap();
    run_blocks(&mut graph, &quiet, &mut out, &mut mon, 20);
    assert!(!rt.status().howling_tripped);
    assert!(out.iter().any(|f| f[0].abs() > 0.1));
    assert!(mon.iter().any(|f| f[0].abs() > 0.1));
}

#[test]
fn adr0021_i5_off_mode_bypasses_and_reset_clears_trip() {
    let cfg = sample_config(HowlingProtectionMode::Off);
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(1024);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();

    let n = 128;
    let mut sine = vec![[0.0_f32, 0.0]; n];
    let mut out = vec![[0.0_f32, 0.0]; n];
    let mut mon = vec![[0.0_f32, 0.0]; n];
    let mut phase = 0.0_f32;

    for _ in 0..40 {
        fill_sine(&mut sine, 1000.0, 48_000.0, 1.3, &mut phase);
        let ins: [&[StereoFrame]; 1] = [&sine];
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out];
        graph.process_block(&ins, &mut outs, &mut mon, n);
    }

    assert!(!graph.howling_telemetry().tripped());
    assert_eq!(graph.howling_telemetry().current_attenuation_db(), 0.0);

    // Now test tripping in AutoAttenuate and switching to Off.
    let cfg_att = sample_config(HowlingProtectionMode::AutoAttenuate);
    let mut rt = AudioEngineRuntime::new_in_process(cfg_att, RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph_att = rt.take_graph().unwrap();
    for _ in 0..40 {
        fill_sine(&mut sine, 1000.0, 48_000.0, 1.3, &mut phase);
        let ins: [&[StereoFrame]; 1] = [&sine];
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out];
        graph_att.process_block(&ins, &mut outs, &mut mon, n);
    }
    assert!(rt.status().howling_tripped);

    rt.send_command(EngineCommand::SetHowlingProtectionMode(
        HowlingProtectionMode::Off,
    ))
    .unwrap();
    run_blocks(&mut graph_att, &sine, &mut out, &mut mon, 10);
    let st = rt.status();
    assert!(!st.howling_tripped);
    assert_eq!(st.howling_mode, HowlingProtectionMode::Off);
    assert!(st.current_attenuation_db.abs() < 0.05);
}

#[test]
fn adr0021_i6_a4_config_defaults_roundtrip_and_validation() {
    // 1. Omitted howling_guard falls back to defaults.
    let minimal = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 128
"#;
    let parsed = VoxidConfig::from_toml_str(minimal).unwrap();
    assert_eq!(parsed.howling_guard, HowlingGuardConfig::default());
    assert_eq!(
        parsed.howling_guard.mode,
        HowlingProtectionMode::AutoAttenuate
    );
    assert_eq!(parsed.howling_guard.threshold_dbfs, -3.0);
    assert_eq!(parsed.howling_guard.sustain_ms, 80);
    assert_eq!(parsed.howling_guard.attenuation_db, -18.0);
    assert_eq!(parsed.howling_guard.safety_ceiling_dbfs, -1.0);
    parsed.validate().unwrap();

    // 2. Roundtrip with modified fields.
    let mut cfg = sample_config(HowlingProtectionMode::AutoDisable);
    cfg.howling_guard.threshold_dbfs = -6.0;
    cfg.howling_guard.sustain_ms = 120;
    cfg.howling_guard.attenuation_db = -24.0;
    cfg.howling_guard.safety_ceiling_dbfs = -3.0;
    let toml_text = cfg.to_toml_string().unwrap();
    let reloaded = VoxidConfig::from_toml_str(&toml_text).unwrap();
    assert_eq!(reloaded.howling_guard, cfg.howling_guard);
    reloaded.validate().unwrap();

    // 3. Invalid ranges rejected.
    let mut bad_thresh = cfg.clone();
    bad_thresh.howling_guard.threshold_dbfs = 1.0;
    assert!(matches!(
        bad_thresh.validate(),
        Err(ValidationError::InvalidHowlingGuardConfig {
            field: "threshold_dbfs"
        })
    ));

    let mut bad_sustain = cfg.clone();
    bad_sustain.howling_guard.sustain_ms = 0;
    assert!(matches!(
        bad_sustain.validate(),
        Err(ValidationError::InvalidHowlingGuardConfig {
            field: "sustain_ms"
        })
    ));

    let mut bad_atten = cfg.clone();
    bad_atten.howling_guard.attenuation_db = 3.0;
    assert!(matches!(
        bad_atten.validate(),
        Err(ValidationError::InvalidHowlingGuardConfig {
            field: "attenuation_db"
        })
    ));

    let mut bad_ceil = cfg.clone();
    bad_ceil.howling_guard.safety_ceiling_dbfs = -30.0;
    assert!(matches!(
        bad_ceil.validate(),
        Err(ValidationError::InvalidHowlingGuardConfig {
            field: "safety_ceiling_dbfs"
        })
    ));
}
