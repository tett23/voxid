//! Integration tests for root ADR 0213: separating foley loops from the BGM deck, loading
//! legacy TOML, and concurrent Foley mixing (on the ADR 0223 deck inputs).
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioFileSourceConfig, AudioTrackConfig, BgmTransitionMode, InputDevice, InputSourceKind,
    LoopAudioRole, MixerSend, OutputDevice, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineCommand, IpcRequest, IpcResponse, RuntimeMode};
use voxid::file_source::DecodedAudioClip;
use voxid::mixer::StereoFrame;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0213-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_const_wav(path: &Path, sample_val: f32, frames: usize) {
    let sample_i16 = (sample_val.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
    let data_bytes = (frames * 2 * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&48_000_u32.to_le_bytes());
    out.extend_from_slice(&(48_000_u32 * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for _ in 0..frames {
        out.extend_from_slice(&sample_i16.to_le_bytes());
        out.extend_from_slice(&sample_i16.to_le_bytes());
    }
    fs::write(path, out).unwrap();
}

fn make_const_clip(val: f32, frames: usize) -> DecodedAudioClip {
    DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: vec![[val, val]; frames].into(),
    }
}

fn track(id: &str, path: &str) -> AudioTrackConfig {
    AudioTrackConfig {
        playback_mode: Default::default(),
        id: id.to_string(),
        name: id.to_string(),
        path: path.to_string(),
    }
}

fn deck_input(id: &str, kind: InputSourceKind) -> InputDevice {
    let mut dev = InputDevice::new(id, id);
    dev.source_kind = kind;
    dev
}

#[test]
fn adr0213_i1_a1_legacy_toml_defaults_loop_audio_role_to_bgm() {
    // `role` was omitted for BGM, and files older than ADR 0213 never had it.
    let legacy = |role: LoopAudioRole| {
        let mut input = InputDevice::new("loop", "Loop");
        input.source_kind = InputSourceKind::LoopAudio;
        input.audio_file = Some(AudioFileSourceConfig {
            path: "a.wav".to_string(),
            auto_play: false,
            role,
        });
        let cfg = VoxidConfig {
            inputs: vec![input],
            ..VoxidConfig::default()
        };
        let text = toml::to_string(&cfg).unwrap();
        assert_eq!(text.contains("role ="), role == LoopAudioRole::Foley);
        text
    };
    let cfg =
        VoxidConfig::from_toml_str(&legacy(LoopAudioRole::Bgm)).expect("legacy TOML must parse");
    assert_eq!(cfg.bgm_deck.tracks.len(), 1);
    assert!(cfg.foley_loops.tracks.is_empty());
    assert!(cfg.has_enabled_bgm_deck_input());

    let cfg = VoxidConfig::from_toml_str(&legacy(LoopAudioRole::Foley)).unwrap();
    assert!(cfg.bgm_deck.tracks.is_empty());
    assert_eq!(cfg.foley_loops.tracks.len(), 1);
    assert!(!cfg.has_enabled_bgm_deck_input());
    assert!(cfg.has_enabled_foley_loops_input());
}

#[test]
fn adr0213_i2_a1_foley_loops_excluded_from_bgm_deck_and_commands() {
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.inputs = vec![deck_input("foley", InputSourceKind::FoleyLoops)];
    cfg.foley_loops.tracks = vec![track("foley-1", "rain.wav"), track("foley-2", "wind.wav")];

    assert!(!cfg.has_enabled_bgm_deck_input());
    assert!(cfg.has_enabled_foley_loops_input());

    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    assert_eq!(rt.bgm_track_index("foley-1"), None);
    assert_eq!(rt.bgm_track_index("foley-2"), None);

    assert!(matches!(
        rt.bgm_play(Some("foley-1"), Some(BgmTransitionMode::Instant), None),
        Err(voxid::engine::EngineError::InvalidConfig(_))
    ));
    assert!(matches!(
        rt.bgm_play(None, None, None),
        Err(voxid::engine::EngineError::InvalidConfig(_))
    ));
    assert!(matches!(
        rt.bgm_switch("foley-2", Some(BgmTransitionMode::Instant), None),
        Err(voxid::engine::EngineError::InvalidConfig(_))
    ));
    assert!(matches!(
        rt.bgm_stop(Some(BgmTransitionMode::Instant), None),
        Err(voxid::engine::EngineError::InvalidConfig(_))
    ));
    assert!(matches!(
        rt.bgm_set_fade(1.5),
        Err(voxid::engine::EngineError::InvalidConfig(_))
    ));

    #[cfg(feature = "ipc")]
    {
        for req in [
            IpcRequest::BgmPlay {
                track_id: Some("foley-1".to_string()),
                mode: Some(BgmTransitionMode::Instant),
                fade_seconds: None,
            },
            IpcRequest::BgmSwitch {
                track_id: "foley-2".to_string(),
                mode: Some(BgmTransitionMode::Instant),
                fade_seconds: None,
            },
            IpcRequest::BgmStop {
                mode: Some(BgmTransitionMode::Instant),
                fade_seconds: None,
            },
            IpcRequest::BgmSetFade { fade_seconds: 1.5 },
        ] {
            let resp = rt.handle_bgm_se_ipc_request(&req);
            assert!(
                matches!(resp, Some(IpcResponse::Error { .. })),
                "expected IPC error for Foley-only config, got {resp:?}"
            );
        }
    }
}

#[test]
fn adr0213_i3_a1_concurrent_foley_loops_mix_in_process_block_independent_of_bgm() {
    let dir = temp_dir("mix");
    let f1_wav = dir.join("f1.wav");
    let f2_wav = dir.join("f2.wav");
    let bgm_wav = dir.join("bgm.wav");
    write_const_wav(&f1_wav, 0.2, 256);
    write_const_wav(&f2_wav, 0.3, 256);
    write_const_wav(&bgm_wav, 0.4, 256);

    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.inputs = vec![
        deck_input("foley", InputSourceKind::FoleyLoops),
        deck_input("bgm", InputSourceKind::BgmDeck),
    ];
    cfg.foley_loops.tracks = vec![
        track("foley-1", &f1_wav.to_string_lossy()),
        track("foley-2", &f2_wav.to_string_lossy()),
    ];
    cfg.bgm_deck.tracks = vec![track("bgm-1", &bgm_wav.to_string_lossy())];
    for id in ["foley", "bgm"] {
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }

    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    assert_eq!(rt.bgm_track_index("foley-1"), None);
    assert_eq!(rt.bgm_track_index("foley-2"), None);
    assert_eq!(rt.bgm_track_index("bgm-1"), Some(0));

    // Load exact constant clips directly so i16 quantization does not blur the assertions.
    let mut graph = rt.take_graph().unwrap();
    rt.send_command(EngineCommand::FoleyLoadClip {
        track_idx: 0,
        clip: make_const_clip(0.2, 256),
    })
    .unwrap();
    rt.send_command(EngineCommand::FoleyLoadClip {
        track_idx: 1,
        clip: make_const_clip(0.3, 256),
    })
    .unwrap();
    rt.send_command(EngineCommand::BgmLoadClip {
        track_idx: 0,
        clip: make_const_clip(0.4, 256),
    })
    .unwrap();

    // Enable both Foley loops concurrently.
    rt.foley_play("foley-1", true).unwrap();
    rt.foley_play("foley-2", true).unwrap();

    let mut bus_out = vec![StereoFrame::default(); 64];
    let mut monitor = vec![StereoFrame::default(); 64];
    {
        let mut outs = [bus_out.as_mut_slice()];
        graph.process_block(&[], &mut outs, &mut monitor, 64);
    }
    let sample = bus_out[32][0];
    assert!(
        (sample - 0.5).abs() < 1e-4,
        "expected concurrent Foley sum 0.5, got {sample}"
    );

    // Start BGM track: output must be 0.2 + 0.3 + 0.4 = 0.9.
    rt.bgm_play(Some("bgm-1"), Some(BgmTransitionMode::Instant), None)
        .unwrap();
    {
        let mut outs = [bus_out.as_mut_slice()];
        graph.process_block(&[], &mut outs, &mut monitor, 64);
    }
    let sample_with_bgm = bus_out[32][0];
    assert!(
        (sample_with_bgm - 0.9).abs() < 1e-4,
        "expected Foley + BGM sum 0.9, got {sample_with_bgm}"
    );

    // Foley cannot be targeted by bgm_switch, and stopping BGM leaves both Foley loops playing.
    assert!(matches!(
        rt.bgm_switch("foley-1", Some(BgmTransitionMode::Instant), None),
        Err(voxid::engine::EngineError::InvalidConfig(_))
    ));
    rt.bgm_stop(Some(BgmTransitionMode::Instant), None).unwrap();
    {
        let mut outs = [bus_out.as_mut_slice()];
        graph.process_block(&[], &mut outs, &mut monitor, 64);
    }
    let sample_after_stop = bus_out[32][0];
    assert!(
        (sample_after_stop - 0.5).abs() < 1e-4,
        "expected Foley sum 0.5 after BGM stop, got {sample_after_stop}"
    );

    let _ = fs::remove_dir_all(&dir);
}
