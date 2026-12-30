//! Integration tests for ADR 0015: realtime audio I/O and file sources (I1..I6, A1..A2).

use std::path::Path;

use voxid::backend::DeviceLifecycleState;
use voxid::capture::{CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    AudioTrackConfig, InputDevice, InputSoloMode, InputSourceKind, MixerSend, OutputDevice,
    OutputTargetKind, SendTap, ValidationError, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineCommand, RuntimeMode};
use voxid::file_source::{AudioFileDecoder, FilePlaybackMode, FilePlaybackSlot, WavFileDecoder};
use voxid::io::{AudioIoDriver, MemoryIoDriver};
use voxid::mixer::StereoFrame;

fn make_test_wav_pcm16(sample_rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let byte_rate = sample_rate * u32::from(channels) * 2;
    let block_align = channels * 2;
    let riff_size = 36 + data_bytes;

    let mut out = Vec::with_capacity((44 + data_bytes) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM format = 1
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn base_input(id: &str, name: &str, kind: InputSourceKind) -> InputDevice {
    InputDevice {
        id: id.to_string(),
        name: name.to_string(),
        enabled: true,
        source_kind: kind,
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
    }
}

fn base_output(id: &str, name: &str, monitor: bool) -> OutputDevice {
    OutputDevice {
        id: id.to_string(),
        name: name.to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor,
        eq: Default::default(),
    }
}

#[test]
fn adr0015_i1_a1_normalizes_mono_and_44100hz_to_48khz_stereo() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(base_input(
        "mic-mono",
        "Mono Mic",
        InputSourceKind::PhysicalDevice,
    ));
    cfg.outputs.push(base_output("main", "Main", true));
    cfg.sends.push(MixerSend {
        input_id: "mic-mono".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    let mut runtime = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let mut pool = CaptureBridgePool::new(&[CaptureSlotConfig::new("mic-mono", 44_100, 1024)], 128);
    let producer = pool.producer(0).unwrap();

    // 44.1 kHz mono input including NaN
    let mut mono = vec![0.5_f32; 128];
    mono[10] = f32::NAN;
    mono[11] = f32::INFINITY;
    let pushed = producer.push_interleaved_frames(&mono, 1);
    assert!(pushed > 100);

    let mut out_buf = vec![[0.0_f32; 2]; 128];
    let mut out_slices: [&mut [StereoFrame]; 1] = [&mut out_buf];
    let mut mon_buf = vec![[0.0_f32; 2]; 128];

    let processed = pool.process_runtime_block(&mut runtime, &mut out_slices, &mut mon_buf, 128);
    assert_eq!(processed, 128);

    let read = pool.last_read_slice(0);
    for &[l, r] in &read[..128] {
        assert!(l.is_finite(), "left sample must be finite");
        assert!(r.is_finite(), "right sample must be finite");
        assert!((l - r).abs() < 1e-6, "mono must duplicate to stereo");
    }
    assert!(read.iter().any(|&[l, _]| l > 0.4));
}

#[test]
fn adr0015_i2_a1_underrun_fills_silence_and_increments_xrun() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(base_input(
        "mic-1",
        "USB Mic",
        InputSourceKind::PhysicalDevice,
    ));
    cfg.outputs.push(base_output("main", "Main", true));
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    let runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let graph = runtime.into_graph();

    let mut driver = MemoryIoDriver::new(128, 1, 1);
    driver.start(graph).unwrap();

    // Push only 64 frames when block size is 128 -> 64 valid + 64 silence + xrun
    let partial = vec![[0.25_f32, -0.25_f32]; 64];
    driver.push_input_frames(0, &partial);

    let processed = driver.process_once().unwrap();
    assert_eq!(processed, 128);

    let mon = driver.last_monitor_frames();
    assert!(mon[0][0].abs() > 0.01);
    assert_eq!(mon[64], [0.0, 0.0]);
    assert_eq!(mon[127], [0.0, 0.0]);
    assert!(driver.stats().input_xruns >= 1);
}

#[test]
fn adr0015_i3_a1_device_fault_or_missing_file_degrades_to_silence() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(base_input(
        "mic-1",
        "USB Mic",
        InputSourceKind::PhysicalDevice,
    ));
    let mut app_in = base_input("app-1", "App Audio", InputSourceKind::Application);
    app_in.app_selector = Some(voxid::config::AppAudioSelector {
        bundle_id: Some("com.example.App".to_string()),
        process_name: Some("App".to_string()),
        pid: Some(123),
    });
    cfg.inputs.push(app_in);
    cfg.outputs.push(base_output("main", "Main", true));
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.sends.push(MixerSend {
        input_id: "app-1".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    let runtime = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let graph = runtime.into_graph();
    let mut driver = MemoryIoDriver::new(128, 2, 1);
    driver.start(graph).unwrap();

    // Missing WAV file returns error without crashing
    let decoder = WavFileDecoder;
    assert!(
        decoder
            .decode_stereo_48khz(Path::new("/nonexistent/voxid_missing.wav"))
            .is_err()
    );

    // Fault input 0 while keeping input 1 alive
    driver.set_input_faulted(0, true);
    driver.push_input_frames(0, &vec![[0.9, 0.9]; 128]);
    driver.push_input_frames(1, &vec![[0.2, 0.2]; 128]);

    driver.process_once().unwrap();
    assert_eq!(
        driver.input_slot_state(0),
        Some(DeviceLifecycleState::Faulted)
    );
    assert_eq!(
        driver.input_slot_state(1),
        Some(DeviceLifecycleState::Enabled)
    );
    assert_eq!(driver.stats().faulted_slots, 1);

    let out = driver.last_output_frames(0);
    // Output only has input 1 (~0.2), not faulted input 0 (0.9)
    assert!(out[0][0] > 0.1 && out[0][0] < 0.35);
}

#[test]
fn adr0015_i4_a2_file_source_requires_non_empty_path() {
    // Files are deck tracks and foley loops since root ADR 0223.
    for blank in ["", "   "] {
        let mut bad = VoxidConfig::default();
        bad.bgm_deck.tracks.push(track("bgm", blank));
        assert!(matches!(
            bad.validate(),
            Err(ValidationError::EmptyTrackPath { id, .. }) if id == "bgm"
        ));
        let mut bad = VoxidConfig::default();
        bad.foley_loops.tracks.push(track("rain", blank));
        assert!(matches!(
            bad.validate(),
            Err(ValidationError::EmptyTrackPath { id, .. }) if id == "rain"
        ));
    }

    let mut valid = VoxidConfig::default();
    valid.bgm_deck.tracks.push(track("bgm", "assets/bgm.wav"));
    valid
        .foley_loops
        .tracks
        .push(track("rain", "assets/rain.wav"));
    assert!(valid.validate().is_ok());

    let toml_str = valid.to_toml_string().unwrap();
    let reparsed = VoxidConfig::from_toml_str(&toml_str).unwrap();
    assert_eq!(valid, reparsed);
}

fn track(id: &str, path: &str) -> AudioTrackConfig {
    AudioTrackConfig {
        playback_mode: Default::default(),
        id: id.to_string(),
        name: id.to_string(),
        path: path.to_string(),
    }
}

#[test]
fn adr0015_i5_a2_loop_audio_wraps_seamlessly_across_block_boundary() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs
        .push(base_input("loops", "Loops", InputSourceKind::FoleyLoops));
    cfg.foley_loops.tracks.push(track("rain", "rain.wav"));
    cfg.outputs.push(base_output("main", "Main", true));
    cfg.sends.push(MixerSend {
        input_id: "loops".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    // 100 frames @ 48kHz stereo: frame i has sample value proportional to i+1
    let mut pcm = Vec::with_capacity(200);
    for i in 0..100 {
        let v = ((i + 1) as i16) * 100;
        pcm.push(v);
        pcm.push(v);
    }
    let wav = make_test_wav_pcm16(48_000, 2, &pcm);
    let clip = WavFileDecoder.decode_bytes(&wav).unwrap();
    assert_eq!(clip.frames.len(), 100);

    let mut runtime = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    runtime
        .send_command(EngineCommand::FoleyLoadClip {
            track_idx: 0,
            clip: clip.clone(),
        })
        .unwrap();
    runtime.foley_play("rain", true).unwrap();

    let graph = runtime.take_graph().unwrap();
    let mut driver = MemoryIoDriver::new(128, 1, 1);
    driver.start(graph).unwrap();

    // Block 1: 100 frames + wrapped first 28 frames (scaled by center pan gain)
    let (pan_l, _) = voxid::mixer::pan_gains(0.0);
    driver.process_once().unwrap();
    let out1 = driver.last_output_frames(0).to_vec();
    assert!((out1[0][0] - clip.frames[0][0] * pan_l).abs() < 1e-4);
    assert!((out1[99][0] - clip.frames[99][0] * pan_l).abs() < 1e-4);
    assert!((out1[100][0] - clip.frames[0][0] * pan_l).abs() < 1e-4);
    assert!((out1[127][0] - clip.frames[27][0] * pan_l).abs() < 1e-4);

    // Block 2: continues at frame index 28
    driver.process_once().unwrap();
    let out2 = driver.last_output_frames(0).to_vec();
    assert!((out2[0][0] - clip.frames[28][0] * pan_l).abs() < 1e-4);

    // Stop loop -> silence
    runtime.foley_play("rain", false).unwrap();
    driver.process_once().unwrap();
    let out3 = driver.last_output_frames(0);
    assert!(out3.iter().all(|&[l, r]| l == 0.0 && r == 0.0));
}

#[test]
fn adr0015_i6_a2_oneshot_stops_at_end_and_retriggers_from_zero() {
    let mut pcm = Vec::with_capacity(200);
    for i in 0..100 {
        let v = ((i + 1) as i16) * 200;
        pcm.push(v);
        pcm.push(v);
    }
    let wav = make_test_wav_pcm16(48_000, 2, &pcm);
    let clip = WavFileDecoder.decode_bytes(&wav).unwrap();

    // One-shot slots serve previews; one-shot inputs are gone (root ADR 0223).
    let mut slot = FilePlaybackSlot::default();
    slot.load_clip(FilePlaybackMode::OneShot, clip.clone(), false);
    let silent = |block: &[StereoFrame]| block.iter().all(|f| *f == [0.0, 0.0]);
    let mut out = [[1.0_f32; 2]; 128];

    // Before trigger -> silence
    slot.fill_block(&mut out);
    assert!(silent(&out));

    // Trigger -> plays 100 frames then 28 frames of silence and stops
    slot.trigger_one_shot();
    slot.fill_block(&mut out);
    assert_eq!(out[..100], clip.frames[..]);
    assert!(silent(&out[100..]));

    // Subsequent block stays silent
    slot.fill_block(&mut out);
    assert!(silent(&out));

    // Retrigger -> starts from frame 0 again
    slot.trigger_one_shot();
    slot.fill_block(&mut out);
    assert_eq!(out[0], clip.frames[0]);
}
