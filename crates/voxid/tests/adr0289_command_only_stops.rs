//! Tests for root ADR 0289: an OFF or a mute that a client sends as a command only stays in every
//! audio graph that is made from the configuration later.
#![cfg(not(target_arch = "wasm32"))]

use voxid::config::{
    AudioGraphConfig, ChannelGroup, GroupKind, InputDevice, MixerSend, OutputDevice, SendTap,
    VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, RuntimeMode, commit_config_on_runtime,
    config_to_snapshot,
};
use voxid::mixer::{BusId, GroupId, InputId};

const FRAMES: usize = 128;
const SETTLING_BLOCKS: usize = 60;
// The configuration is sorted by `id`, so these are the places in `config`.
const MIC: InputId = InputId(0);
const MAIN: BusId = BusId(0);
const VOICES: GroupId = GroupId(0);

fn send(input_id: &str) -> MixerSend {
    MixerSend {
        input_id: input_id.to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    }
}

fn config(has_node_graph: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("b-mic", "Mic"));
    cfg.inputs.push(InputDevice::new("c-line", "Line"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    let mut voices = ChannelGroup::new("voices", "Voices", GroupKind::Dca);
    voices.member_ids.push("b-mic".to_string());
    cfg.groups.push(voices);
    cfg.sends.push(send("b-mic"));
    cfg.sends.push(send("c-line"));
    with_node_graph(cfg, has_node_graph)
}

fn with_node_graph(mut cfg: VoxidConfig, has_node_graph: bool) -> VoxidConfig {
    cfg.graph = has_node_graph.then(|| AudioGraphConfig::from_legacy_sends(&cfg));
    cfg
}

/// Another input makes the daemon reopen the devices and rebuild the graph. It sorts first, so the
/// other inputs get new numbers.
fn with_added_input(cfg: &VoxidConfig) -> VoxidConfig {
    let mut next = cfg.clone();
    next.inputs.push(InputDevice::new("a-extra", "Extra"));
    with_node_graph(next, cfg.graph.is_some())
}

fn runtime(cfg: &VoxidConfig) -> AudioEngineRuntime {
    AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap()
}

/// Feeds a constant signal to the input `source` and returns the peak of the output `main`.
fn peak(rt: &mut AudioEngineRuntime, source: &str, blocks: usize) -> f32 {
    let source_index = rt.input_id(source).unwrap().0 as usize;
    let signal = [[0.5_f32; 2]; FRAMES];
    let silence = [[0.0_f32; 2]; FRAMES];
    let inputs: Vec<&[[f32; 2]]> = (0..rt.config().inputs.len())
        .map(|index| {
            if index == source_index {
                &signal[..]
            } else {
                &silence[..]
            }
        })
        .collect();
    let mut graph = rt.take_graph().unwrap();
    let mut max = 0.0_f32;
    for _ in 0..blocks {
        let mut main = [[0.0_f32; 2]; FRAMES];
        let mut monitor = [[0.0_f32; 2]; FRAMES];
        graph.process_block(&inputs, &mut [&mut main[..]], &mut monitor, FRAMES);
        max = main.iter().flatten().fold(max, |max, s| max.max(s.abs()));
    }
    rt.restore_graph(graph);
    max
}

fn assert_audible(rt: &mut AudioEngineRuntime, source: &str, case: &str) {
    let level = peak(rt, source, SETTLING_BLOCKS);
    assert!(level > 0.1, "{case}: {source} is silent ({level})");
}

/// Every block counts, from the first one on.
fn assert_silent(rt: &mut AudioEngineRuntime, source: &str, case: &str) {
    let level = peak(rt, source, SETTLING_BLOCKS);
    assert!(level == 0.0, "{case}: {source} is heard ({level})");
}

/// Lets the graph take what is queued and finish its ramps.
fn settle(rt: &mut AudioEngineRuntime) {
    peak(rt, "b-mic", SETTLING_BLOCKS);
}

fn stops() -> Vec<(&'static str, EngineCommand)> {
    let input_enabled = |id, enabled| EngineCommand::SetInputEnabled { id, enabled };
    let snapshot = |change: fn(&mut VoxidConfig)| {
        let mut cfg = config(false);
        change(&mut cfg);
        EngineCommand::ApplySnapshot(config_to_snapshot(&cfg).unwrap())
    };
    vec![
        ("input off", input_enabled(MIC, false)),
        (
            "input mute",
            EngineCommand::SetInputMute {
                id: MIC,
                muted: true,
            },
        ),
        (
            "output mute",
            EngineCommand::SetBusMute {
                id: MAIN,
                muted: true,
            },
        ),
        (
            "group mute",
            EngineCommand::SetGroupMute {
                id: VOICES,
                muted: true,
            },
        ),
        (
            "group off",
            EngineCommand::SetGroupEnabled {
                id: VOICES,
                enabled: false,
            },
        ),
        (
            "snapshot with input mute",
            snapshot(|cfg| cfg.inputs[0].mute = true),
        ),
        (
            "snapshot with output mute",
            snapshot(|cfg| cfg.outputs[0].mute = true),
        ),
        (
            "snapshot with group mute",
            snapshot(|cfg| cfg.groups[0].mute = true),
        ),
        (
            "snapshot with input off",
            snapshot(|cfg| cfg.inputs[0].enabled = false),
        ),
    ]
}

/// The commands that undo each of [`stops`].
fn undo(stop: &EngineCommand) -> EngineCommand {
    match stop.clone() {
        EngineCommand::SetInputEnabled { id, .. } => {
            EngineCommand::SetInputEnabled { id, enabled: true }
        }
        EngineCommand::SetInputMute { id, .. } => EngineCommand::SetInputMute { id, muted: false },
        EngineCommand::SetBusMute { id, .. } => EngineCommand::SetBusMute { id, muted: false },
        EngineCommand::SetGroupMute { id, .. } => EngineCommand::SetGroupMute { id, muted: false },
        EngineCommand::SetGroupEnabled { id, .. } => {
            EngineCommand::SetGroupEnabled { id, enabled: true }
        }
        _ => EngineCommand::ApplySnapshot(config_to_snapshot(&config(false)).unwrap()),
    }
}

fn fill_queue(rt: &mut AudioEngineRuntime) {
    while rt
        .send_command(EngineCommand::SetMasterBypass(false))
        .is_ok()
    {}
}

#[test]
fn adr0289_i3_off_and_mute_are_silent_from_the_first_block() {
    for has_node_graph in [false, true] {
        for (name, stop) in stops() {
            let case = format!("{name}, node graph {has_node_graph}, reopened");
            let cfg = config(has_node_graph);
            let mut rt = runtime(&cfg);
            assert_audible(&mut rt, "b-mic", &case);
            rt.send_client_command(stop).unwrap();
            settle(&mut rt);
            commit_config_on_runtime(&mut rt, with_added_input(&cfg), None).unwrap();
            assert_silent(&mut rt, "b-mic", &case);
        }

        let mut cfg = config(has_node_graph);
        cfg.inputs[0].mute = true;
        let mut rt = runtime(&cfg);
        commit_config_on_runtime(&mut rt, with_added_input(&cfg), None).unwrap();
        assert_silent(&mut rt, "b-mic", "muted in the configuration");
    }
}

#[test]
fn adr0289_i3_off_and_mute_survive_a_snapshot_for_the_driver() {
    for has_node_graph in [false, true] {
        for (name, stop) in stops() {
            let case = format!("{name}, node graph {has_node_graph}, snapshot");
            let mut cfg = config(has_node_graph);
            let mut rt = runtime(&cfg);
            rt.send_client_command(stop).unwrap();
            settle(&mut rt);
            // The driver has the graph, so the configuration reaches it as a snapshot.
            let graph = rt.take_graph().unwrap();
            cfg.inputs[1].gain_db = -3.0;
            rt.reload_config(cfg).unwrap();
            rt.restore_graph(graph);
            assert_silent(&mut rt, "b-mic", &case);
        }
    }
}

#[test]
fn adr0289_i3_opposite_command_ends_the_stop() {
    for (name, stop) in stops() {
        let cfg = config(false);
        let mut rt = runtime(&cfg);
        let opposite = undo(&stop);
        rt.send_client_command(stop).unwrap();
        rt.send_client_command(opposite).unwrap();
        settle(&mut rt);
        commit_config_on_runtime(&mut rt, with_added_input(&cfg), None).unwrap();
        assert_audible(&mut rt, "b-mic", name);
    }
}

#[test]
fn adr0289_i3_refused_command_leaves_the_stops_as_they_were() {
    let on = EngineCommand::SetInputEnabled {
        id: MIC,
        enabled: true,
    };
    let off = EngineCommand::SetInputEnabled {
        id: MIC,
        enabled: false,
    };
    for (accepted, refused, is_silent) in [(Some(off.clone()), on, true), (None, off, false)] {
        let cfg = config(false);
        let mut rt = runtime(&cfg);
        if let Some(command) = accepted {
            rt.send_client_command(command).unwrap();
        }
        fill_queue(&mut rt);
        assert_eq!(
            rt.send_client_command(refused),
            Err(EngineError::CommandQueueFull)
        );
        settle(&mut rt);
        commit_config_on_runtime(&mut rt, with_added_input(&cfg), None).unwrap();
        if is_silent {
            assert_silent(&mut rt, "b-mic", "refused ON");
        } else {
            assert_audible(&mut rt, "b-mic", "refused OFF");
        }
    }
}

#[test]
fn adr0289_i3_change_of_the_item_in_the_configuration_ends_the_stop() {
    type Change = fn(&mut VoxidConfig, bool);
    let changes: [Change; 5] = [
        |cfg, is_on| cfg.inputs[0].enabled = is_on,
        |cfg, is_on| cfg.inputs[0].mute = !is_on,
        // An output that is OFF is muted in the graph, so its ON ends the mute as well.
        |cfg, is_on| cfg.outputs[0].enabled = is_on,
        |cfg, is_on| cfg.groups[0].mute = !is_on,
        |cfg, is_on| cfg.groups[0].enabled = is_on,
    ];
    for ((name, stop), change) in stops().into_iter().zip(changes) {
        let mut cfg = config(false);
        let mut rt = runtime(&cfg);
        rt.send_client_command(stop).unwrap();
        for is_on in [false, true] {
            change(&mut cfg, is_on);
            commit_config_on_runtime(&mut rt, cfg.clone(), None).unwrap();
        }
        settle(&mut rt);
        commit_config_on_runtime(&mut rt, with_added_input(&cfg), None).unwrap();
        assert_audible(&mut rt, "b-mic", name);
    }
}

#[test]
fn adr0289_i3_stop_follows_its_id_and_ends_when_the_id_is_gone() {
    let cfg = config(false);
    let mut rt = runtime(&cfg);
    rt.send_client_command(EngineCommand::SetInputMute {
        id: MIC,
        muted: true,
    })
    .unwrap();
    settle(&mut rt);

    commit_config_on_runtime(&mut rt, with_added_input(&cfg), None).unwrap();
    assert_eq!(rt.input_id("b-mic"), Some(InputId(1)));
    assert_silent(&mut rt, "b-mic", "renumbered");
    assert_audible(&mut rt, "c-line", "renumbered");

    let mut removed = cfg.clone();
    removed.inputs.remove(0);
    removed.sends.remove(0);
    removed.groups[0].member_ids.clear();
    commit_config_on_runtime(&mut rt, removed, None).unwrap();
    commit_config_on_runtime(&mut rt, cfg, None).unwrap();
    assert_audible(&mut rt, "b-mic", "added again");
}

#[test]
fn adr0289_i4_stop_by_command_does_not_change_the_configuration() {
    let cfg = config(false);
    let mut rt = runtime(&cfg);
    for (_, stop) in stops() {
        rt.send_client_command(stop).unwrap();
    }
    assert_eq!(rt.config(), &cfg.normalized());
    assert_eq!(rt.config_revision(), 0);

    let next = with_added_input(&cfg);
    commit_config_on_runtime(&mut rt, next.clone(), None).unwrap();
    assert_eq!(rt.config(), &next.normalized());
}

#[cfg(feature = "ipc")]
#[test]
fn adr0289_i3_live_commit_with_an_on_ends_the_stop() {
    use voxid::engine::{LiveCommitPayload, apply_live_commit_on_runtime};

    let cfg = config(false);
    let mut rt = runtime(&cfg);
    rt.send_client_command(EngineCommand::SetInputMute {
        id: MIC,
        muted: true,
    })
    .unwrap();
    // The configuration already has the value, but the graph takes the command.
    let payload = LiveCommitPayload {
        expected_revision: rt.config_revision(),
        commands: vec![EngineCommand::SetInputMute {
            id: MIC,
            muted: false,
        }],
        input_driver_toggles: Vec::new(),
        output_driver_toggles: Vec::new(),
    };
    apply_live_commit_on_runtime(&mut rt, &payload, None)
        .unwrap()
        .unwrap();
    settle(&mut rt);
    commit_config_on_runtime(&mut rt, with_added_input(&cfg), None).unwrap();
    assert_audible(&mut rt, "b-mic", "live commit");
}
