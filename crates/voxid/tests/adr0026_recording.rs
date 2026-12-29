//! Integration tests for ADR 0026: Audio Recording Pipeline and Output Directory.
#![cfg(not(target_arch = "wasm32"))]

#[cfg(feature = "fs")]
use std::fs;
use std::path::PathBuf;
#[cfg(feature = "fs")]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "fs")]
use voxid::asset_catalog::AudioAssetCatalog;
#[cfg(feature = "fs")]
use voxid::config::{AudioAssetCategory, RecordingConfig};
use voxid::config::{InputDevice, OutputDevice, RecordingTarget, ValidationError, VoxidConfig};
use voxid::engine::{AudioEngineRuntime, EngineCommand, EngineError, IpcRequest, RuntimeMode};
#[cfg(feature = "fs")]
use voxid::file_source::AudioFileDecoder;
use voxid::file_source::WavFileDecoder;
#[cfg(feature = "fs")]
use voxid::fs::{
    RecordingPlatform, default_recording_dir_for, load_config, resolve_recording_dir, save_config,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::recording::{
    DEFAULT_RECORDING_RING_FRAMES, RecordingRing, RecordingTap, WAV_FORMAT_IEEE_FLOAT,
    WAV_HEADER_SIZE, write_wav_header_bytes,
};
use voxid::ui_state::AudioEngineStatus;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[cfg(feature = "fs")]
static COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "fs")]
fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0026-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.sends.push(voxid::config::MixerSend {
        input_id: "mic".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: voxid::config::SendTap::PostFader,
        enabled: true,
    });
    cfg
}

#[test]
fn adr0026_i1_realtime_audio_thread_zero_alloc_during_recording() {
    let cfg = sample_config();
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();

    let in_buf: Vec<StereoFrame> = (0..256)
        .map(|i| {
            let s = (i as f32 * 0.05).sin() * 0.25;
            [s, -s]
        })
        .collect();
    let mut out_buf = vec![[0.0f32; 2]; 256];
    let mut mon_buf = vec![[0.0f32; 2]; 256];

    // Warm up before counting
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
    }

    // Start recording on control thread, then measure audio thread allocations
    rt.send_command(EngineCommand::StartRecording {
        tap: RecordingTap::MonitorOutput,
    })
    .unwrap();

    set_thread_counting(true);
    reset_thread_counters();

    for _ in 0..20 {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        let n = rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
        assert_eq!(n, 256);
    }

    let allocs_during = thread_alloc_count();
    let deallocs_during = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs_during, 0, "audio thread allocated during recording");
    assert_eq!(
        deallocs_during, 0,
        "audio thread deallocated during recording"
    );

    // Stop recording and measure one more block
    rt.send_command(EngineCommand::StopRecording).unwrap();

    set_thread_counting(true);
    reset_thread_counters();
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        let n = rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
        assert_eq!(n, 256);
    }
    let allocs_stop = thread_alloc_count();
    let deallocs_stop = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs_stop, 0, "audio thread allocated on stop");
    assert_eq!(deallocs_stop, 0, "audio thread deallocated on stop");
}

