//! Integration tests for root ADR 0208: SE pad removal, 0-frame clip guard, and normalized
//! SE queue input index resolution.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, SeButtonConfig, SeQueueConfig, SendTap,
    VoxidConfig,
};
use voxid::edit::{self, EditError};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, EngineCommand, EngineCommandQueue, FaultedSourceKind,
    RuntimeMode,
};
use voxid::file_source::{AudioFormat, DecodedAudioClip, SeQueueSlot, SymphoniaAudioDecoder};
use voxid::recording::write_wav_header_bytes;
use voxid::ui_state::WaveformRing;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0208-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn wav_bytes_f32_stereo_48k(frames: &[[f32; 2]]) -> Vec<u8> {
    let data_bytes = (frames.len() * 8) as u32;
    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(&write_wav_header_bytes(data_bytes));
    for frame in frames {
        bytes.extend_from_slice(&frame[0].to_le_bytes());
        bytes.extend_from_slice(&frame[1].to_le_bytes());
    }
    bytes
}

#[test]
fn adr0208_i1_i2_a1_symphonia_rejects_empty_resampled_clip_and_faults_se_load() {
    let decoder = SymphoniaAudioDecoder;

    // 0-frame WAV bytes are rejected with "0 frames" and without "end of stream".
    let zero_wav = wav_bytes_f32_stereo_48k(&[]);
    let err = decoder
        .decode_bytes(&zero_wav, Some(AudioFormat::Wav))
        .expect_err("0-frame WAV must fail Symphonia decoding");
    let msg = err.to_string().to_ascii_lowercase();
    assert!(msg.contains("0 frames"), "unexpected error message: {err}");
    assert!(
        !msg.contains("end of stream"),
        "error message must not mention end of stream: {err}"
    );

    // 0-packet / empty stream encoded as WAV with non-zero sample rate and 0 data bytes
    // via format_hint = None is also rejected with "0 frames".
    let err_no_hint = decoder
        .decode_bytes(&zero_wav, None)
        .expect_err("0-frame WAV without hint must fail");
    assert!(
        err_no_hint
            .to_string()
            .to_ascii_lowercase()
            .contains("0 frames")
    );

    // Minimal 1-frame valid audio succeeds.
    let one_frame_wav = wav_bytes_f32_stereo_48k(&[[0.25, -0.25]]);
    let clip = decoder
        .decode_bytes(&one_frame_wav, Some(AudioFormat::Wav))
        .expect("1-frame WAV must decode");
    assert!(!clip.frames.is_empty());

    // Runtime load_file_sources records FaultedSourceKind::SeButton for a 0-frame SE clip.
    let dir = temp_dir("fault-se");
    let zero_path = dir.join("empty.wav");
    fs::write(&zero_path, &zero_wav).unwrap();

    let mut cfg = VoxidConfig::default();
    let mut se_in = InputDevice::new("q-main", "SE Queue");
    se_in.source_kind = InputSourceKind::SeQueue;
    cfg.inputs.push(se_in);
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.se_queues.push(SeQueueConfig {
        id: "q-main".to_string(),
        name: "Main SE".to_string(),
        max_queue_len: 8,
    });
    cfg.se_buttons.push(SeButtonConfig {
        id: "se-empty".to_string(),
        label: "Empty SE".to_string(),
        queue_id: "q-main".to_string(),
        asset_path: zero_path.display().to_string(),
        shortcut: None,
    });

    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let failures = rt.load_file_sources(&decoder);
    assert!(
        failures.iter().any(|(id, _)| id == "se-empty"),
        "expected failure for se-empty, got {failures:?}"
    );
    assert!(
        rt.file_source_faults()
            .iter()
            .any(|f| { f.device_id == "se-empty" && f.source_kind == FaultedSourceKind::SeButton }),
        "expected FaultedSourceKind::SeButton fault, got {:?}",
        rt.file_source_faults()
    );

    // SeQueueSlot::fill_block skips empty clips and None slots without panicking.
    let empty_clip = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(Vec::<[f32; 2]>::new()),
    };
    let clip_table = vec![Some(empty_clip), None];
    let mut slot = SeQueueSlot::new(4);
    slot.enqueue(0).unwrap();
    slot.enqueue(1).unwrap();
    let mut out = vec![[1.0_f32, -1.0_f32]; 16];
    slot.fill_block(&mut out, &clip_table);
    assert!(out.iter().all(|f| *f == [0.0, 0.0]));
    assert_eq!(slot.active_count(), 0);
    assert_eq!(slot.queued_count(), 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0208_i3_a2_edit_remove_se_button_removes_target_and_rejects_missing() {
    let mut cfg = VoxidConfig::default();
    let mut se_in = InputDevice::new("q-main", "SE Queue");
    se_in.source_kind = InputSourceKind::SeQueue;
    cfg.inputs.push(se_in);
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.se_queues.push(SeQueueConfig {
        id: "q-main".to_string(),
        name: "Main SE".to_string(),
        max_queue_len: 8,
    });
    cfg.se_buttons = vec![
        SeButtonConfig {
            id: "se-a".to_string(),
            label: "A".to_string(),
            queue_id: "q-main".to_string(),
            asset_path: "a.wav".to_string(),
            shortcut: None,
        },
        SeButtonConfig {
            id: "se-b".to_string(),
            label: "B".to_string(),
            queue_id: "q-main".to_string(),
            asset_path: "b.wav".to_string(),
            shortcut: None,
        },
    ];

    let next = edit::remove_se_button(&cfg, "se-a").expect("remove existing button");
    assert_eq!(next.se_buttons.len(), 1);
    assert_eq!(next.se_buttons[0].id, "se-b");
    assert_eq!(next.se_queues.len(), 1);
    assert_eq!(next.se_queues[0].id, "q-main");
    assert_eq!(next.inputs.len(), 1);
    assert_eq!(next.inputs[0].id, "q-main");

    let err = edit::remove_se_button(&next, "se-missing")
        .expect_err("removing unknown SE button must fail");
    assert_eq!(
        err,
        EditError::SeButtonNotFound {
            id: "se-missing".to_string()
        }
    );
    assert_eq!(err.to_string(), "no SE button with id `se-missing`");

    let empty = edit::remove_se_button(&next, "se-b").expect("remove last button");
    assert!(empty.se_buttons.is_empty());
    assert_eq!(
        edit::remove_se_button(&empty, "se-b").unwrap_err(),
        EditError::SeButtonNotFound {
            id: "se-b".to_string()
        }
    );
}

#[test]
fn adr0208_i6_a4_audio_graph_resolves_se_queue_input_indices_in_normalized_order() {
    let mut cfg = VoxidConfig::default();
    let mic = InputDevice::new("mic-z", "Mic Z");
    let mut se_in = InputDevice::new("se-q-a", "SE A");
    se_in.source_kind = InputSourceKind::SeQueue;
    // Deliberately unnormalized order: "se-q-a" (index 0) comes before "mic-z" (index 1).
    // Lexicographical normalized order puts "mic-z" at index 0 and "se-q-a" at index 1.
    cfg.inputs = vec![se_in, mic];
    cfg.outputs = vec![
        OutputDevice::new("out-mic", "Out Mic"),
        OutputDevice::new("out-se", "Out SE"),
    ];
    cfg.sends = vec![
        MixerSend {
            input_id: "mic-z".to_string(),
            output_id: "out-mic".to_string(),
            level_db: 0.0,
            enabled: true,
            tap: SendTap::PostFader,
        },
        MixerSend {
            input_id: "se-q-a".to_string(),
            output_id: "out-se".to_string(),
            level_db: 0.0,
            enabled: true,
            tap: SendTap::PostFader,
        },
    ];
    cfg.se_queues = vec![SeQueueConfig {
        id: "se-q-a".to_string(),
        name: "SE A".to_string(),
        max_queue_len: 8,
    }];
    cfg.se_buttons = vec![SeButtonConfig {
        id: "btn-hit".to_string(),
        label: "Hit".to_string(),
        queue_id: "se-q-a".to_string(),
        asset_path: "hit.wav".to_string(),
        shortcut: None,
    }];

    let (mut cmd_tx, cmd_rx) = EngineCommandQueue::new(64);
    let (wf_tx, _wf_rx) = WaveformRing::new(16);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("build graph");

    // In normalized order, "mic-z" is index 0 and "se-q-a" is index 1.
    assert_eq!(graph.se_queue_input_indices(), &[Some(1)]);

    let clip = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.5_f32, -0.5_f32]; 128]),
    };
    cmd_tx
        .push(EngineCommand::SeLoadClip { clip_idx: 0, clip })
        .unwrap();
    cmd_tx
        .push(EngineCommand::SeEnqueue {
            queue_idx: 0,
            clip_idx: 0,
        })
        .unwrap();

    let zeros = vec![[0.0_f32, 0.0_f32]; 128];
    let mut out_mic = vec![[0.0_f32, 0.0_f32]; 128];
    let mut out_se = vec![[0.0_f32, 0.0_f32]; 128];
    let mut mon_buf = vec![[0.0_f32, 0.0_f32]; 128];
    graph.process_block(
        &[&zeros, &zeros],
        &mut [&mut out_mic, &mut out_se],
        &mut mon_buf,
        128,
    );

    let mic_peak = out_mic
        .iter()
        .fold(0.0_f32, |acc, f| acc.max(f[0].abs()).max(f[1].abs()));
    let se_peak = out_se
        .iter()
        .fold(0.0_f32, |acc, f| acc.max(f[0].abs()).max(f[1].abs()));
    assert!(
        se_peak > 0.2,
        "SE audio must be routed to out-se (se-q-a at normalized index 1), got se_peak={se_peak}, mic_peak={mic_peak}"
    );
    assert!(
        mic_peak < 1e-6,
        "SE audio must NOT leak into out-mic (mic-z at normalized index 0), got mic_peak={mic_peak}"
    );
}
