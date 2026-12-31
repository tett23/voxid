//! Tests for root ADR 0238: the audio graph publishes what the decks play, and
//! `AudioEngineRuntime::playback_snapshot` reads it.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use voxid::config::{
    AudioTrackConfig, BgmTransitionMode, InputDevice, InputSourceKind, OutputDevice, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, BgmPlaybackPhase, EngineCommand, IpcRequest, IpcResponse,
    PlaybackSnapshot, RuntimeMode,
};
use voxid::file_source::DecodedAudioClip;
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const BLOCK: usize = 256;
/// Shortest fade the deck allows: 0.1 s at 48 kHz.
const FADE_FRAMES: usize = 4_800;

use BgmPlaybackPhase::{FadingOut, Playing, Stopped};

fn tracks(ids: &[&str]) -> Vec<AudioTrackConfig> {
    ids.iter()
        .map(|id| AudioTrackConfig {
            playback_mode: Default::default(),
            id: (*id).to_string(),
            name: format!("Name {id}"),
            path: format!("/missing/{id}.wav"),
        })
        .collect()
}

fn config(bgm: &[&str], foley: &[&str]) -> VoxidConfig {
    let deck = |id: &str, kind| {
        let mut input = InputDevice::new(id, id);
        input.source_kind = kind;
        input
    };
    let mut cfg = VoxidConfig {
        inputs: vec![
            deck("bgm-deck", InputSourceKind::BgmDeck),
            deck("foley-loops", InputSourceKind::FoleyLoops),
        ],
        outputs: vec![OutputDevice::new("out-1", "Out 1")],
        ..VoxidConfig::default()
    };
    cfg.bgm_deck.tracks = tracks(bgm);
    cfg.foley_loops.tracks = tracks(foley);
    cfg
}

fn clip(frames: usize) -> DecodedAudioClip {
    DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.1, 0.1]; frames]),
    }
}

/// Runtime whose tracks all have audio data, except those named in `silent`, which have none.
fn runtime(bgm: &[&str], foley: &[&str], silent: &[&str]) -> AudioEngineRuntime {
    let mut rt =
        AudioEngineRuntime::new_in_process(config(bgm, foley), RuntimeMode::HeadlessDaemon)
            .unwrap();
    for (track_idx, id) in bgm.iter().enumerate() {
        if !silent.contains(id) {
            let clip = clip(1_000);
            rt.send_command(EngineCommand::BgmLoadClip { track_idx, clip })
                .unwrap();
        }
    }
    for (track_idx, id) in foley.iter().enumerate() {
        if !silent.contains(id) {
            let clip = clip(1_000);
            rt.send_command(EngineCommand::FoleyLoadClip { track_idx, clip })
                .unwrap();
        }
    }
    process(&mut rt, BLOCK);
    rt
}

fn process(rt: &mut AudioEngineRuntime, frames: usize) {
    let mut out = vec![[0.0; 2]; frames];
    let mut monitor = vec![[0.0; 2]; frames];
    assert_eq!(
        rt.process_block(&[], &mut [&mut out], &mut monitor, frames),
        frames
    );
}

/// Processes `frames` frames in blocks.
fn process_total(rt: &mut AudioEngineRuntime, frames: usize) {
    for _ in 0..frames / BLOCK {
        process(rt, BLOCK);
    }
    if !frames.is_multiple_of(BLOCK) {
        process(rt, frames % BLOCK);
    }
}

fn play(rt: &mut AudioEngineRuntime, id: &str, mode: BgmTransitionMode) {
    rt.bgm_switch(id, Some(mode), Some(0.1)).unwrap();
}

fn stop(rt: &mut AudioEngineRuntime, mode: BgmTransitionMode) {
    rt.bgm_stop(Some(mode), Some(0.1)).unwrap();
}

#[track_caller]
fn assert_bgm(rt: &AudioEngineRuntime, phase: BgmPlaybackPhase, track_id: Option<&str>) {
    let snap = rt.playback_snapshot();
    assert_eq!(
        (snap.bgm_phase, snap.bgm_track_id.as_deref()),
        (phase, track_id)
    );
}