#[cfg(feature = "fs")]
#[test]
fn adr0026_i2_default_recording_dir_resolves_per_platform() {
    assert_eq!(
        default_recording_dir_for(RecordingPlatform::MacOs, Some("/Users/alice"), None, None),
        PathBuf::from("/Users/alice/Downloads")
    );
    assert_eq!(
        default_recording_dir_for(
            RecordingPlatform::Windows,
            None,
            Some(r"C:\Users\alice"),
            None
        ),
        PathBuf::from(r"C:\Users\alice\Downloads")
    );
    assert_eq!(
        default_recording_dir_for(
            RecordingPlatform::Linux,
            Some("/home/alice"),
            None,
            Some("/home/alice/DL")
        ),
        PathBuf::from("/home/alice/DL")
    );
    assert_eq!(
        default_recording_dir_for(RecordingPlatform::Linux, Some("/home/alice"), None, None),
        PathBuf::from("/home/alice/Downloads")
    );
    assert_eq!(
        default_recording_dir_for(RecordingPlatform::MacOs, Some("   "), None, None),
        PathBuf::from("recordings")
    );
    assert_eq!(
        default_recording_dir_for(RecordingPlatform::Windows, None, None, None),
        PathBuf::from("recordings")
    );
    assert_eq!(
        default_recording_dir_for(RecordingPlatform::Linux, None, None, Some("")),
        PathBuf::from("recordings")
    );
    assert_eq!(
        default_recording_dir_for(RecordingPlatform::Other, Some("/home/alice"), None, None),
        PathBuf::from("recordings")
    );

    // Relative output_dir resolves against config.toml parent directory
    let cfg_path = PathBuf::from("/tmp/voxid-proj/config.toml");
    assert_eq!(
        resolve_recording_dir(&cfg_path, Some("takes")),
        PathBuf::from("/tmp/voxid-proj/takes")
    );
    assert_eq!(
        resolve_recording_dir(&cfg_path, Some("/var/audio/takes")),
        PathBuf::from("/var/audio/takes")
    );
}

#[test]
fn adr0026_i3_invalid_output_dir_and_target_rejected() {
    for bad_dir in ["", "   ", "\t\n", "a\0b", "../out", "sub/../out", r"..\out"] {
        let mut cfg = sample_config();
        cfg.recording.output_dir = Some(bad_dir.to_string());
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(err, ValidationError::InvalidRecordingOutputDir { .. }),
            "expected InvalidRecordingOutputDir for {bad_dir:?}, got {err:?}"
        );
    }

    let mut cfg_bad_input = sample_config();
    cfg_bad_input.recording.target = RecordingTarget::Input {
        id: "ghost".to_string(),
    };
    assert!(matches!(
        cfg_bad_input.validate(),
        Err(ValidationError::DanglingRecordingTarget { .. })
    ));

    let mut cfg_bad_bus = sample_config();
    cfg_bad_bus.recording.target = RecordingTarget::OutputBus {
        id: "ghost-bus".to_string(),
    };
    assert!(matches!(
        cfg_bad_bus.validate(),
        Err(ValidationError::DanglingRecordingTarget { .. })
    ));
}

