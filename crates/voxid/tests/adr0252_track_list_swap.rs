//! Tests for root ADR 0252: a change of the track lists alone reaches the running audio graph
//! without reopening the audio devices.
#![cfg(not(target_arch = "wasm32"))]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioGraphConfig, AudioTrackConfig, BgmTransitionMode, InputDevice, InputSourceKind, MixerSend,
    OutputDevice, SendTap, VoxidConfig,
};
use voxid::edit::{self, TrackDeck};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, BgmPlaybackPhase, EngineCommand, EngineError, EngineReconciler,
    ReconcilePlan, RuntimeMode, commit_config_on_runtime,
};
use voxid::mixer::StereoFrame;
use voxid::recording::write_wav_header_bytes;

use BgmPlaybackPhase::{FadingOut, Playing, Stopped};
use BgmTransitionMode::{Fade, Instant};

const BLOCK: usize = 256;
/// Longer than the shortest fade (4,800 frames), shorter than what the tests render.
const CLIP_FRAMES: usize = 7_001;
const MIC: StereoFrame = [0.01, -0.01];

/// Directory of the audio files of one test, removed at the end.
struct Assets(PathBuf);

impl Assets {
    fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("v0252-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Writes a clip in which every frame differs, so a wrong track or position shows up.
    fn track(&self, id: &str) -> AudioTrackConfig {
        let path = self.0.join(format!("{id}.wav"));
        if !path.exists() {
            let mut bytes = write_wav_header_bytes((CLIP_FRAMES * 8) as u32).to_vec();
            for frame in clip_frames(id) {
                bytes.extend(frame.iter().flat_map(|s| s.to_le_bytes()));
            }
            std::fs::write(&path, bytes).unwrap();
        }
        AudioTrackConfig {
            playback_mode: Default::default(),
            id: id.to_string(),
            name: format!("Name {id}"),
            path: path.display().to_string(),
        }
    }

    fn tracks(&self, ids: &[&str]) -> Vec<AudioTrackConfig> {
        ids.iter().map(|id| self.track(id)).collect()
    }
}

impl Drop for Assets {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn clip_frames(id: &str) -> Vec<StereoFrame> {
    let ids = ["a", "b", "new", "other", "f1", "f2", "new-f"];
    let level = (1 + ids.iter().position(|known| *known == id).unwrap()) as f32 * 0.06;
    (0..CLIP_FRAMES)
        .map(|i| {
            let ramp = i as f32 / CLIP_FRAMES as f32 * 0.05;
            [level + ramp, -level - ramp]
        })
        .collect()
}

fn input(id: &str, kind: InputSourceKind) -> InputDevice {
    let mut input = InputDevice::new(id, id);
    input.source_kind = kind;
    input
}

fn config(assets: &Assets, bgm: &[&str], foley: &[&str], node_graph: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig {
        inputs: vec![
            input("bgm-deck", InputSourceKind::BgmDeck),
            input("foley-loops", InputSourceKind::FoleyLoops),
            input("mic", InputSourceKind::Virtual),
        ],
        outputs: vec![OutputDevice::new("out-1", "Out 1")],
        ..VoxidConfig::default()
    };
    cfg.sends = cfg
        .inputs
        .iter()
        .map(|input| MixerSend {
            input_id: input.id.clone(),
            output_id: "out-1".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        })
        .collect();
    if node_graph {
        cfg.graph = Some(AudioGraphConfig::from_legacy_sends(&cfg));
    }
    cfg.bgm_deck.tracks = assets.tracks(bgm);
    cfg.foley_loops.tracks = assets.tracks(foley);
    cfg.normalized()
}

/// A runtime whose graph is on the audio side, as while a driver runs.
struct Rig<'a> {
    assets: &'a Assets,
    rt: AudioEngineRuntime,
    graph: AudioGraph,
}

impl<'a> Rig<'a> {
    fn new(assets: &'a Assets, bgm: &[&str], foley: &[&str], node_graph: bool) -> Self {
        let cfg = config(assets, bgm, foley, node_graph);
        let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
        let failures = rt.load_file_sources(&voxid::file_source::SymphoniaAudioDecoder);
        assert!(failures.is_empty(), "{failures:?}");
        let graph = rt.take_graph().unwrap();
        let mut rig = Self { assets, rt, graph };
        rig.render(4);
        rig
    }

