//! Integration tests for ADR 0063: Foley Waveform Editor, Trim, and Offline EQ Export.
#![cfg(not(target_arch = "wasm32"))]

#[cfg(feature = "fs")]
use std::fs;
#[cfg(feature = "fs")]
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "fs")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use voxid::config::{
    EQ_DEFAULT_SLOPE_DB_OCT, EqBandConfig, EqFilterType, InputDevice, OutputDevice,
    ParametricEqConfig, RecordingTarget, VoxidConfig,
};
use voxid::engine::audio_edit::{
    AudioEditError, DEFAULT_SILENCE_PAD_FRAMES, DEFAULT_SILENCE_THRESHOLD_DB, FadeCurve,
    FoleyEqPreset, FrameRange, apply_fade_in, apply_fade_out, apply_parametric_eq_offline,
    compute_waveform_columns, cut_range, detect_non_silent_range, encode_wav_f32_stereo,
    trim_to_range,
};
use voxid::engine::compiled_graph::ParametricEqProcessor;
use voxid::engine::{AudioEngineRuntime, AudioGraph, EngineCommand, RuntimeMode};
use voxid::file_source::{
    DEFAULT_FILE_RETURN_CAPACITY, DecodedAudioClip, FileClipReturnQueue, WavFileDecoder,
};
#[cfg(feature = "fs")]
use voxid::fs::{SaveEditedWavMode, save_edited_wav};
use voxid::mixer::StereoFrame;
use voxid::recording::{RecordingRing, RecordingTap, WAV_FORMAT_IEEE_FLOAT, WAV_HEADER_SIZE};
use voxid::ui_state::WaveformRing;

