//! Tests for the receiving side of root ADR 0262, stage 1: the running daemon lists its deck inputs
//! for the player and mixes the streams into them
//! (docs/adr/0262-move-audio-file-playback-out-of-daemon.md).
#![cfg(all(feature = "ipc", not(target_arch = "wasm32")))]

use std::sync::Arc;
use std::sync::atomic::Ordering;

use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, SeQueueConfig, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, AudioGraph, RuntimeMode};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::stream_shm::{MAX_STREAMS, StreamRegion};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const BLOCK: usize = 128;

fn deck(id: &str) -> InputDevice {
    let mut input = InputDevice::new(id, id);
    input.source_kind = InputSourceKind::SeQueue;
    input
}

fn config(decks: &[&str]) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Output"));
    for id in decks {
        cfg.inputs.push(deck(id));
        cfg.se_queues.push(SeQueueConfig {
            id: id.to_string(),
            name: id.to_string(),
            max_queue_len: 8,
        });
    }
    for input in &cfg.inputs {
        cfg.sends.push(MixerSend {
            input_id: input.id.clone(),
            output_id: "out".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    cfg
}

fn runtime(cfg: &VoxidConfig) -> (AudioEngineRuntime, Arc<StreamRegion>) {
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let region = Arc::new(StreamRegion::create().unwrap());
    runtime.attach_stream_region(Arc::clone(&region));
    runtime.sync_stream_inputs().unwrap();
    (runtime, region)
}

fn slot_of(region: &StreamRegion, id: &str) -> Option<usize> {
    let ids = region.input_ids_snapshot().unwrap();
    ids.iter().position(|known| known == id)
}

/// Lets the stream `slot` play a constant.
fn play(region: &StreamRegion, slot: usize) {
    let stream = region.stream(slot).unwrap();
    for frame in 0..8 * BLOCK as u64 {
        stream.store_frame(0, frame, [0.25, 0.25]);
    }
    stream.header.write_pos[0].store(8 * BLOCK as u64, Ordering::Release);
    stream.header.idle.store(false, Ordering::Release);
}

/// Peak of one block of the output.
fn process(graph: &mut AudioGraph, mic: f32) -> f32 {
    let (mut out, mut monitor) = ([[0.0; 2]; BLOCK], [[0.0; 2]; BLOCK]);
    let mic = [[mic; 2]; BLOCK];
    // Normalization sorts the inputs, so every one of them gets the signal of the microphone.
    let inputs = [&mic[..]; 4];
    graph.process_block(&inputs, &mut [&mut out], &mut monitor, BLOCK);
    out.iter().fold(0.0, |peak, frame| frame[0].abs().max(peak))
}

#[test]
fn adr0262_table_lists_enabled_decks_and_keeps_their_slots() {
    let (mut runtime, region) = runtime(&config(&["a", "b"]));
    let (a, b) = (
        slot_of(&region, "a").unwrap(),
        slot_of(&region, "b").unwrap(),
    );
    assert_eq!(slot_of(&region, "mic"), None);

    let mut cfg = config(&["a", "b"]);
    cfg.inputs.iter_mut().find(|i| i.id == "a").unwrap().enabled = false;
    runtime.reload_config(cfg).unwrap();
    runtime.sync_stream_inputs().unwrap();
    assert_eq!(slot_of(&region, "a"), None);
    assert_eq!(slot_of(&region, "b"), Some(b));

    // `a` may still have samples of another deck, so a new deck does not get its slot.
    runtime.reload_config(config(&["a", "b", "c"])).unwrap();
    runtime.sync_stream_inputs().unwrap();
    assert_eq!(slot_of(&region, "a"), Some(a));
    assert_eq!(slot_of(&region, "b"), Some(b));
    assert!(![Some(a), Some(b), None].contains(&slot_of(&region, "c")));
}

#[test]
fn adr0262_slot_with_unread_samples_goes_to_no_other_deck() {
    let (mut runtime, region) = runtime(&config(&["deck-0"]));
    let busy = slot_of(&region, "deck-0").unwrap();
    play(&region, busy);
    let mut used = vec![busy];
    // Every slot has had an owner after this, and only the first one still plays.
    for n in 1..=MAX_STREAMS {
        let id = format!("deck-{n}");
        runtime.reload_config(config(&[&id])).unwrap();
        runtime.sync_stream_inputs().unwrap();
        let slot = slot_of(&region, &id).unwrap();
        assert_ne!(slot, busy, "{id}");
        used.push(slot);
        let mut graph = runtime.take_graph().unwrap();
        process(&mut graph, 0.0);
        runtime.restore_graph(graph);
    }
    used.sort_unstable();
    used.dedup();
    assert_eq!(used.len(), MAX_STREAMS);
}

#[test]
fn adr0262_stream_reaches_the_running_graph() {
    let cfg = config(&["a", "b"]);
    let mut runtime = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph = runtime.take_graph().unwrap();
    assert_eq!(process(&mut graph, 0.0), 0.0);

    // The audio thread has the graph when the region is made.
    let region = Arc::new(StreamRegion::create().unwrap());
    runtime.attach_stream_region(Arc::clone(&region));
    runtime.sync_stream_inputs().unwrap();
    play(&region, slot_of(&region, "b").unwrap());
    assert!(process(&mut graph, 0.0) > 0.0);

    // An input that sorts before it moves it to another place in the graph.
    runtime.restore_graph(graph);
    runtime.reload_config(config(&["Z", "a", "b"])).unwrap();
    runtime.sync_stream_inputs().unwrap();
    let mut graph = runtime.take_graph().unwrap();
    assert!(process(&mut graph, 0.0) > 0.0);

    // A deck that came with the new configuration is connected too.
    runtime.restore_graph(graph);
    runtime.reload_config(config(&["Z", "a"])).unwrap();
    runtime.sync_stream_inputs().unwrap();
    let mut graph = runtime.take_graph().unwrap();
    for _ in 0..4 {
        process(&mut graph, 0.0);
    }
    assert_eq!(process(&mut graph, 0.0), 0.0);
    play(&region, slot_of(&region, "Z").unwrap());
    assert!(process(&mut graph, 0.0) > 0.0);
}

#[test]
fn adr0262_idle_streams_change_no_sample() {
    let cfg = config(&["a", "b"]);
    let (mut with_streams, _region) = runtime(&cfg);
    let mut without = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let (mut a, mut b) = (
        with_streams.take_graph().unwrap(),
        without.take_graph().unwrap(),
    );
    for n in 0..16 {
        let mic = 0.01 * n as f32;
        assert_eq!(
            process(&mut a, mic).to_bits(),
            process(&mut b, mic).to_bits()
        );
    }
}

#[test]
fn adr0262_i9_connecting_streams_does_not_allocate_on_the_audio_thread() {
    let (mut runtime, region) = runtime(&config(&["a", "b"]));
    let mut graph = runtime.take_graph().unwrap();
    process(&mut graph, 0.0);
    // Replaces the bindings of the graph by those of another region, which the graph releases.
    let next = Arc::new(StreamRegion::create().unwrap());
    runtime.attach_stream_region(Arc::clone(&next));
    runtime.sync_stream_inputs().unwrap();
    drop(region);
    play(&next, slot_of(&next, "a").unwrap());

    reset_thread_counters();
    set_thread_counting(true);
    let peak = process(&mut graph, 0.0);
    set_thread_counting(false);
    assert!(peak > 0.0);
    assert_eq!((thread_alloc_count(), thread_dealloc_count()), (0, 0));
}

#[test]
fn adr0262_changes_while_no_block_runs_are_applied_later() {
    let (mut runtime, region) = runtime(&config(&["a"]));
    let mut graph = runtime.take_graph().unwrap();
    // More changes than may be on the way to the audio thread at once.
    for n in 0..100 {
        let decks: &[&str] = if n % 2 == 0 { &["a", "b"] } else { &["a"] };
        let mut cfg = config(&["a", "b"]);
        cfg.inputs.iter_mut().for_each(|input| {
            input.enabled = input.id == "mic" || decks.contains(&input.id.as_str());
        });
        runtime.sync_config(cfg);
        let _ = runtime.sync_stream_inputs();
    }
    process(&mut graph, 0.0);
    runtime.sync_stream_inputs().unwrap();
    assert_eq!(slot_of(&region, "b"), None);
    play(&region, slot_of(&region, "a").unwrap());
    process(&mut graph, 0.0);
    assert!(process(&mut graph, 0.0) > 0.0);
}