    fn render(&mut self, blocks: usize) -> Vec<StereoFrame> {
        let silence = [[0.0; 2]; BLOCK];
        let mic = [MIC; BLOCK];
        (0..blocks)
            .flat_map(|_| {
                let mut out = vec![[0.0; 2]; BLOCK];
                let mut monitor = vec![[0.0; 2]; BLOCK];
                let inputs: [&[StereoFrame]; 3] = [&silence, &silence, &mic];
                self.graph
                    .process_block(&inputs, &mut [&mut out], &mut monitor, BLOCK);
                out.extend(monitor);
                out
            })
            .collect()
    }

    fn edited(&self, edit: impl FnOnce(&mut VoxidConfig)) -> VoxidConfig {
        let mut next = self.rt.config().clone();
        edit(&mut next);
        next
    }

    fn try_set_tracks(&mut self, bgm: &[&str], foley: &[&str]) -> Result<(), EngineError> {
        let (bgm, foley) = (self.assets.tracks(bgm), self.assets.tracks(foley));
        let next = self.edited(|cfg| {
            let active = &mut cfg.bgm_deck.active_track_id;
            active.take_if(|id| !bgm.iter().any(|track| track.id == *id));
            cfg.bgm_deck.tracks = bgm;
            cfg.foley_loops.tracks = foley;
        });
        commit_config_on_runtime(&mut self.rt, next, None).map(|_| ())
    }

    #[track_caller]
    fn set_tracks(&mut self, bgm: &[&str], foley: &[&str]) {
        self.try_set_tracks(bgm, foley).unwrap();
        assert_eq!(self.rt.take_backend_warnings(), Vec::<String>::new());
    }

    fn switch(&mut self, id: &str, mode: BgmTransitionMode) {
        self.rt.bgm_switch(id, Some(mode), Some(0.1)).unwrap();
    }

    fn stop(&mut self, mode: BgmTransitionMode) {
        self.rt.bgm_stop(Some(mode), Some(0.1)).unwrap();
    }

    fn bgm(&self) -> (BgmPlaybackPhase, Option<String>) {
        let snap = self.rt.playback_snapshot();
        (snap.bgm_phase, snap.bgm_track_id)
    }