#[cfg(feature = "fs")]
static COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "fs")]
fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0063-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn encode_test_wav_pcm16(frames: &[StereoFrame], sample_rate_hz: u32) -> Vec<u8> {
    let data_bytes = (frames.len() * 4) as u32;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&2u16.to_le_bytes()); // stereo
    out.extend_from_slice(&sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&(sample_rate_hz * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &[l, r] in frames {
        let li = (l.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
        let ri = (r.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&li.to_le_bytes());
        out.extend_from_slice(&ri.to_le_bytes());
    }
    out
}

fn encode_test_wav_pcm24(frames: &[StereoFrame], sample_rate_hz: u32) -> Vec<u8> {
    let data_bytes = (frames.len() * 6) as u32;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&2u16.to_le_bytes()); // stereo
    out.extend_from_slice(&sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&(sample_rate_hz * 6).to_le_bytes());
    out.extend_from_slice(&6u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    let scale = 8_388_607.0_f32;
    for &[l, r] in frames {
        for s in [l, r] {
            let v = (s.clamp(-1.0, 1.0) * scale).round() as i32;
            let bytes = v.to_le_bytes();
            out.extend_from_slice(&bytes[0..3]);
        }
    }
    out
}

#[test]
fn adr0063_i1_trim_and_cut_preserve_bounds_and_reject_empty_result() {
    let empty: Vec<StereoFrame> = Vec::new();
    assert_eq!(
        trim_to_range(&empty, FrameRange { start: 0, end: 10 }),
        Err(AudioEditError::EmptyResult)
    );
    assert_eq!(
        cut_range(&empty, FrameRange { start: 0, end: 10 }),
        Err(AudioEditError::EmptyResult)
    );

    let frames: Vec<StereoFrame> = (0..100).map(|i| [i as f32, -(i as f32)]).collect();

    assert_eq!(
        trim_to_range(&frames, FrameRange { start: 20, end: 20 }),
        Err(AudioEditError::EmptyResult)
    );
    assert_eq!(
        cut_range(&frames, FrameRange { start: 0, end: 100 }),
        Err(AudioEditError::EmptyResult)
    );

    // Reversed range [50, 20) normalizes to [20, 50)
    let trimmed = trim_to_range(&frames, FrameRange { start: 50, end: 20 }).unwrap();
    assert_eq!(trimmed.len(), 30);
    assert_eq!(trimmed.as_slice(), &frames[20..50]);

    let cut = cut_range(&frames, FrameRange { start: 50, end: 20 }).unwrap();
    assert_eq!(cut.len(), 70);
    assert_eq!(&cut[..20], &frames[..20]);
    assert_eq!(&cut[20..], &frames[50..100]);

    // Zero-length cut returns an unmodified copy
    let untouched = cut_range(&frames, FrameRange { start: 10, end: 10 }).unwrap();
    assert_eq!(untouched, frames);
}

#[test]
fn adr0063_i2_fade_in_and_out_keep_outer_samples_unchanged() {
    let frames: Vec<StereoFrame> = (0..32)
        .map(|i| [(i as f32 + 1.0) * 0.01, -((i as f32 + 1.0) * 0.01)])
        .collect();

    for curve in [FadeCurve::Linear, FadeCurve::SmoothCosine] {
        let range = FrameRange { start: 8, end: 20 };
        let faded_in = apply_fade_in(&frames, range, curve);
        assert_eq!(faded_in.len(), frames.len());
        for i in 0..8 {
            assert_eq!(faded_in[i][0].to_bits(), frames[i][0].to_bits());
            assert_eq!(faded_in[i][1].to_bits(), frames[i][1].to_bits());
        }
        for i in 20..frames.len() {
            assert_eq!(faded_in[i][0].to_bits(), frames[i][0].to_bits());
            assert_eq!(faded_in[i][1].to_bits(), frames[i][1].to_bits());
        }
        assert!(faded_in[8][0].abs() < 1e-6);
        assert!(faded_in[8][1].abs() < 1e-6);
        assert!((faded_in[19][0] - frames[19][0]).abs() < 1e-6);

        let faded_out = apply_fade_out(&frames, range, curve);
        assert_eq!(faded_out.len(), frames.len());
        for i in 0..8 {
            assert_eq!(faded_out[i][0].to_bits(), frames[i][0].to_bits());
            assert_eq!(faded_out[i][1].to_bits(), frames[i][1].to_bits());
        }
        for i in 20..frames.len() {
            assert_eq!(faded_out[i][0].to_bits(), frames[i][0].to_bits());
            assert_eq!(faded_out[i][1].to_bits(), frames[i][1].to_bits());
        }
        assert!((faded_out[8][0] - frames[8][0]).abs() < 1e-6);
        assert!(faded_out[19][0].abs() < 1e-6);
        assert!(faded_out[19][1].abs() < 1e-6);

        // 1-frame boundary does not panic and leaves outer samples intact
        let single = FrameRange { start: 10, end: 11 };
        let f1_in = apply_fade_in(&frames, single, curve);
        let f1_out = apply_fade_out(&frames, single, curve);
        assert_eq!(f1_in.len(), frames.len());
        assert_eq!(f1_out.len(), frames.len());
        assert_eq!(f1_in[9][0].to_bits(), frames[9][0].to_bits());
        assert_eq!(f1_in[11][0].to_bits(), frames[11][0].to_bits());
        assert_eq!(f1_out[9][0].to_bits(), frames[9][0].to_bits());
        assert_eq!(f1_out[11][0].to_bits(), frames[11][0].to_bits());
    }
}

#[test]
fn adr0063_i3_offline_eq_matches_realtime_processor_and_handles_bypass() {
    let sample_rate = 48_000;
    let mut input: Vec<StereoFrame> = (0..512)
        .map(|i| {
            let t = i as f32 / sample_rate as f32;
            let s = 0.4 * (2.0 * std::f32::consts::PI * 220.0 * t).sin()
                + 0.2 * (2.0 * std::f32::consts::PI * 3200.0 * t).sin();
            [s, -s]
        })
        .collect();

    let eq = FoleyEqPreset::VoicePresence.to_config();
    let offline = apply_parametric_eq_offline(&input, &eq, sample_rate);
    assert_eq!(offline.len(), input.len());

    let mut rt_proc = ParametricEqProcessor::new(&eq, sample_rate);
    for (idx, &frame) in input.iter().enumerate() {
        let expected = rt_proc.process_frame(frame);
        assert_eq!(offline[idx][0].to_bits(), expected[0].to_bits());
        assert_eq!(offline[idx][1].to_bits(), expected[1].to_bits());
    }

    // Bypass and all-disabled bands sanitize non-finite values and preserve finite samples
    input[5] = [f32::NAN, f32::INFINITY];
    let bypassed = ParametricEqConfig {
        bypass: true,
        bands: eq.bands.clone(),
    };
    let out_bypass = apply_parametric_eq_offline(&input, &bypassed, sample_rate);
    assert_eq!(out_bypass.len(), input.len());
    assert_eq!(out_bypass[5], [0.0, 0.0]);
    assert_eq!(out_bypass[10][0].to_bits(), input[10][0].to_bits());

    let all_disabled = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: false,
            filter_type: EqFilterType::Peaking,
            freq_hz: 1000.0,
            gain_db: 6.0,
            q: 1.0,
            slope_db_oct: EQ_DEFAULT_SLOPE_DB_OCT,
        }],
    };
    let out_disabled = apply_parametric_eq_offline(&input, &all_disabled, sample_rate);
    assert_eq!(out_disabled[5], [0.0, 0.0]);
    assert_eq!(out_disabled[10][0].to_bits(), input[10][0].to_bits());
}