#[test]
fn adr0238_i1_bgm_snapshot_follows_deck() {
    use BgmTransitionMode::{Fade, Instant};

    // No tracks.
    let mut rt = runtime(&[], &[], &[]);
    let empty = PlaybackSnapshot {
        settled: true,
        bgm_phase: Stopped,
        bgm_track_id: None,
        foley_playing: Vec::new(),
    };
    assert_eq!(rt.playback_snapshot(), empty);
    // The daemon answers with the same function.
    assert_eq!(
        rt.handle_bgm_se_ipc_request(&IpcRequest::PlaybackStatus),
        Some(IpcResponse::Playback(empty))
    );

    let mut rt = runtime(&["a", "b", "silent"], &[], &["silent"]);
    assert_bgm(&rt, Stopped, None);
    play(&mut rt, "a", Instant);
    process(&mut rt, BLOCK);
    assert_bgm(&rt, Playing, Some("a"));

    // A cross-fade names its destination during and after the fade.
    play(&mut rt, "b", Fade);
    process(&mut rt, BLOCK);
    assert_bgm(&rt, Playing, Some("b"));
    process_total(&mut rt, FADE_FRAMES);
    assert_bgm(&rt, Playing, Some("b"));

    // The fade-out lasts until the block that contains its last sample.
    stop(&mut rt, Fade);
    process_total(&mut rt, FADE_FRAMES - 1);
    assert_bgm(&rt, FadingOut, Some("b"));
    process(&mut rt, 1);
    assert_bgm(&rt, Stopped, None);

    // A fade-in from silence already plays, and stopping it keeps nothing.
    play(&mut rt, "a", Fade);
    process(&mut rt, BLOCK);
    assert_bgm(&rt, Playing, Some("a"));
    stop(&mut rt, Instant);
    process(&mut rt, BLOCK);
    assert_bgm(&rt, Stopped, None);

    // A track without audio data does not start, and leaves the deck as it was.
    for mode in [Instant, Fade] {
        play(&mut rt, "silent", mode);
        process(&mut rt, BLOCK);
        assert_bgm(&rt, Stopped, None);
    }
    play(&mut rt, "a", Instant);
    play(&mut rt, "silent", Fade);
    process(&mut rt, BLOCK);
    assert_bgm(&rt, Playing, Some("a"));

    // A clip that decoded to nothing is not playing either.
    rt.send_command(EngineCommand::BgmLoadClip {
        track_idx: 2,
        clip: clip(0),
    })
    .unwrap();
    play(&mut rt, "silent", Fade);
    process(&mut rt, BLOCK);
    assert_bgm(&rt, Playing, Some("a"));
    process_total(&mut rt, FADE_FRAMES);
    assert_bgm(&rt, Stopped, None);
}

#[test]
fn adr0238_i2_foley_snapshot_lists_playing_loops() {
    let ids = ["f1", "f2", "f3", "silent"];
    let mut rt = runtime(&[], &ids, &["silent"]);
    let playing = |rt: &AudioEngineRuntime| rt.playback_snapshot().foley_playing;
    assert!(playing(&rt).is_empty());

    rt.foley_play("f2", true).unwrap();
    process(&mut rt, BLOCK);
    assert_eq!(playing(&rt), ["f2"]);

    // All of them, started in another order; the answer keeps the config order.
    for id in ["silent", "f3", "f1"] {
        rt.foley_play(id, true).unwrap();
    }
    process(&mut rt, BLOCK);
    assert_eq!(playing(&rt), ["f1", "f2", "f3"]);

    rt.send_command(EngineCommand::FoleyLoadClip {
        track_idx: 3,
        clip: clip(0),
    })
    .unwrap();
    rt.foley_play("silent", true).unwrap();
    rt.foley_play("f2", false).unwrap();
    process(&mut rt, BLOCK);
    assert_eq!(playing(&rt), ["f1", "f3"]);
}

#[test]
fn adr0238_i3_publishing_does_not_allocate() {
    use BgmTransitionMode::{Fade, Instant};

    let mut rt = runtime(&["a", "b"], &["f1", "f2"], &[]);
    let mut out = vec![[0.0; 2]; BLOCK];
    let mut monitor = vec![[0.0; 2]; BLOCK];
    let mut phases = Vec::new();
    let mut counted = |rt: &mut AudioEngineRuntime, blocks: usize| {
        reset_thread_counters();
        for _ in 0..blocks {
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out];
            set_thread_counting(true);
            rt.process_block(&[], &mut outputs, &mut monitor, BLOCK);
            set_thread_counting(false);
        }
        assert_eq!((thread_alloc_count(), thread_dealloc_count()), (0, 0));
        phases.push(rt.playback_snapshot().bgm_phase);
    };

    play(&mut rt, "a", Instant);
    rt.foley_play("f1", true).unwrap();
    rt.foley_play("f2", true).unwrap();
    counted(&mut rt, 4);
    play(&mut rt, "b", Fade);
    counted(&mut rt, 4);
    stop(&mut rt, Fade);
    counted(&mut rt, 4);
    counted(&mut rt, FADE_FRAMES / BLOCK + 1);
    rt.foley_play("f1", false).unwrap();
    stop(&mut rt, Instant);
    counted(&mut rt, 1);
    assert_eq!(phases, [Playing, Playing, FadingOut, Stopped, Stopped]);
}