    /// Track of the BGM deck heard in the next block, found from its samples.
    fn heard(&mut self, candidates: &[&str]) -> Vec<String> {
        let out = self.render(1);
        let first = out[0][0] - MIC[0];
        candidates
            .iter()
            .filter(|id| {
                let level = clip_frames(id)[0][0];
                (level..level + 0.05).contains(&(first + 1e-6))
            })
            .map(ToString::to_string)
            .collect()
    }
}

fn playing(id: &str) -> (BgmPlaybackPhase, Option<String>) {
    (Playing, Some(id.to_string()))
}

fn tracks_mut(cfg: &mut VoxidConfig, deck: TrackDeck) -> &mut Vec<AudioTrackConfig> {
    match deck {
        TrackDeck::Bgm => &mut cfg.bgm_deck.tracks,
        TrackDeck::Foley => &mut cfg.foley_loops.tracks,
    }
}

/// Whether the change stops and restarts the audio devices.
#[track_caller]
fn reopens(before: &VoxidConfig, after: &VoxidConfig) -> bool {
    match EngineReconciler::diff(before, after).unwrap() {
        ReconcilePlan::Structural {
            requires_stream_rebuild,
            output_driver_toggles,
            input_driver_toggles,
        } => {
            if !requires_stream_rebuild {
                assert!(output_driver_toggles.is_empty());
                assert!(input_driver_toggles.is_empty());
            }
            requires_stream_rebuild
        }
        plan => panic!("expected Structural, got {plan:?}"),
    }
}

#[test]
fn adr0252_i1_i9_plan_for_track_edits() {
    let assets = Assets::new();
    for node_graph in [false, true] {
        let base = config(&assets, &["a", "b"], &["f1", "f2"], node_graph);
        let edited = |edit: &dyn Fn(&mut VoxidConfig)| {
            let mut next = base.clone();
            edit(&mut next);
            next
        };

        // I1: only the track lists change.
        for deck in [TrackDeck::Bgm, TrackDeck::Foley] {
            let id = deck.tracks(&base)[0].id.clone();
            let (added, _) = edit::add_track(&base, deck, "New", "/new.wav").unwrap();
            let removed = edit::remove_track(&base, deck, &id).unwrap();
            let (moved, _) = edit::move_track(&base, deck, &id).unwrap();
            let relinked = edit::set_track_path(&base, deck, &id, "/other.wav").unwrap();
            let swapped = edited(&|cfg| tracks_mut(cfg, deck).swap(0, 1));
            let emptied = edited(&|cfg| tracks_mut(cfg, deck).clear());
            for next in [added, removed, moved, relinked, swapped, emptied.clone()] {
                assert!(!reopens(&base, &next), "{deck:?} {next:?}");
            }
            // The first track, when the deck input is there already.
            assert!(!reopens(&emptied, &base));
        }

        // I1: values that reach neither the devices nor the audio graph may change along with it.
        type Edit<'a> = (&'a str, &'a dyn Fn(&mut VoxidConfig));
        let harmless: [Edit; 4] = [
            ("active track", &|cfg| {
                cfg.bgm_deck.active_track_id = Some("b".to_string());
            }),
            ("transition mode", &|cfg| {
                cfg.bgm_deck.transition_mode = match cfg.bgm_deck.transition_mode {
                    Instant => Fade,
                    Fade => Instant,
                };
            }),
            ("track name", &|cfg| {
                cfg.bgm_deck.tracks[0].name = "Renamed".to_string();
            }),
            ("layout", &|cfg| cfg.ui_layout.deck_height_px += 10.0),
        ];
        for (name, edit) in harmless {
            let next = edited(&|cfg| {
                edit(cfg);
                cfg.bgm_deck.tracks.push(assets.track("new"));
            });
            assert!(!reopens(&base, &next), "{name}");
            // Without a change of the lists nothing is structural.
            let alone = EngineReconciler::diff(&base, &edited(edit)).unwrap();
            assert_eq!(alone, ReconcilePlan::NoOp, "{name}");
        }

        // I9: any other value reopens the devices, as before.
        let others: [Edit; 6] = [
            ("buffer", &|cfg| cfg.audio.buffer_frames *= 2),
            ("gain", &|cfg| cfg.inputs[0].gain_db = -6.0),
            ("mute", &|cfg| cfg.outputs[0].mute = true),
            ("enabled", &|cfg| cfg.inputs[0].enabled = false),
            ("fade", &|cfg| cfg.bgm_deck.fade_seconds += 1.0),
            ("master eq", &|cfg| {
                cfg.master_eq.bypass = !cfg.master_eq.bypass;
            }),
        ];
        for (name, edit) in others {
            let next = edited(&|cfg| {
                edit(cfg);
                cfg.foley_loops.tracks.push(assets.track("new"));
            });
            assert!(reopens(&base, &next), "{name}");
        }
    }

    // I9: the first track of a deck without an input adds the input too.
    let mut bare = config(&assets, &[], &[], false);
    bare.inputs.retain(|input| input.id == "mic");
    bare.sends.retain(|send| send.input_id == "mic");
    for deck in [TrackDeck::Bgm, TrackDeck::Foley] {
        let (first, _) = edit::add_track(&bare, deck, "First", "/first.wav").unwrap();
        assert!(reopens(&bare, &first), "{deck:?}");
        let (second, _) = edit::add_track(&first, deck, "Second", "/second.wav").unwrap();
        assert!(!reopens(&first, &second), "{deck:?}");
    }
}

#[test]
fn adr0252_i2_i3_playing_tracks_keep_their_samples() {
    type Step = fn(&mut Rig);
    let play_b: Step = |rig| {
        rig.switch("b", Instant);
        rig.render(3);
    };
    let cross_fade: Step = |rig| {
        rig.switch("a", Instant);
        rig.render(3);
        rig.switch("b", Fade);
        rig.render(3);
    };
    let fade_out: Step = |rig| {
        rig.switch("b", Instant);
        rig.render(3);
        rig.stop(Fade);
        rig.render(3);
    };
    let foley: Step = |rig| {
        for id in ["f1", "f2"] {
            rig.rt.foley_play(id, true).unwrap();
            rig.render(3);
        }
    };
    let all: Step = |rig| {
        rig.rt.foley_play("f2", true).unwrap();
        rig.switch("a", Instant);
        rig.render(3);
        rig.switch("b", Fade);
        rig.render(2);
    };
    let edits: [(&str, Step); 4] = [
        ("add before", |rig| {
            rig.set_tracks(&["new", "a", "b"], &["new-f", "f1", "f2"]);
        }),
        ("add after", |rig| {
            rig.set_tracks(&["a", "b", "new"], &["f1", "f2", "new-f"]);
        }),
        ("reorder", |rig| rig.set_tracks(&["b", "a"], &["f2", "f1"])),
        ("twice before the audio thread runs", |rig| {
            rig.set_tracks(&["new", "a", "b"], &["new-f", "f1", "f2"]);
            rig.set_tracks(&["b", "new", "a"], &["f2", "f1"]);
        }),
    ];

    let assets = Assets::new();
    for node_graph in [false, true] {
        for (setup_name, setup) in [
            ("play", play_b),
            ("cross-fade", cross_fade),
            ("fade-out", fade_out),
            ("foley", foley),
            ("all", all),
        ] {
            let start = || {
                let mut rig = Rig::new(&assets, &["a", "b"], &["f1", "f2"], node_graph);
                setup(&mut rig);
                rig
            };
            let expected = start().render(60);
            assert!(expected.iter().any(|f| f[0].abs() > 0.02), "{setup_name}");
            for (edit_name, edit) in edits {
                let mut rig = start();
                edit(&mut rig);
                let mut actual = rig.render(20);
                rig.set_tracks(&["a", "b"], &["f1", "f2"]);
                actual.extend(rig.render(40));
                let differs = actual.iter().zip(&expected).position(|(a, b)| a != b);
                assert_eq!(
                    differs, None,
                    "{setup_name}, {edit_name}, node_graph={node_graph}"
                );
            }
        }
    }
}

#[test]
fn adr0252_i4_removed_tracks_stop() {
    let assets = Assets::new();
    let ids = ["a", "b"];
    for node_graph in [false, true] {
        let start = || Rig::new(&assets, &ids, &["f1", "f2"], node_graph);
        let silence = start().render(1);

        // The playing track goes, with the other track left, or as the last one.
        for left in [&["a"][..], &[]] {
            let mut rig = start();
            rig.switch("b", Instant);
            assert_eq!(rig.heard(&ids), ["b"]);
            rig.set_tracks(left, &["f1", "f2"]);
            assert_eq!(rig.render(1), silence);
            assert_eq!(rig.bgm(), (Stopped, None));
        }

        // The file of the playing track changes.
        let mut rig = start();
        rig.switch("b", Instant);
        rig.render(1);
        let other = assets.track("other").path;
        let next = edit::set_track_path(rig.rt.config(), TrackDeck::Bgm, "b", &other).unwrap();
        commit_config_on_runtime(&mut rig.rt, next, None).unwrap();
        assert_eq!(rig.render(1), silence);
        rig.switch("b", Instant);
        assert_eq!(rig.heard(&["a", "b", "other"]), ["other"]);

        // The destination of a cross-fade goes: the outgoing track fades out alone.
        let mut rig = start();
        rig.switch("a", Instant);
        rig.render(1);
        rig.switch("b", Fade);
        rig.render(2);
        rig.set_tracks(&["a"], &["f1", "f2"]);
        assert_ne!(rig.render(1), silence);
        assert_eq!(rig.bgm(), (FadingOut, Some("a".to_string())));
        rig.render(20);
        assert_eq!(rig.render(1), silence);
        assert_eq!(rig.bgm(), (Stopped, None));

        // One of two foley loops goes; the other one keeps its samples.
        let both = |rig: &mut Rig, ids: &[&str]| {
            for id in ids {
                rig.rt.foley_play(id, true).unwrap();
            }
            rig.render(3);
        };
        let mut only_f2 = start();
        both(&mut only_f2, &["f2"]);
        let mut rig = start();
        both(&mut rig, &["f1", "f2"]);
        rig.set_tracks(&ids, &["f2"]);
        assert_eq!(rig.render(40), only_f2.render(40));
        assert_eq!(rig.rt.playback_snapshot().foley_playing, ["f2"]);
    }
}

#[test]
fn adr0252_i6_i7_status_follows_the_new_list() {
    let assets = Assets::new();
    let all = ["a", "b", "new"];
    for node_graph in [false, true] {
        // I6: with nothing playing, the tracks that keep their index get their clips again. Only
        // the new file is decoded.
        let mut rig = Rig::new(&assets, &["a", "b"], &["f1"], node_graph);
        rig.set_tracks(&all, &["f1"]);
        assert_eq!(rig.rt.last_file_source_load_stats().decoded_tracks, 1);
        rig.switch("a", Instant);
        assert_eq!(rig.heard(&all), ["a"]);
        assert_eq!(rig.bgm(), playing("a"));

        let mut rig = Rig::new(&assets, &["a", "b"], &["f1", "f2"], node_graph);
        rig.switch("b", Instant);
        rig.rt.foley_play("f2", true).unwrap();
        rig.render(2);
        let before = rig.rt.playback_snapshot();
        assert_eq!(rig.bgm(), playing("b"));
        assert_eq!(before.foley_playing, ["f2"]);

        // I7: the audio thread has not taken the swaps yet.
        rig.set_tracks(&["new", "a", "b"], &["new-f", "f1", "f2"]);
        assert_eq!(rig.rt.playback_snapshot(), before);
        rig.set_tracks(&["b", "new", "a"], &["f2", "f1"]);
        assert_eq!(rig.rt.playback_snapshot(), before);
        rig.render(1);
        assert_eq!(rig.rt.playback_snapshot(), before);
        rig.rt.foley_play("f2", false).unwrap();
        assert_eq!(rig.heard(&all), ["b"]);

        // I6: commands sent right after a swap use its list.
        for (list, id) in [
            (["new", "a", "b"], "new"),
            (["a", "b", "new"], "a"),
            (["b", "new", "a"], "new"),
        ] {
            rig.set_tracks(&list, &["f1", "f2"]);
            rig.switch(id, Instant);
            assert!(!rig.rt.playback_snapshot().settled);
            assert_eq!(rig.heard(&all), [id]);
            assert!(rig.rt.playback_snapshot().settled);
            assert_eq!(rig.bgm(), playing(id));
        }

        // The last track goes, then the first one comes.
        rig.set_tracks(&[], &[]);
        rig.render(1);
        assert_eq!(rig.bgm(), (Stopped, None));
        assert!(rig.rt.playback_snapshot().foley_playing.is_empty());
        rig.set_tracks(&["a"], &["f1"]);
        rig.switch("a", Instant);
        rig.rt.foley_play("f1", true).unwrap();
        rig.render(1);
        assert_eq!(rig.bgm(), playing("a"));
        assert_eq!(rig.rt.playback_snapshot().foley_playing, ["f1"]);
    }
}

#[test]
fn adr0252_i8_rebuild_discards_older_swaps() {
    let assets = Assets::new();
    let all = ["a", "b", "new"];
    for node_graph in [false, true] {
        for keeps_new in [false, true] {
            let mut rig = Rig::new(&assets, &["a", "b"], &[], node_graph);
            rig.switch("b", Instant);
            rig.render(1);
            rig.set_tracks(&["new", "a", "b"], &[]);

            // The driver stops before the audio thread takes the swap, and another change rebuilds.
            let Rig { mut rt, graph, .. } = rig;
            rt.restore_graph(graph);
            let mut next = rt.config().clone();
            next.audio.buffer_frames *= 2;
            if !keeps_new {
                next.bgm_deck.tracks.remove(0);
            }
            commit_config_on_runtime(&mut rt, next, None).unwrap();
            let graph = rt.take_graph().unwrap();
            let assets = &assets;
            let mut rig = Rig { assets, rt, graph };

            assert_eq!(rig.bgm(), playing("b"));
            assert_eq!(rig.heard(&all), ["b"]);
            assert_eq!(rig.bgm(), playing("b"));
            for id in rig
                .rt
                .config()
                .bgm_deck
                .tracks
                .clone()
                .iter()
                .map(|t| &t.id)
            {
                rig.switch(id, Instant);
                assert_eq!(rig.heard(&all), [id.as_str()]);
                assert_eq!(rig.bgm(), playing(id));
            }

            // Later swaps work.
            rig.set_tracks(&["b", "a"], &[]);
            rig.switch("a", Instant);
            assert_eq!(rig.heard(&all), ["a"]);
        }
    }
}

/// While the driver keeps the graph, even a change that needs a rebuild reaches it by commands.
/// The lists must follow, or the next swap would take one track for another.
/// The change is refused, because another thread has the graph (root ADR 0279).
#[test]
fn adr0252_i6_combined_change_without_the_graph_keeps_the_lists_in_step() {
    let assets = Assets::new();
    let mut rig = Rig::new(&assets, &["a", "b"], &[], true);
    rig.switch("a", Instant);
    rig.render(1);
    let tracks = assets.tracks(&["new", "a", "b"]);
    let next = rig.edited(|cfg| {
        cfg.bgm_deck.tracks = tracks;
        cfg.inputs[0].gain_db = -0.01;
    });
    assert!(reopens(rig.rt.config(), &next));
    assert_eq!(
        commit_config_on_runtime(&mut rig.rt, next, None).unwrap_err(),
        EngineError::IoRecovering
    );
    rig.render(4);
    assert_eq!(rig.bgm(), playing("a"));
    rig.set_tracks(&["b", "a"], &[]);
    rig.render(1);
    assert_eq!(rig.bgm(), playing("a"));
}

#[test]
fn adr0252_full_queues_change_nothing() {
    let assets = Assets::new();
    let mut rig = Rig::new(&assets, &["a", "b"], &["f1"], true);
    rig.switch("b", Instant);
    rig.render(1);

    let assert_refused = |rig: &mut Rig| {
        let (config, revision) = (rig.rt.config().clone(), rig.rt.config_revision());
        let status = rig.rt.playback_snapshot();
        assert_eq!(
            rig.try_set_tracks(&["new", "a", "b"], &["f1"]),
            Err(EngineError::CommandQueueFull)
        );
        assert_eq!(rig.rt.config(), &config);
        assert_eq!(rig.rt.config_revision(), revision);
        assert_eq!(rig.rt.playback_snapshot(), status);
        assert_eq!(rig.rt.bgm_track_index("new"), None);
        // No swap was queued: the playing track and its index are as before.
        rig.render(1);
        assert_eq!(rig.bgm(), playing("b"));
        rig.switch("a", Instant);
        assert_eq!(rig.heard(&["a", "b", "new"]), ["a"]);
        rig.switch("b", Instant);
        rig.render(1);
    };

    // The command queue is full.
    while rig
        .rt
        .send_command(EngineCommand::SetMasterBypass(false))
        .is_ok()
    {}
    assert_refused(&mut rig);

    // As many swaps are on the way as the return queue holds.
    let mut lists = [["a", "b"], ["b", "a"]].iter().cycle();
    lists.next();
    let mut sent = 0;
    while rig.try_set_tracks(lists.next().unwrap(), &["f1"]).is_ok() {
        sent += 1;
        assert!(sent < 1_000);
    }
    assert_eq!(sent, 32);
    assert_refused(&mut rig);

    // The audio thread returned the old lists, so there is room again.
    rig.set_tracks(&["new", "a", "b"], &["f1"]);
    assert_eq!(rig.heard(&["a", "b", "new"]), ["b"]);
}

/// The audio callbacks of a real driver go on, with the graph that they started with.
#[test]
fn adr0252_i1_driver_keeps_running() {
    use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};