#[test]
fn adr0063_i4_wav_encode_roundtrip_16_24_32f() {
    assert_eq!(
        encode_wav_f32_stereo(&[], 48_000),
        Err(AudioEditError::EmptyResult)
    );
    assert_eq!(
        encode_wav_f32_stereo(&[[0.1, -0.1]], 0),
        Err(AudioEditError::InvalidSampleRate(0))
    );

    let four_frames: Vec<StereoFrame> =
        vec![[0.25, -0.25], [0.5, -0.5], [0.0, 0.125], [-0.75, 0.75]];
    let encoded_4 = encode_wav_f32_stereo(&four_frames, 48_000).unwrap();
    assert_eq!(encoded_4.len(), WAV_HEADER_SIZE + 4 * 8); // 76 bytes
    assert_eq!(&encoded_4[0..4], b"RIFF");
    assert_eq!(&encoded_4[8..12], b"WAVE");
    assert_eq!(
        u16::from_le_bytes([encoded_4[20], encoded_4[21]]),
        WAV_FORMAT_IEEE_FLOAT
    );

    let decoded_4 = WavFileDecoder.decode_bytes(&encoded_4).unwrap();
    assert_eq!(decoded_4.sample_rate_hz, 48_000);
    assert_eq!(decoded_4.frames.as_ref(), four_frames.as_slice());

    // Roundtrip 16-bit PCM, 24-bit PCM, and 32-bit float after trim + EQ
    let src_frames: Vec<StereoFrame> = (0..128)
        .map(|i| {
            let v = ((i as f32 * 0.1).sin()) * 0.5;
            [v, -v * 0.8]
        })
        .collect();
    let wav16 = encode_test_wav_pcm16(&src_frames, 48_000);
    let wav24 = encode_test_wav_pcm24(&src_frames, 48_000);
    let wav32 = encode_wav_f32_stereo(&src_frames, 48_000).unwrap();

    for wav_bytes in [wav16, wav24, wav32] {
        let clip = WavFileDecoder.decode_bytes(&wav_bytes).unwrap();
        let trimmed = trim_to_range(&clip.frames, FrameRange { start: 16, end: 80 }).unwrap();
        let eqed = apply_parametric_eq_offline(
            &trimmed,
            &FoleyEqPreset::FoleyRumbleCut.to_config(),
            48_000,
        );
        let reencoded = encode_wav_f32_stereo(&eqed, 48_000).unwrap();
        let reloaded = WavFileDecoder.decode_bytes(&reencoded).unwrap();
        assert_eq!(reloaded.frames.len(), 64);
        for (a, b) in reloaded.frames.iter().zip(eqed.iter()) {
            assert!((a[0] - b[0]).abs() < 1e-6);
            assert!((a[1] - b[1]).abs() < 1e-6);
        }
    }
}