#[test]
fn adr0026_i4_wav_roundtrip_and_zero_frame_recording() {
    // Verify 32-bit IEEE float WAV header layout directly and decode via WavFileDecoder::decode_bytes
    let hdr = write_wav_header_bytes(0);
    assert_eq!(hdr.len(), WAV_HEADER_SIZE);
    assert_eq!(&hdr[0..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(hdr[4..8].try_into().unwrap()), 36);
    assert_eq!(&hdr[8..12], b"WAVE");
    assert_eq!(&hdr[12..16], b"fmt ");
    assert_eq!(
        u16::from_le_bytes(hdr[20..22].try_into().unwrap()),
        WAV_FORMAT_IEEE_FLOAT
    );
    assert_eq!(u16::from_le_bytes(hdr[22..24].try_into().unwrap()), 2);
    assert_eq!(u32::from_le_bytes(hdr[24..28].try_into().unwrap()), 48_000);
    assert_eq!(u16::from_le_bytes(hdr[34..36].try_into().unwrap()), 32);
    assert_eq!(&hdr[36..40], b"data");
    assert_eq!(u32::from_le_bytes(hdr[40..44].try_into().unwrap()), 0);
    let zero_mem = WavFileDecoder.decode_bytes(&hdr).unwrap();
    assert_eq!(zero_mem.frames.len(), 0);

    #[cfg(feature = "fs")]
    {
        let dir = temp_dir("wav-roundtrip");
        let cfg_path = dir.join("config.toml");
        let rec_dir = dir.join("takes");

        let mut cfg = sample_config();
        cfg.recording = RecordingConfig {
            output_dir: Some(rec_dir.display().to_string()),
            target: RecordingTarget::MonitorOutput,
        };
        let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();

        // 1) Sine wave recording roundtrip
        let wav_path = PathBuf::from(rt.start_recording(&cfg_path, None).unwrap());
        let total_frames = 512usize;
        let in_buf: Vec<StereoFrame> = (0..total_frames)
            .map(|i| {
                let phase = (i as f32) * 0.1;
                [phase.sin() * 0.5, phase.cos() * 0.4]
            })
            .collect();
        let mut out_buf = vec![[0.0f32; 2]; 256];
        let mut mon_buf = vec![[0.0f32; 2]; 256];

        for chunk in in_buf.chunks(256) {
            let inputs = [chunk];
            let mut outputs = [out_buf.as_mut_slice()];
            rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
        }

        let summary = rt.stop_recording().unwrap();
        {
            let inputs = [&in_buf[..256]];
            let mut outputs = [out_buf.as_mut_slice()];
            rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
        }
        assert_eq!(summary.path, wav_path);
        assert_eq!(summary.frames_written, total_frames as u64);
        assert_eq!(summary.dropped_frames, 0);

        let bytes = fs::read(&wav_path).unwrap();
        assert_eq!(bytes.len(), WAV_HEADER_SIZE + total_frames * 8);
        assert_eq!(
            u16::from_le_bytes(bytes[20..22].try_into().unwrap()),
            WAV_FORMAT_IEEE_FLOAT
        );
        assert_eq!(
            u32::from_le_bytes(bytes[40..44].try_into().unwrap()),
            (total_frames * 8) as u32
        );

        let decoded = WavFileDecoder.decode_stereo_48khz(&wav_path).unwrap();
        assert_eq!(decoded.sample_rate_hz, 48_000);
        assert_eq!(decoded.frames.len(), total_frames);

        // 2) Zero-frame recording (start then immediately stop)
        let zero_path = PathBuf::from(rt.start_recording(&cfg_path, None).unwrap());
        let zero_summary = rt.stop_recording().unwrap();
        {
            let inputs = [&in_buf[..256]];
            let mut outputs = [out_buf.as_mut_slice()];
            rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
        }
        assert_eq!(zero_summary.frames_written, 0);
        let zero_bytes = fs::read(&zero_path).unwrap();
        assert_eq!(zero_bytes.len(), WAV_HEADER_SIZE);
        assert_eq!(
            u32::from_le_bytes(zero_bytes[40..44].try_into().unwrap()),
            0
        );
        let zero_decoded = WavFileDecoder.decode_stereo_48khz(&zero_path).unwrap();
        assert_eq!(zero_decoded.frames.len(), 0);
    }
}

#[test]
fn adr0026_i5_ring_overrun_drops_frames_without_blocking() {
    // Exact capacity write -> 0 dropped
    let (mut tx, rx, tel) = RecordingRing::new(DEFAULT_RECORDING_RING_FRAMES);
    let block = vec![[0.25f32, -0.25f32]; 1000];
    for _ in 0..(DEFAULT_RECORDING_RING_FRAMES / 1000) {
        tx.push_frames(&block);
    }
    assert_eq!(tel.dropped_frames(), 0);
    assert_eq!(rx.available(), DEFAULT_RECORDING_RING_FRAMES);

    // Overrun without consumer draining -> non-blocking drop
    let written = tx.push_frames(&block);
    assert_eq!(written, 0);
    assert_eq!(tel.dropped_frames(), 1000);

    // Also verify AudioEngineRuntime::process_block does not block when ring overflows
    let cfg = sample_config();
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    rt.send_command(EngineCommand::StartRecording {
        tap: RecordingTap::MonitorOutput,
    })
    .unwrap();
    let in_buf = vec![[0.1f32, 0.1f32]; 256];
    let mut out_buf = vec![[0.0f32; 2]; 256];
    let mut mon_buf = vec![[0.0f32; 2]; 256];
    // Push > 192_000 frames (800 * 256 = 204_800 frames) without starting RecordingWriter
    for _ in 0..800 {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
    }
    let status = rt.status();
    assert!(status.recording_active);
    assert!(status.recording_dropped_frames > 0);
}

#[test]
fn adr0026_i6_wasm_or_no_fs_returns_non_fatal_error() {
    let err = EngineError::UnsupportedTarget(
        "audio recording requires filesystem support (`fs` feature)".to_string(),
    );
    assert!(err.to_string().contains("unsupported target"));

    #[cfg(not(feature = "fs"))]
    {
        let mut rt =
            AudioEngineRuntime::new_in_process(sample_config(), RuntimeMode::WasmInProcess)
                .unwrap();
        let start_err = rt
            .start_recording(&PathBuf::from("config.toml"), None)
            .unwrap_err();
        assert!(matches!(start_err, EngineError::UnsupportedTarget(_)));
        let stop_err = rt.stop_recording().unwrap_err();
        assert!(matches!(stop_err, EngineError::UnsupportedTarget(_)));
    }
}

#[cfg(feature = "fs")]
#[test]
fn adr0026_a1_a2_recording_config_persistence_and_catalog_refresh() {
    let dir = temp_dir("persist-catalog");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("custom-recordings");

    let mut cfg = sample_config();
    cfg.recording = RecordingConfig {
        output_dir: Some(rec_dir.display().to_string()),
        target: RecordingTarget::OutputBus {
            id: "main".to_string(),
        },
    };
    save_config(&cfg_path, &cfg).unwrap();

    let reloaded = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(reloaded.recording, cfg.recording);

    let mut rt = AudioEngineRuntime::new_in_process(reloaded, RuntimeMode::HeadlessDaemon).unwrap();
    let wav_path = PathBuf::from(rt.start_recording(&cfg_path, None).unwrap());
    let in_buf = vec![[0.2f32, -0.2f32]; 256];
    let mut out_buf = vec![[0.0f32; 2]; 256];
    let mut mon_buf = vec![[0.0f32; 2]; 256];
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
    }
    let _ = rt.stop_recording().unwrap();
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
    }

    let mut lib = cfg.assets.clone();
    lib.asset_dirs.recorded.push(rec_dir.display().to_string());
    let expected_wav = fs::canonicalize(&wav_path).unwrap_or(wav_path);
    let catalog = AudioAssetCatalog::scan(&lib);
    assert!(
        catalog
            .entries
            .iter()
            .any(|e| e.category == AudioAssetCategory::Recorded
                && std::path::Path::new(&e.path) == expected_wav)
    );
}

