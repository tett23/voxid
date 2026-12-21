//! Integration tests for root ADR 0207: 0-frame recording WAV guard and explicit decode errors.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{InputDevice, OutputDevice, RecordingConfig, RecordingTarget, VoxidConfig};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
use voxid::file_source::{
    AudioFileDecoder, AudioFormat, SymphoniaAudioDecoder, WavFileDecoder, is_zero_frame_wav_bytes,
    is_zero_frame_wav_file,
};
use voxid::mixer::StereoFrame;
use voxid::recording::{WAV_HEADER_SIZE, write_wav_header_bytes};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0207-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config(rec_dir: &Path) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.recording = RecordingConfig {
        output_dir: Some(rec_dir.display().to_string()),
        target: RecordingTarget::MonitorOutput,
    };
    cfg
}

#[test]
fn adr0207_i2_i3_a2_zero_frame_stop_preserves_recording_output_path_and_wav_close() {
    let dir = temp_dir("zero-frame-stop");
    let cfg_path = dir.join("config.toml");
    let rec_dir = dir.join("takes");
    fs::create_dir_all(&rec_dir).unwrap();

    let mut rt =
        AudioEngineRuntime::new_in_process(sample_config(&rec_dir), RuntimeMode::HeadlessDaemon)
            .unwrap();
    assert_eq!(rt.status().recording_output_path, None);

    // 1) Initial 0-frame recording: start and immediately stop without processing any block.
    let first_zero_path = PathBuf::from(rt.start_recording(&cfg_path, None).unwrap());
    assert_eq!(
        rt.status().recording_output_path.as_deref(),
        Some(first_zero_path.to_string_lossy().as_ref())
    );
    let first_zero_summary = rt.stop_recording().unwrap();
    assert_eq!(first_zero_summary.frames_written, 0);
    assert_eq!(rt.status().recording_output_path, None);

    // ADR 0026 I4 compatibility: 44-byte WAV is closed cleanly and readable by WavFileDecoder.
    let first_zero_bytes = fs::read(&first_zero_path).unwrap();
    assert_eq!(first_zero_bytes.len(), WAV_HEADER_SIZE);
    assert!(is_zero_frame_wav_bytes(&first_zero_bytes));
    assert!(is_zero_frame_wav_file(&first_zero_path));
    let first_zero_decoded = WavFileDecoder
        .decode_stereo_48khz(&first_zero_path)
        .unwrap();
    assert_eq!(first_zero_decoded.frames.len(), 0);

    // Flush the queued StopRecording command before starting the next recording.
    let in_buf: Vec<StereoFrame> = (0..256)
        .map(|i| {
            let phase = (i as f32) * 0.1;
            [phase.sin() * 0.5, phase.cos() * 0.4]
        })
        .collect();
    let mut out_buf = vec![[0.0f32; 2]; 256];
    let mut mon_buf = vec![[0.0f32; 2]; 256];
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
    }

    // 2) Valid recording with 256 frames updates recording_output_path.
    let valid_path = PathBuf::from(rt.start_recording(&cfg_path, None).unwrap());
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
    }
    let valid_summary = rt.stop_recording().unwrap();
    assert_eq!(valid_summary.frames_written, 256);
    let expected_valid = valid_summary.path.display().to_string();
    assert_eq!(
        rt.status().recording_output_path.as_deref(),
        Some(expected_valid.as_str())
    );
    assert!(!is_zero_frame_wav_file(&valid_path));

    // Flush the queued StopRecording command before the second 0-frame recording.
    {
        let inputs = [in_buf.as_slice()];
        let mut outputs = [out_buf.as_mut_slice()];
        rt.process_block(&inputs, &mut outputs, &mut mon_buf, 256);
    }

    // 3) Subsequent 0-frame recording must preserve the previous valid recording_output_path.
    let second_zero_path = PathBuf::from(rt.start_recording(&cfg_path, None).unwrap());
    let second_zero_summary = rt.stop_recording().unwrap();
    assert_eq!(second_zero_summary.frames_written, 0);
    assert_eq!(
        rt.status().recording_output_path.as_deref(),
        Some(expected_valid.as_str())
    );
    assert!(is_zero_frame_wav_file(&second_zero_path));
    assert_eq!(
        WavFileDecoder
            .decode_stereo_48khz(&second_zero_path)
            .unwrap()
            .frames
            .len(),
        0
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0207_i5_a3_symphonia_rejects_zero_frame_wav_with_explicit_error() {
    let dir = temp_dir("symphonia-zero-frame");
    let zero_wav_path = dir.join("zero.wav");
    let one_frame_wav_path = dir.join("one.wav");

    // 44-byte 0-frame WAV (32-bit float stereo, data size = 0).
    let zero_wav = write_wav_header_bytes(0);
    fs::write(&zero_wav_path, zero_wav).unwrap();
    assert!(is_zero_frame_wav_bytes(&zero_wav));
    assert!(is_zero_frame_wav_file(&zero_wav_path));

    let err_bytes = SymphoniaAudioDecoder
        .decode_bytes(&zero_wav, Some(AudioFormat::Wav))
        .unwrap_err()
        .to_string();
    assert!(
        err_bytes.contains("0 frames"),
        "expected explicit 0-frame error from decode_bytes, got: {err_bytes}"
    );
    assert!(
        !err_bytes.contains("end of stream"),
        "error must not expose raw `end of stream`, got: {err_bytes}"
    );

    let err_hint_none = SymphoniaAudioDecoder
        .decode_bytes(&zero_wav, None)
        .unwrap_err()
        .to_string();
    assert!(
        err_hint_none.contains("0 frames"),
        "expected explicit 0-frame error with format_hint=None, got: {err_hint_none}"
    );
    assert!(!err_hint_none.contains("end of stream"));

    let err_file = SymphoniaAudioDecoder
        .decode_stereo_48khz(&zero_wav_path)
        .unwrap_err()
        .to_string();
    assert!(
        err_file.contains("0 frames"),
        "expected explicit 0-frame error from decode_stereo_48khz, got: {err_file}"
    );
    assert!(!err_file.contains("end of stream"));

    // 1-frame (8 bytes) valid 32-bit float stereo WAV succeeds with frames.len() == 1.
    let mut one_frame_wav = Vec::with_capacity(WAV_HEADER_SIZE + 8);
    one_frame_wav.extend_from_slice(&write_wav_header_bytes(8));
    one_frame_wav.extend_from_slice(&0.25f32.to_le_bytes());
    one_frame_wav.extend_from_slice(&(-0.25f32).to_le_bytes());
    fs::write(&one_frame_wav_path, &one_frame_wav).unwrap();
    assert!(!is_zero_frame_wav_bytes(&one_frame_wav));
    assert!(!is_zero_frame_wav_file(&one_frame_wav_path));

    let clip = SymphoniaAudioDecoder
        .decode_bytes(&one_frame_wav, Some(AudioFormat::Wav))
        .unwrap();
    assert_eq!(clip.frames.len(), 1);
    let clip_file = SymphoniaAudioDecoder
        .decode_stereo_48khz(&one_frame_wav_path)
        .unwrap();
    assert_eq!(clip_file.frames.len(), 1);

    // 4-byte test stub and truncated header return false (compat with ADR 0019/0070/0126).
    assert!(!is_zero_frame_wav_bytes(b"RIFF"));
    assert!(!is_zero_frame_wav_bytes(b"RIFF\x00\x00\x00\x00WAVE"));
    assert!(!is_zero_frame_wav_bytes(&zero_wav[..20]));

    let stub_err = SymphoniaAudioDecoder
        .decode_bytes(b"RIFF", Some(AudioFormat::Wav))
        .unwrap_err();
    assert!(!stub_err.to_string().is_empty());

    let _ = fs::remove_dir_all(&dir);
}