#[cfg(feature = "fs")]
#[test]
fn adr0063_i5_save_edited_wav_preserves_original_and_creates_unique_backup() {
    let dir = temp_dir("save-wav");
    let src_path = dir.join("take.wav");
    let orig_frames: Vec<StereoFrame> = vec![[0.1, -0.1]; 16];
    let orig_bytes = encode_wav_f32_stereo(&orig_frames, 48_000).unwrap();
    fs::write(&src_path, &orig_bytes).unwrap();

    let edited_frames: Vec<StereoFrame> = vec![[0.4, -0.4]; 8];
    let edited_bytes = encode_wav_f32_stereo(&edited_frames, 48_000).unwrap();

    // SaveAsNew creates take-edited.wav then take-edited-1.wav without touching take.wav
    let r1 = save_edited_wav(&src_path, &edited_bytes, SaveEditedWavMode::SaveAsNew).unwrap();
    assert_eq!(r1.output_path, dir.join("take-edited.wav"));
    assert_eq!(r1.backup_path, None);
    assert_eq!(fs::read(&src_path).unwrap(), orig_bytes);
    assert_eq!(fs::read(&r1.output_path).unwrap(), edited_bytes);

    let r2 = save_edited_wav(&src_path, &edited_bytes, SaveEditedWavMode::SaveAsNew).unwrap();
    assert_eq!(r2.output_path, dir.join("take-edited-1.wav"));

    // OverwriteWithBackup creates take.wav.bak, then take.wav.bak.1 on second overwrite
    let ow1 = save_edited_wav(
        &src_path,
        &edited_bytes,
        SaveEditedWavMode::OverwriteWithBackup,
    )
    .unwrap();
    assert_eq!(ow1.output_path, src_path);
    assert_eq!(ow1.backup_path, Some(dir.join("take.wav.bak")));
    assert_eq!(fs::read(dir.join("take.wav.bak")).unwrap(), orig_bytes);
    assert_eq!(fs::read(&src_path).unwrap(), edited_bytes);

    let edited2_bytes = encode_wav_f32_stereo(&[[0.7, -0.7]; 4], 48_000).unwrap();
    let ow2 = save_edited_wav(
        &src_path,
        &edited2_bytes,
        SaveEditedWavMode::OverwriteWithBackup,
    )
    .unwrap();
    assert_eq!(ow2.backup_path, Some(dir.join("take.wav.bak.1")));
    assert_eq!(fs::read(dir.join("take.wav.bak.1")).unwrap(), edited_bytes);
    assert_eq!(fs::read(&src_path).unwrap(), edited2_bytes);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0063_i6_detect_non_silent_range_ignores_non_finite_and_empty() {
    assert_eq!(
        detect_non_silent_range(
            &[],
            DEFAULT_SILENCE_THRESHOLD_DB,
            DEFAULT_SILENCE_PAD_FRAMES
        ),
        None
    );

    let non_finite = vec![
        [f32::NAN, 0.0],
        [f32::INFINITY, f32::NEG_INFINITY],
        [0.0001, -0.0001],
    ];
    assert_eq!(detect_non_silent_range(&non_finite, -48.0, 10), None);

    let mut frames = vec![[0.0_f32, 0.0_f32]; 2000];
    frames[700] = [0.2, 0.0];
    frames[1200] = [0.0, -0.15];
    let range = detect_non_silent_range(&frames, DEFAULT_SILENCE_THRESHOLD_DB, 480).unwrap();
    assert_eq!(
        range,
        FrameRange {
            start: 220,
            end: 1681
        }
    );
    assert!(range.start < range.end && range.end <= frames.len());
}

#[test]
fn adr0063_a1_waveform_columns_and_foley_presets() {
    let frames: Vec<StereoFrame> = (0..100)
        .map(|i| [i as f32 * 0.01, -(i as f32 * 0.005)])
        .collect();
    let cols = compute_waveform_columns(&frames, 0, 100, 10);
    assert_eq!(cols.len(), 10);
    assert_eq!(cols[0].start_frame, 0);
    assert_eq!(cols[9].end_frame, 100);
    assert!(cols[9].peak_l > cols[0].peak_l);
    assert!(compute_waveform_columns(&frames, 10, 10, 10).is_empty());
    assert!(compute_waveform_columns(&frames, 0, 100, 0).is_empty());

    assert!(FoleyEqPreset::Flat.to_config().bands.is_empty());
    assert_eq!(FoleyEqPreset::FoleyRumbleCut.to_config().bands.len(), 1);
    assert_eq!(FoleyEqPreset::VoicePresence.to_config().bands.len(), 2);
    assert_eq!(FoleyEqPreset::CrispFoley.to_config().bands.len(), 2);
}

#[test]
fn adr0063_a3_audio_graph_preview_slot_does_not_leak_to_recording_or_config() {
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
    cfg.recording.target = RecordingTarget::MonitorOutput;

    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let config_before = rt.config().clone();

    // Set up a direct AudioGraph with RecordingRing and FileClipReturnQueue to inspect
    // monitor vs output bus vs recording tap vs clip return.
    let (mut cmd_tx, cmd_rx) = voxid::engine::EngineCommandQueue::new(16);
    let (wf_tx, _wf_rx) = WaveformRing::new(256);
    let (file_ret_tx, file_ret_rx) = FileClipReturnQueue::new(DEFAULT_FILE_RETURN_CAPACITY);
    let (rec_tx, mut rec_rx, _rec_tel) = RecordingRing::new(4096);

    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();
    graph.set_file_return_producer(file_ret_tx);
    graph.set_recording_producer(rec_tx);
    let cursor_handle = graph.preview_cursor_frames();
    let playing_handle = graph.preview_playing();

    cmd_tx
        .push(EngineCommand::StartRecording {
            tap: RecordingTap::MonitorOutput,
        })
        .unwrap();

    let clip1 = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.5_f32, -0.5_f32]; 128]),
    };
    cmd_tx
        .push(EngineCommand::LoadPreviewClip {
            clip: clip1,
            auto_play: true,
        })
        .unwrap();

    let silent_in = vec![[0.0_f32, 0.0_f32]; 64];
    let mut out_bus = vec![[0.0_f32, 0.0_f32]; 64];
    let mut monitor = vec![[0.0_f32, 0.0_f32]; 64];

    {
        let inputs = [silent_in.as_slice()];
        let mut outputs = [out_bus.as_mut_slice()];
        graph.process_block(&inputs, &mut outputs, &mut monitor, 64);
    }

    // Monitor has preview audio, output bus and recording tap remain silent
    assert!((monitor[0][0] - 0.5).abs() < 1e-6);
    assert!((monitor[0][1] + 0.5).abs() < 1e-6);
    assert!(out_bus.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));

    let mut recorded = vec![[0.0_f32, 0.0_f32]; 64];
    let read_n = rec_rx.pop_chunk(&mut recorded);
    assert_eq!(read_n, 64);
    assert!(recorded.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));

    assert_eq!(cursor_handle.load(Ordering::Acquire), 64);
    assert!(playing_handle.load(Ordering::Acquire));

    // Replacing preview clip returns old clip via file_return_tx
    let clip2 = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.25_f32, 0.25_f32]; 64]),
    };
    cmd_tx
        .push(EngineCommand::LoadPreviewClip {
            clip: clip2,
            auto_play: true,
        })
        .unwrap();

    {
        let inputs = [silent_in.as_slice()];
        let mut outputs = [out_bus.as_mut_slice()];
        graph.process_block(&inputs, &mut outputs, &mut monitor, 64);
    }
    assert_eq!(file_ret_rx.drain_drop(), 1);
    assert!((monitor[0][0] - 0.25).abs() < 1e-6);

    // StopPreview clears playing state
    cmd_tx.push(EngineCommand::StopPreview).unwrap();
    {
        let inputs = [silent_in.as_slice()];
        let mut outputs = [out_bus.as_mut_slice()];
        graph.process_block(&inputs, &mut outputs, &mut monitor, 64);
    }
    assert!(!playing_handle.load(Ordering::Acquire));
    assert_eq!(cursor_handle.load(Ordering::Acquire), 0);

    // Runtime config is never mutated by preview commands
    rt.send_command(EngineCommand::StopPreview).unwrap();
    assert_eq!(rt.config(), &config_before);
}