#[test]
fn adr0026_a4_cli_record_commands_and_status() {
    let status = AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 256,
        estimated_latency_ms: 5.33,
        latency_metrics: Default::default(),
        clock_mode: Default::default(),
        howling_mode: Default::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active: true,
        recording_elapsed_ms: 12_340,
        recording_dropped_frames: 0,
        recording_output_path: Some("/tmp/voxid-rec.wav".to_string()),
        recording_start_path: None,
        recording_error: None,
        config_revision: 0,
    };
    let toml_str = toml::to_string(&status).unwrap();
    let back: AudioEngineStatus = toml::from_str(&toml_str).unwrap();
    assert_eq!(back, status);

    #[cfg(feature = "ipc")]
    {
        let json = serde_json::to_string(&status).unwrap();
        let back_json: AudioEngineStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(back_json, status);

        let req_start = IpcRequest::StartRecording {
            target: Some(RecordingTarget::Input {
                id: "mic".to_string(),
            }),
        };
        let req_stop = IpcRequest::StopRecording;
        let req_dir = IpcRequest::SetRecordingOutputDir {
            output_dir: Some("/tmp/out".to_string()),
        };
        for req in [req_start, req_stop, req_dir] {
            let s = serde_json::to_string(&req).unwrap();
            let decoded: IpcRequest = serde_json::from_str(&s).unwrap();
            assert_eq!(decoded, req);
        }
    }
    #[cfg(not(feature = "ipc"))]
    {
        let _ = IpcRequest::StopRecording;
    }
}
