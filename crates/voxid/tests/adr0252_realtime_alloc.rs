//! The audio thread neither allocates nor frees while it swaps the track lists (root ADR 0252 I5).
#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;

use voxid::config::{
    AudioTrackConfig, BgmTransitionMode, InputDevice, InputSourceKind, OutputDevice, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, AudioGraph, EngineCommand, RuntimeMode};
use voxid::file_source::DecodedAudioClip;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const BLOCK: usize = 128;

fn config(bgm: &[&str], foley: &[&str]) -> VoxidConfig {
    let deck = |id: &str, kind| {
        let mut input = InputDevice::new(id, id);
        input.source_kind = kind;
        input
    };
    let tracks = |ids: &[&str]| {
        ids.iter()
            .map(|id| AudioTrackConfig {
                playback_mode: Default::default(),
                id: (*id).to_string(),
                name: format!("Name {id}"),
                path: format!("/missing/{id}.wav"),
            })
            .collect()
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

/// Gives every track a clip whose only owners are the queue and the audio graph, so a clip dropped
/// on the audio thread is freed there and counted.
fn load(rt: &mut AudioEngineRuntime) {
    let clip = || DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.1, 0.1]; 1_000]),
    };
    for track_idx in 0..rt.config().bgm_deck.tracks.len() {
        let clip = clip();
        rt.send_command(EngineCommand::BgmLoadClip { track_idx, clip })
            .unwrap();
    }
    for track_idx in 0..rt.config().foley_loops.tracks.len() {
        let clip = clip();
        rt.send_command(EngineCommand::FoleyLoadClip { track_idx, clip })
            .unwrap();
    }
}

/// Plays a cross-fade and two foley loops, with the graph on the audio side.
fn start() -> (AudioEngineRuntime, AudioGraph) {
    let cfg = config(&["a", "b", "c"], &["f1", "f2"]);
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    load(&mut rt);
    let mut graph = rt.take_graph().unwrap();
    rt.bgm_switch("a", Some(BgmTransitionMode::Instant), None)
        .unwrap();
    rt.foley_play("f1", true).unwrap();
    rt.foley_play("f2", true).unwrap();
    process(&mut graph);
    rt.bgm_switch("b", Some(BgmTransitionMode::Fade), None)
        .unwrap();
    process(&mut graph);
    (rt, graph)
}

fn process(graph: &mut AudioGraph) {
    let mut out = [[0.0; 2]; BLOCK];
    let mut monitor = [[0.0; 2]; BLOCK];
    graph.process_block(&[], &mut [&mut out], &mut monitor, BLOCK);
}

#[track_caller]
fn assert_no_heap_use(graph: &mut AudioGraph) {
    reset_thread_counters();
    set_thread_counting(true);
    process(graph);
    process(graph);
    set_thread_counting(false);
    assert_eq!((thread_alloc_count(), thread_dealloc_count()), (0, 0));
}

#[test]
fn adr0252_i5_swaps_use_no_heap_on_the_audio_thread() {
    let edits: [(&[&str], &[&str]); 7] = [
        (&["new", "a", "b", "c"], &["f1", "f2", "new"]),
        (&["b", "a", "c"], &["f2", "f1"]),
        // Without the destination, the source, and both ends of the cross-fade.
        (&["a", "c"], &["f1"]),
        (&["b", "c"], &["f2"]),
        (&["c"], &[]),
        (&[], &["f1"]),
        (&[], &[]),
    ];
    for (bgm, foley) in edits {
        let (mut rt, mut graph) = start();
        rt.reload_config(config(bgm, foley)).unwrap();
        assert_no_heap_use(&mut graph);
        load(&mut rt);
        assert_no_heap_use(&mut graph);
        // A second swap before the control thread takes anything back.
        rt.reload_config(config(&["c", "x"], &["y"])).unwrap();
        assert_no_heap_use(&mut graph);
    }
}

#[test]
fn adr0252_i5_full_return_queue_and_stale_swaps_use_no_heap() {
    let lists: [&[&str]; 2] = [&["b", "a"], &["a", "b", "c"]];

    // As many swaps in one block as the control thread allows.
    let (mut rt, mut graph) = start();
    let sent = (0..)
        .take_while(|i| rt.reload_config(config(lists[i % 2], &["f1"])).is_ok())
        .count();
    assert_eq!(sent, 32);
    assert_no_heap_use(&mut graph);
    assert!(rt.reload_config(config(&["a"], &[])).is_ok());
    assert_no_heap_use(&mut graph);

    // Swaps discarded after a rebuild go back the same way.
    let (mut rt, graph) = start();
    for i in 0..32 {
        rt.reload_config(config(lists[i % 2], &["f1"])).unwrap();
    }
    rt.restore_graph(graph);
    let mut next = config(&["a"], &["f1"]);
    next.audio.buffer_frames = 512;
    rt.reload_config(next).unwrap();
    let mut graph = rt.take_graph().unwrap();
    assert_no_heap_use(&mut graph);
    assert!(rt.reload_config(config(&["a"], &[])).is_ok());
}