#[test]
fn adr0238_i4_settled_only_after_commands_applied() {
    use BgmTransitionMode::Instant;

    let mut rt = runtime(&["a", "b"], &["f1"], &[]);
    let commands = [
        (
            EngineCommand::BgmPlay {
                track_idx: Some(0),
                mode: Instant,
                fade_seconds: 0.1,
            },
            (Playing, Some("a"), vec![]),
        ),
        (
            EngineCommand::BgmSwitch {
                track_idx: 1,
                mode: Instant,
                fade_seconds: 0.1,
            },
            (Playing, Some("b"), vec![]),
        ),
        (
            EngineCommand::FoleyLoopPlay {
                track_idx: 0,
                playing: true,
            },
            (Playing, Some("b"), vec!["f1"]),
        ),
        (
            EngineCommand::BgmStop {
                mode: Instant,
                fade_seconds: 0.1,
            },
            (Stopped, None, vec!["f1"]),
        ),
    ];
    for (command, (phase, track, foley)) in commands {
        assert!(command.is_deck_playback());
        let before = rt.playback_snapshot();
        assert!(before.settled);
        rt.send_command(command).unwrap();
        assert_eq!(
            rt.playback_snapshot(),
            PlaybackSnapshot {
                settled: false,
                ..before
            }
        );
        process(&mut rt, BLOCK);
        assert_eq!(
            rt.playback_snapshot(),
            PlaybackSnapshot {
                settled: true,
                bgm_phase: phase,
                bgm_track_id: track.map(str::to_string),
                foley_playing: foley.into_iter().map(str::to_string).collect(),
            }
        );
    }

    // Commands that do not start or stop a deck leave it settled.
    let other = EngineCommand::BgmSetFade { fade_seconds: 1.0 };
    assert!(!other.is_deck_playback());
    rt.send_command(other).unwrap();
    assert!(rt.playback_snapshot().settled);

    // A command the full queue rejects is not counted. It never rejects a stop (root ADR 0287).
    while rt
        .send_command(EngineCommand::BgmSetFade { fade_seconds: 1.0 })
        .is_ok()
    {}
    assert!(rt.bgm_play(None, Some(Instant), None).is_err());
    assert!(rt.playback_snapshot().settled);
}

/// Runs the graph on its own thread until `stop` is set, as the audio thread does.
fn spawn_audio(mut graph: AudioGraph, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut out = vec![[0.0; 2]; 32];
        let mut monitor = vec![[0.0; 2]; 32];
        while !stop.load(Ordering::Relaxed) {
            graph.process_block(&[], &mut [&mut out], &mut monitor, 32);
            std::thread::yield_now();
        }
    })
}

#[test]
fn adr0238_i4_concurrent_reads_see_applied_state() {
    use BgmTransitionMode::Instant;

    let mut rt = runtime(&["a", "b"], &["f1"], &[]);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let audio = spawn_audio(rt.take_graph().unwrap(), Arc::clone(&stop_flag));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    for round in 0..2_000 {
        let expected = match round % 3 {
            0 => {
                play(&mut rt, "a", Instant);
                (Playing, Some("a"))
            }
            1 => {
                play(&mut rt, "b", Instant);
                (Playing, Some("b"))
            }
            _ => {
                stop(&mut rt, Instant);
                (Stopped, None)
            }
        };
        let foley_on = round % 2 == 0;
        rt.foley_play("f1", foley_on).unwrap();
        loop {
            let snap = rt.playback_snapshot();
            if snap.settled {
                assert_eq!(
                    (snap.bgm_phase, snap.bgm_track_id.as_deref()),
                    expected,
                    "round {round}"
                );
                assert_eq!(snap.foley_playing.len(), usize::from(foley_on));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "round {round}");
            std::thread::yield_now();
        }
    }
    stop_flag.store(true, Ordering::Relaxed);
    audio.join().unwrap();
}

