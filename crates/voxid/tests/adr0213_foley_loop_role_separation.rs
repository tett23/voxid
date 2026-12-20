//! Integration tests for root ADR 0213: separating Foley-role `LoopAudio` inputs from the
//! BGM deck, backwards-compatible `serde(default)` TOML loading, and concurrent Foley mixing.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioFileSourceConfig, BgmTransitionMode, InputDevice, InputSourceKind, LoopAudioRole,
    MixerSend, OutputDevice, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineCommand, IpcRequest, IpcResponse, RuntimeMode};
use voxid::file_source::{DecodedAudioClip, FilePlaybackMode};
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

fn make_loop_input(
    id: &str,
    name: &str,
    path: &str,
    auto_play: bool,
    role: LoopAudioRole,
) -> InputDevice {
    let mut dev = InputDevice::new(id, name);
    dev.source_kind = InputSourceKind::LoopAudio;
    dev.audio_file = Some(AudioFileSourceConfig {
        path: path.to_string(),
        auto_play,
        role,
    });
    dev
}

#[test]
fn adr0213_i1_a1_legacy_toml_defaults_loop_audio_role_to_bgm() {
    let mut seed = VoxidConfig::default();
    seed.outputs.push(OutputDevice::new("main", "Main"));
    seed.inputs.push(make_loop_input(
        "bgm-legacy",
        "Legacy BGM",
        "legacy.wav",
        false,
        LoopAudioRole::Bgm,
    ));
    let serialized = seed.to_toml_string().expect("serialize config");
    assert!(
        !serialized.contains("role ="),
        "default Bgm role must be omitted when serializing: {serialized}"
    );

    let cfg = VoxidConfig::from_toml_str(&serialized).expect("legacy TOML must parse");
    let dev = &cfg.inputs[0];
    assert_eq!(dev.loop_audio_role(), Some(LoopAudioRole::Bgm));
    assert!(dev.is_bgm_loop_audio());
    assert!(!dev.is_foley_loop_audio());
    assert!(cfg.has_enabled_loop_audio_input());
    assert!(cfg.is_loop_audio_input_enabled("bgm-legacy"));
    assert!(!cfg.has_enabled_foley_loop_audio_input());

    let mut foley_cfg = cfg.clone();
    foley_cfg.inputs[0].audio_file.as_mut().unwrap().role = LoopAudioRole::Foley;
    let foley_toml = foley_cfg.to_toml_string().expect("serialize foley config");
    assert!(foley_toml.contains("role = \"foley\""));
    let reloaded = VoxidConfig::from_toml_str(&foley_toml).expect("reload foley TOML");
    assert!(reloaded.inputs[0].is_foley_loop_audio());
    assert!(!reloaded.has_enabled_loop_audio_input());
    assert!(reloaded.has_enabled_foley_loop_audio_input());
}

#[test]
fn adr0213_i2_a1_foley_loops_excluded_from_bgm_deck_and_commands() {
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg.inputs = vec![
        make_loop_input("foley-1", "Rain", "rain.wav", false, LoopAudioRole::Foley),
        make_loop_input("foley-2", "Wind", "wind.wav", false, LoopAudioRole::Foley),
    ];

    assert!(!cfg.has_enabled_loop_audio_input());
    assert!(!cfg.is_loop_audio_input_enabled("foley-1"));
    assert!(!cfg.is_loop_audio_input_enabled("foley-2"));
    assert!(cfg.has_enabled_foley_loop_audio_input());
    assert!(cfg.is_foley_loop_audio_input_enabled("foley-1"));
    assert!(cfg.is_foley_loop_audio_input_enabled("foley-2"));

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
        make_loop_input(
            "foley-1",
            "Rain",
            &f1_wav.to_string_lossy(),
            false,
            LoopAudioRole::Foley,
        ),
        make_loop_input(
            "foley-2",
            "Wind",
            &f2_wav.to_string_lossy(),
            false,
            LoopAudioRole::Foley,
        ),
        make_loop_input(
            "bgm-1",
            "Theme",
            &bgm_wav.to_string_lossy(),
            false,
            LoopAudioRole::Bgm,
        ),
    ];
    for id in ["foley-1", "foley-2", "bgm-1"] {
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

    let f1_id = rt.input_id("foley-1").unwrap();
    let f2_id = rt.input_id("foley-2").unwrap();
    let bgm_id = rt.input_id("bgm-1").unwrap();

    // Load exact constant clips directly so i16 quantization does not blur the assertions.
    let mut graph = rt.take_graph().unwrap();
    rt.send_command(EngineCommand::LoadFileClip {
        id: f1_id,
        mode: FilePlaybackMode::Loop,
        clip: make_const_clip(0.2, 256),
        auto_play: false,
    })
    .unwrap();
    rt.send_command(EngineCommand::LoadFileClip {
        id: f2_id,
        mode: FilePlaybackMode::Loop,
        clip: make_const_clip(0.3, 256),
        auto_play: false,
    })
    .unwrap();
    rt.send_command(EngineCommand::BgmLoadClip {
        track_idx: 0,
        clip: make_const_clip(0.4, 256),
    })
    .unwrap();
    rt.send_command(EngineCommand::LoadFileClip {
        id: bgm_id,
        mode: FilePlaybackMode::Loop,
        clip: make_const_clip(0.4, 256),
        auto_play: false,
    })
    .unwrap();

    // Enable both Foley loops concurrently.
    rt.send_command(EngineCommand::SetLoopPlaying {
        id: f1_id,
        playing: true,
    })
    .unwrap();
    rt.send_command(EngineCommand::SetLoopPlaying {
        id: f2_id,
        playing: true,
    })
    .unwrap();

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
