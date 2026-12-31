//! Tests for root ADR 0287: an OFF or a mute is accepted however full the command queue is, and a
//! change that is refused for want of room changes nothing else.
#![cfg(not(target_arch = "wasm32"))]

use voxid::config::{
    AudioGraphConfig, ChannelGroup, GroupKind, InputDevice, MixerSend, OutputDevice, SendTap,
    VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, LiveCommitPayload, RuntimeMode,
    STOP_COMMAND_RESERVE, apply_live_commit_on_runtime, commit_config_on_runtime,
    commit_whole_config_on_runtime, config_to_snapshot,
};
use voxid::mixer::{BusId, GroupId, InputId};

const FRAMES: usize = 128;
/// A mute fades out over the 10 ms of a smoothed parameter, from the first block on.
const FADE_BLOCKS: usize = 4;
const MIC: InputId = InputId(0);
const MAIN: BusId = BusId(0);
const VOICES: GroupId = GroupId(0);

fn config(has_node_graph: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    let mut voices = ChannelGroup::new("voices", "Voices", GroupKind::Dca);
    for id in ["b-mic", "c-line"] {
        cfg.inputs.push(InputDevice::new(id, id));
        voices.member_ids.push(id.to_string());
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    cfg.groups.push(voices);
    cfg.graph = has_node_graph.then(|| AudioGraphConfig::from_legacy_sends(&cfg));
    cfg
}

/// Another input, which takes a new graph.
fn with_added_input(cfg: &VoxidConfig) -> VoxidConfig {
    let mut next = cfg.clone();
    next.inputs.push(InputDevice::new("d-extra", "Extra"));
    if next.graph.is_some() {
        next.graph = Some(AudioGraphConfig::from_legacy_sends(&next));
    }
    next
}

/// A runtime whose graph is away, as during a recovery.
fn recovering(cfg: &VoxidConfig) -> (AudioEngineRuntime, voxid::engine::AudioGraph) {
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let mut graph = rt.take_graph().unwrap();
    assert!(peak(&mut graph, 60) > 0.1);
    (rt, graph)
}

/// Peak of the output `main` while both inputs have a signal.
fn peak(graph: &mut voxid::engine::AudioGraph, blocks: usize) -> f32 {
    let signal = [[0.5_f32; 2]; FRAMES];
    let mut max = 0.0_f32;
    for _ in 0..blocks {
        let mut main = [[0.0_f32; 2]; FRAMES];
        let mut monitor = [[0.0_f32; 2]; FRAMES];
        graph.process_block(
            &[&signal[..], &signal[..]],
            &mut [&mut main[..]],
            &mut monitor,
            FRAMES,
        );
        max = main.iter().flatten().fold(max, |max, s| max.max(s.abs()));
    }
    max
}

fn assert_silent_after_fade(graph: &mut voxid::engine::AudioGraph, case: &str) {
    peak(graph, FADE_BLOCKS);
    assert_eq!(peak(graph, 60), 0.0, "{case}");
}

fn fill_queue(rt: &mut AudioEngineRuntime) {
    while rt
        .send_command(EngineCommand::SetMasterBypass(false))
        .is_ok()
    {}
}

fn only_stops() -> EngineError {
    EngineError::OnlyStopsApplied(Box::new(EngineError::CommandQueueFull))
}

type Change = fn(&mut VoxidConfig);

/// Changes that silence `main`.
const STOPS: [(&str, Change); 6] = [
    ("inputs off", |cfg| {
        cfg.inputs[0].enabled = false;
        cfg.inputs[1].enabled = false;
    }),
    ("inputs muted", |cfg| {
        cfg.inputs[0].mute = true;
        cfg.inputs[1].mute = true;
    }),
    ("output off", |cfg| cfg.outputs[0].enabled = false),
    ("output muted", |cfg| cfg.outputs[0].mute = true),
    ("group off", |cfg| cfg.groups[0].enabled = false),
    ("group muted", |cfg| cfg.groups[0].mute = true),
];

#[test]
fn adr0287_i8_stops_fit_in_a_full_queue() {
    let stops = [
        EngineCommand::SetInputEnabled {
            id: MIC,
            enabled: false,
        },
        EngineCommand::SetInputEnabled {
            id: InputId(1),
            enabled: false,
        },
        EngineCommand::SetInputMute {
            id: MIC,
            muted: true,
        },
        EngineCommand::SetBusMute {
            id: MAIN,
            muted: true,
        },
        EngineCommand::SetGroupMute {
            id: VOICES,
            muted: true,
        },
        EngineCommand::SetGroupEnabled {
            id: VOICES,
            enabled: false,
        },
        EngineCommand::StopPreview,
    ];
    let (mut rt, mut graph) = recovering(&config(false));
    fill_queue(&mut rt);
    for round in 0..4 * STOP_COMMAND_RESERVE {
        let stop = &stops[round % stops.len()];
        assert_eq!(rt.send_client_command(stop.clone()), Ok(()), "{round}");
    }
    assert_eq!(peak(&mut graph, 60), 0.0);
}

#[test]
fn adr0287_i8_stops_in_the_configuration_fit_in_a_full_queue() {
    for has_node_graph in [false, true] {
        for (name, stop) in STOPS {
            let case = format!("{name}, node graph {has_node_graph}");
            let mut cfg = config(has_node_graph);
            let (mut rt, mut graph) = recovering(&cfg);
            fill_queue(&mut rt);
            stop(&mut cfg);
            commit_config_on_runtime(&mut rt, cfg, None).expect(&case);
            assert_eq!(rt.config_revision(), 1, "{case}");
            assert_silent_after_fade(&mut graph, &case);
        }
    }
}

#[test]
fn adr0287_i8_i9_stops_are_split_from_the_rest() {
    let rests: [(&str, Change); 2] = [
        ("gain", |cfg| cfg.inputs[0].gain_db = -6.0),
        ("added input", |cfg| *cfg = with_added_input(cfg)),
    ];
    for (rest_name, rest) in rests {
        for (name, stop) in STOPS {
            let case = format!("{name} with {rest_name}");
            let mut stopped = config(false);
            let (mut rt, mut graph) = recovering(&stopped);
            fill_queue(&mut rt);
            stop(&mut stopped);
            let mut desired = stopped.clone();
            rest(&mut desired);
            assert_eq!(
                commit_config_on_runtime(&mut rt, desired, None).unwrap_err(),
                only_stops(),
                "{case}"
            );
            assert_eq!(rt.config(), &stopped.normalized(), "{case}");
            assert_eq!(rt.config_revision(), 1, "{case}");
            assert_silent_after_fade(&mut graph, &case);
        }
    }
}

#[test]
fn adr0287_i8_removed_devices_are_silent_at_once() {
    let cfg = config(false);
    let (mut rt, mut graph) = recovering(&cfg);
    fill_queue(&mut rt);
    let mut desired = cfg.clone();
    desired.inputs.clear();
    desired.sends.clear();
    desired.groups.clear();
    assert_eq!(
        commit_config_on_runtime(&mut rt, desired, None).unwrap_err(),
        only_stops()
    );
    assert!(rt.config().inputs.iter().all(|input| !input.enabled));
    assert_eq!(rt.config().inputs.len(), 2);
    assert_eq!(peak(&mut graph, 60), 0.0);
}

#[test]
fn adr0287_i8_stops_of_a_live_commit_and_a_snapshot_are_split() {
    let cfg = config(false);
    let (mut rt, mut graph) = recovering(&cfg);
    fill_queue(&mut rt);
    let commands = vec![
        EngineCommand::SetInputGainDb {
            id: MIC,
            gain_db: -6.0,
        },
        EngineCommand::SetBusMute {
            id: MAIN,
            muted: true,
        },
    ];
    let result = apply_live_commit_on_runtime(
        &mut rt,
        &LiveCommitPayload {
            expected_revision: 0,
            commands,
            input_driver_toggles: Vec::new(),
            output_driver_toggles: Vec::new(),
        },
        None,
    );
    assert_eq!(result.unwrap_err(), only_stops());
    assert!(rt.config().outputs[0].mute);
    assert_eq!(rt.config().inputs[0].gain_db, 0.0);
    assert_silent_after_fade(&mut graph, "live commit");

    let (mut rt, mut graph) = recovering(&cfg);
    fill_queue(&mut rt);
    let mut muted = cfg.clone();
    muted.outputs[0].mute = true;
    let snapshot = EngineCommand::ApplySnapshot(config_to_snapshot(&muted).unwrap());
    assert_eq!(rt.send_client_command(snapshot), Err(only_stops()));
    assert_eq!(rt.config(), &cfg.normalized());
    assert_silent_after_fade(&mut graph, "snapshot");
}

#[test]
fn adr0287_i9_refused_change_touches_nothing() {
    let mut cfg = config(false);
    cfg.inputs[1].enabled = false;
    let changes: [(&str, Change); 3] = [
        ("on", |cfg| cfg.inputs[1].enabled = true),
        ("gain", |cfg| cfg.inputs[0].gain_db = -6.0),
        ("added input", |cfg| *cfg = with_added_input(cfg)),
    ];
    for (name, change) in changes {
        let (mut rt, mut graph) = recovering(&cfg);
        fill_queue(&mut rt);
        let mut desired = cfg.clone();
        change(&mut desired);
        assert_eq!(
            commit_config_on_runtime(&mut rt, desired.clone(), None).unwrap_err(),
            EngineError::CommandQueueFull,
            "{name}"
        );
        assert_eq!(rt.config(), &cfg.normalized(), "{name}");
        assert_eq!(rt.config_revision(), 0, "{name}");
        // It fits after a block.
        peak(&mut graph, 1);
        commit_config_on_runtime(&mut rt, desired, None).expect(name);
    }
}

#[test]
fn adr0287_i9_file_is_not_split() {
    let cfg = config(false);
    let (mut rt, mut graph) = recovering(&cfg);
    fill_queue(&mut rt);
    let mut desired = with_added_input(&cfg);
    desired.outputs[0].mute = true;
    assert_eq!(
        commit_whole_config_on_runtime(&mut rt, &desired, None).unwrap_err(),
        EngineError::CommandQueueFull
    );
    assert_eq!(rt.config(), &cfg.normalized());
    assert!(peak(&mut graph, 1) > 0.1);
}

/// Records `target` across a recovery, during which `stop` comes in while the queue is full.
/// Returns what `main` played and what the file has, both from the first block after the recovery.
#[cfg(feature = "fs")]
fn heard_and_recorded(
    has_node_graph: bool,
    target: voxid::config::RecordingTarget,
    stop: Change,
    case: &str,
) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    use voxid::file_source::{AudioFileDecoder, WavFileDecoder};

    const BLOCKS_AFTER: usize = 60;
    let name: String = case
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let dir = std::env::temp_dir().join(format!("vx287-rec-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = config(has_node_graph);
    cfg.outputs[0].monitor = true;
    cfg.recording.output_dir = Some(dir.display().to_string());
    let (mut rt, mut graph) = recovering(&cfg);
    let path = rt
        .start_recording(&dir.join("config.toml"), Some(target))
        .unwrap();
    assert!(peak(&mut graph, 60) > 0.1);

    fill_queue(&mut rt);
    stop(&mut cfg);
    commit_config_on_runtime(&mut rt, cfg, None).expect(case);
    let signal = [[0.5_f32; 2]; FRAMES];
    let mut heard = Vec::new();
    for _ in 0..BLOCKS_AFTER {
        let mut main = [[0.0_f32; 2]; FRAMES];
        let mut monitor = [[0.0_f32; 2]; FRAMES];
        graph.process_block(
            &[&signal[..], &signal[..]],
            &mut [&mut main[..]],
            &mut monitor,
            FRAMES,
        );
        heard.extend(main);
    }
    rt.stop_recording().unwrap();
    let recorded = WavFileDecoder
        .decode_stereo_48khz(std::path::Path::new(&path))
        .unwrap()
        .frames
        .to_vec();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(recorded.len(), (60 + BLOCKS_AFTER) * FRAMES, "{case}");
    let after = recorded[60 * FRAMES..].to_vec();
    assert!(
        recorded[..60 * FRAMES]
            .iter()
            .flatten()
            .any(|s| s.abs() > 0.1),
        "{case}: nothing was recorded before"
    );
    (heard, after)
}

#[cfg(feature = "fs")]
fn loudest(frames: &[[f32; 2]]) -> f32 {
    frames.iter().flatten().fold(0.0, |max, s| max.max(s.abs()))
}

/// The first four of [`STOPS`] are about devices, the last two about the group of both inputs.
#[cfg(feature = "fs")]
fn assert_recorded_as_heard(
    has_node_graph: bool,
    target: &voxid::config::RecordingTarget,
    stops: &[(&str, Change)],
) {
    for (name, stop) in stops {
        let case = format!("{name}, node graph {has_node_graph}, {target:?}");
        let (heard, recorded) = heard_and_recorded(has_node_graph, target.clone(), *stop, &case);
        if matches!(target, voxid::config::RecordingTarget::OutputBus { .. }) {
            assert_eq!(recorded, heard, "{case}");
        }
        assert_eq!(loudest(&recorded[FADE_BLOCKS * FRAMES..]), 0.0, "{case}");
        if *name == "inputs off" && !has_node_graph {
            assert_eq!(loudest(&recorded), 0.0, "{case}: from the first block on");
        }
    }
}

#[cfg(feature = "fs")]
fn mic_target() -> voxid::config::RecordingTarget {
    voxid::config::RecordingTarget::Input {
        id: "b-mic".to_string(),
    }
}

#[cfg(feature = "fs")]
#[test]
fn adr0287_i8_stops_reach_the_recording_as_they_reach_the_output() {
    use voxid::config::RecordingTarget;

    let main = RecordingTarget::OutputBus {
        id: "main".to_string(),
    };
    for has_node_graph in [false, true] {
        for target in [&main, &RecordingTarget::MonitorOutput] {
            assert_recorded_as_heard(has_node_graph, target, &STOPS);
        }
    }
    // An output that is OFF does not concern the recording of an input.
    // Not covered, because it does not hold: without a node graph, the recording of an input keeps
    // the sound after a mute of the input or a stop of its group, with or without a recovery.
    assert_recorded_as_heard(false, &mic_target(), &STOPS[..1]);
    assert_recorded_as_heard(true, &mic_target(), &STOPS[..2]);
    assert_recorded_as_heard(true, &mic_target(), &STOPS[4..]);
}

/// Two queues of sound effects, `se-a` and `se-b`, with a button and a clip of its own each.
fn se_config() -> VoxidConfig {
    use voxid::config::{InputSourceKind, SeButtonConfig, SeQueueConfig};

    let mut cfg = VoxidConfig::default();
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    for id in ["se-a", "se-b"] {
        let mut input = InputDevice::new(id, id);
        input.source_kind = InputSourceKind::SeQueue;
        cfg.inputs.push(input);
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
        cfg.se_queues.push(SeQueueConfig {
            id: id.to_string(),
            name: id.to_string(),
            max_queue_len: 8,
        });
        cfg.se_buttons.push(SeButtonConfig {
            id: format!("hit-{id}"),
            label: id.to_string(),
            queue_id: id.to_string(),
            asset_path: format!("{id}.wav"),
            shortcut: None,
        });
    }
    cfg
}

/// Peaks of the output `main`, one for each block.
fn se_peaks(graph: &mut voxid::engine::AudioGraph, blocks: usize) -> Vec<f32> {
    let silence = [[0.0_f32; 2]; FRAMES];
    (0..blocks)
        .map(|_| {
            let mut main = [[0.0_f32; 2]; FRAMES];
            let mut monitor = [[0.0_f32; 2]; FRAMES];
            graph.process_block(
                &[&silence[..], &silence[..]],
                &mut [&mut main[..]],
                &mut monitor,
                FRAMES,
            );
            main.iter()
                .flatten()
                .fold(0.0_f32, |max, s| max.max(s.abs()))
        })
        .collect()
}

#[test]
fn adr0300_i3_clearing_an_se_queue_fits_in_a_full_queue() {
    const CLIP_BLOCKS: usize = 8;
    let mut rt =
        AudioEngineRuntime::new_in_process(se_config(), RuntimeMode::HeadlessDaemon).unwrap();
    for clip_idx in 0..2 {
        rt.send_command(EngineCommand::SeLoadClip {
            clip_idx,
            clip: voxid::file_source::DecodedAudioClip {
                sample_rate_hz: 48_000,
                frames: vec![[0.5_f32; 2]; CLIP_BLOCKS * FRAMES].into(),
            },
        })
        .unwrap();
    }
    let mut graph = rt.take_graph().unwrap();

    // One sound plays and two wait.
    for _ in 0..3 {
        rt.se_enqueue("se-a", "hit-se-a").unwrap();
    }
    assert!(se_peaks(&mut graph, 1)[0] > 0.1);
    fill_queue(&mut rt);
    assert_eq!(rt.se_clear_queue("se-a"), Ok(()));
    assert_eq!(rt.se_clear_queue("se-a"), Ok(()));
    // The queue that is empty.
    assert_eq!(rt.se_clear_queue("se-b"), Ok(()));
    assert_eq!(
        rt.se_enqueue("se-a", "hit-se-a"),
        Err(EngineError::CommandQueueFull)
    );

    let peaks = se_peaks(&mut graph, 4 * CLIP_BLOCKS);
    let (rest, after) = peaks.split_at(CLIP_BLOCKS - 1);
    assert!(rest.iter().all(|peak| *peak > 0.1), "{rest:?}");
    assert!(after.iter().all(|peak| *peak == 0.0), "{after:?}");
}