#[test]
fn adr0238_i5_rebuild_keeps_published_state() {
    use BgmTransitionMode::{Fade, Instant};

    let start = || {
        let mut rt = runtime(&["a", "b"], &["f1", "f2"], &[]);
        play(&mut rt, "b", Instant);
        rt.foley_play("f1", true).unwrap();
        rt.foley_play("f2", true).unwrap();
        process(&mut rt, BLOCK);
        rt
    };
    let foley = |rt: &AudioEngineRuntime| rt.playback_snapshot().foley_playing;

    // Tracks added before the playing one, and the order changed.
    for (bgm, foley_tracks) in [
        (&["new", "a", "b"][..], &["new-f", "f1", "f2"][..]),
        (&["b", "a"], &["f2", "f1"]),
    ] {
        let mut rt = start();
        rt.reload_config(config(bgm, foley_tracks)).unwrap();
        let after_reload = rt.playback_snapshot();
        assert!(after_reload.settled);
        assert_bgm(&rt, Playing, Some("b"));
        let expected: Vec<&str> = foley_tracks
            .iter()
            .copied()
            .filter(|id| *id != "new-f")
            .collect();
        assert_eq!(foley(&rt), expected);
        process(&mut rt, BLOCK);
        assert_eq!(rt.playback_snapshot(), after_reload);
    }

    // The playing tracks are gone.
    let mut rt = start();
    rt.reload_config(config(&["a"], &["f2"])).unwrap();
    assert_bgm(&rt, Stopped, None);
    assert_eq!(foley(&rt), ["f2"]);

    // A fade-out keeps going.
    let mut rt = start();
    stop(&mut rt, Fade);
    process(&mut rt, BLOCK);
    rt.reload_config(config(&["b"], &[])).unwrap();
    assert_bgm(&rt, FadingOut, Some("b"));
    assert!(foley(&rt).is_empty());

    // A command still in the queue stays unapplied across the rebuild.
    let mut rt = start();
    stop(&mut rt, Instant);
    rt.reload_config(config(&["a", "b", "new"], &["f1", "f2"]))
        .unwrap();
    assert!(!rt.playback_snapshot().settled);
    assert_bgm(&rt, Playing, Some("b"));
    process(&mut rt, BLOCK);
    assert!(rt.playback_snapshot().settled);
    assert_bgm(&rt, Stopped, None);
}

#[cfg(feature = "ipc")]
#[test]
fn adr0238_i10_status_wire_layout_unchanged() {
    use voxid::config::HowlingProtectionMode;
    use voxid::engine::ipc_wire::encode_status_resp;
    use voxid::ui_state::{AudioEngineStatus, DeviceLatencyMetrics, IoClockMode};

    assert_eq!(voxid::engine::IPC_PROTOCOL_VERSION, 1);
    let status = AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 256,
        estimated_latency_ms: 1.5,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: 1,
            device_latency_frames: 2,
            safety_offset_frames: 3,
            graph_latency_frames: 4,
            input_device_latency_frames: 5,
            asrc_buffer_frames: 6,
        },
        clock_mode: IoClockMode::OutputCallbackDirect,
        howling_mode: HowlingProtectionMode::Off,
        howling_tripped: true,
        current_attenuation_db: -2.0,
        recording_active: true,
        recording_elapsed_ms: 0x0102,
        recording_dropped_frames: 7,
        recording_output_path: Some("a.wav".to_string()),
        recording_start_path: None,
        recording_error: None,
        config_revision: 9,
    };
    #[rustfmt::skip]
    let expected: Vec<u8> = vec![
        1,
        0x80, 0xBB, 0, 0,
        0, 1, 0, 0,
        0, 0, 0xC0, 0x3F,
        1, 0, 0, 0,  2, 0, 0, 0,  3, 0, 0, 0,
        4, 0, 0, 0,  5, 0, 0, 0,  6, 0, 0, 0,
        1,
        2,
        1,
        0, 0, 0, 0xC0,
        1,
        2, 1, 0, 0, 0, 0, 0, 0,
        7, 0, 0, 0, 0, 0, 0, 0,
        9, 0, 0, 0, 0, 0, 0, 0,
        1,
        5, 0, 0, 0, b'a', b'.', b'w', b'a', b'v',
    ];
    assert_eq!(encode_status_resp(&status).unwrap(), expected);
}

#[cfg(feature = "ipc")]
#[test]
fn adr0238_playback_travels_in_the_json_frame() {
    use voxid::engine::IpcFrameKind;
    use voxid::engine::ipc::{
        decode_frame_to_request, decode_frame_to_response, encode_request_to_frame,
        encode_response_to_frame,
    };

    let (kind, body) = encode_request_to_frame(&IpcRequest::PlaybackStatus).unwrap();
    assert_eq!(kind, IpcFrameKind::LegacyJsonReq);
    assert_eq!(
        decode_frame_to_request(kind, &body).unwrap(),
        IpcRequest::PlaybackStatus
    );
    let answer = IpcResponse::Playback(PlaybackSnapshot {
        settled: true,
        bgm_phase: FadingOut,
        bgm_track_id: Some("a".to_string()),
        foley_playing: vec!["f1".to_string()],
    });
    let (kind, body) = encode_response_to_frame(&answer).unwrap();
    assert_eq!(kind, IpcFrameKind::LegacyJsonResp);
    assert_eq!(decode_frame_to_response(kind, &body).unwrap(), answer);
}