    let assets = Assets::new();
    let cfg = config(&assets, &["a"], &[], true);
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    rt.load_file_sources(&voxid::file_source::SymphoniaAudioDecoder);
    let mut driver = PlatformAudioIoDriver::new(BLOCK);
    let graph = rt.take_graph().unwrap();
    assert!(driver.start_timer_fallback(graph, &cfg).is_ok());

    let generation = rt.graph_generation();
    for ids in [&["a", "b"][..], &["b"], &["b", "a"]] {
        let mut next = rt.config().clone();
        next.bgm_deck.tracks = assets.tracks(ids);
        let callbacks = driver.stats().callbacks_processed;
        commit_config_on_runtime(&mut rt, next, Some(&mut driver)).unwrap();
        assert!(driver.stats().callbacks_processed >= callbacks);
        assert_eq!(rt.graph_generation(), generation);
        assert!(rt.take_graph().is_none());
    }
    rt.bgm_switch("a", Some(Instant), None).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !rt.playback_snapshot().settled {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(rt.playback_snapshot().bgm_track_id.as_deref(), Some("a"));
}

/// Files that went missing and came back under another path fail and load by their own path, and
/// no track takes the clip of another one.
#[test]
fn adr0252_moved_files_never_swap_tracks() {
    let assets = Assets::new();
    let mut rig = Rig::new(&assets, &["a", "b"], &[], false);
    let moved = |id: &str| assets.0.join(format!("moved-{id}.wav"));
    for id in ["a", "b"] {
        std::fs::rename(assets.0.join(format!("{id}.wav")), moved(id)).unwrap();
    }
    // The paths of `a` and `b` are changed in turn, each time from the old configuration.
    for (chosen, failing) in [("a", "b"), ("b", "a"), ("a", "b")] {
        let next = rig.edited(|cfg| {
            for track in tracks_mut(cfg, TrackDeck::Bgm) {
                let path = if track.id == chosen {
                    moved(chosen)
                } else {
                    assets.0.join(format!("{}.wav", track.id))
                };
                track.path = path.display().to_string();
            }
        });
        commit_config_on_runtime(&mut rig.rt, next, None).unwrap();
        let faults = rig.rt.file_source_faults();
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(faults[0].device_id, failing);
        rig.switch(chosen, Instant);
        rig.render(1);
        assert_eq!(rig.heard(&["a", "b"]), [chosen]);
        rig.stop(Instant);
        rig.render(1);
    }
}

#[test]
fn root_adr0271_i1_a1_foley_mode_defaults_and_round_trips() {
    use voxid::config::FoleyPlaybackMode::{Loop, OneShot};

    let assets = Assets::new();
    let default = config(&assets, &["a"], &["f1", "f2"], false);
    let old_toml = default.to_toml_string().unwrap();
    assert!(!old_toml.contains("playback_mode"));
    let old = VoxidConfig::from_toml_str(&old_toml).unwrap();
    assert_eq!(old.foley_loops.tracks[0].playback_mode, Loop);

    let changed = edit::set_foley_playback_mode(&old, "f1", OneShot).unwrap();
    let new_toml = changed.to_toml_string().unwrap();
    assert!(new_toml.contains("playback_mode = \"one_shot\""));
    let restored = VoxidConfig::from_toml_str(&new_toml).unwrap();
    assert_eq!(restored.foley_loops.tracks[0].playback_mode, OneShot);
    assert_eq!(restored.foley_loops.tracks[1].playback_mode, Loop);
    assert_eq!(restored.bgm_deck, old.bgm_deck);
}

#[test]
fn root_adr0271_i2_a1_foley_single_play_preserves_other_track_and_cursor() {
    use voxid::config::FoleyPlaybackMode::OneShot;

    let assets = Assets::new();
    for node_graph in [false, true] {
        let mut rig = Rig::new(&assets, &[], &["f1", "f2"], node_graph);
        rig.rt.foley_play("f1", true).unwrap();
        rig.rt.foley_play("f2", true).unwrap();
        rig.render(1);

        let next = edit::set_foley_playback_mode(rig.rt.config(), "f1", OneShot).unwrap();
        assert!(!reopens(rig.rt.config(), &next));
        commit_config_on_runtime(&mut rig.rt, next, None).unwrap();
        assert!(rig.rt.take_backend_warnings().is_empty());
        assert_eq!(rig.rt.last_file_source_load_stats().decoded_tracks, 0);

        let f1 = clip_frames("f1");
        let f2 = clip_frames("f2");
        let rendered = rig.render(CLIP_FRAMES.div_ceil(BLOCK));
        for i in BLOCK..CLIP_FRAMES + BLOCK {
            let j = i - BLOCK;
            let sample = rendered[j / BLOCK * BLOCK * 2 + j % BLOCK][0];
            let a = f1.get(i).map_or(0.0, |f| f[0]);
            let b = f2[i % CLIP_FRAMES][0];
            assert!(
                (sample - a - b - MIC[0]).abs() < 1e-5,
                "frame {i}: {sample}"
            );
        }
        let snapshot = rig.rt.playback_snapshot();
        assert!(!snapshot.foley_playing.iter().any(|id| id == "f1"));
        assert!(snapshot.foley_playing.iter().any(|id| id == "f2"));

        rig.rt.foley_play("f2", false).unwrap();
        rig.rt.foley_play("f1", true).unwrap();
        assert!((rig.render(1)[0][0] - f1[0][0] - MIC[0]).abs() < 1e-5);
        rig.render(CLIP_FRAMES.div_ceil(BLOCK));
        assert!(
            !rig.rt
                .playback_snapshot()
                .foley_playing
                .iter()
                .any(|id| id == "f1")
        );
    }
}
