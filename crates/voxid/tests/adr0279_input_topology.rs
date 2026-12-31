//! Tests for root ADR 0279: inputs come and go while the other streams run.
#![cfg(not(target_arch = "wasm32"))]

#[path = "common/fake_io.rs"]
mod fake_io;

use std::time::Duration;

use voxid::config::{
    AudioTrackConfig, BgmTransitionMode, DuckingTarget, InputDevice, InputSourceKind,
    RecordingTarget, SidechainDuckingConfig, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommand, EngineError, ReconcilePlan,
    RuntimeMode, commit_config_on_runtime,
};
use voxid::file_source::SymphoniaAudioDecoder;
use voxid::mixer::StereoFrame;
use voxid::recording::{WAV_HEADER_SIZE, write_wav_header_bytes};
use voxid::telemetry::ChannelId;

use fake_io::{
    BLOCK, FakeIo, Stuck, add_input, config_with, input_mut, level_of, mic, remove_input,
    with_node_graph,
};

fn start(config: VoxidConfig) -> (AudioEngineRuntime, FakeIo) {
    let mut runtime =
        AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();
    let mut io = FakeIo::started(&mut runtime);
    io.run_blocks(40);
    (runtime, io)
}

/// Commits the configuration after `change`.
fn commit(
    runtime: &mut AudioEngineRuntime,
    io: &mut FakeIo,
    change: impl FnOnce(&mut VoxidConfig),
) -> Result<ReconcilePlan, EngineError> {
    let mut next = runtime.config().clone();
    change(&mut next);
    commit_config_on_runtime(runtime, next, Some(io))
}

fn two_mics() -> VoxidConfig {
    config_with(vec![mic("in-1", "mic 1"), mic("in-2", "mic 2")])
}

#[test]
fn adr0279_a1_i1_other_streams_are_never_reopened() {
    let (mut runtime, mut io) = start(two_mics());
    let played = io.heard[0].len();

    commit(&mut runtime, &mut io, |c| {
        add_input(c, mic("in-10", "mic 10"))
    })
    .unwrap();
    assert_eq!(io.log, ["open in-10"]);
    commit(&mut runtime, &mut io, |c| {
        input_mut(c, "in-10").driver_device = Some("mic 11".to_string());
    })
    .unwrap();
    assert_eq!(io.log[1..], ["close in-10", "open in-10"]);
    commit(&mut runtime, &mut io, |c| remove_input(c, "in-10")).unwrap();
    assert_eq!(io.log[3..], ["close in-10"]);

    assert_eq!(io.open_inputs(), ["in-1", "in-2"]);
    assert_eq!(*runtime.config(), two_mics());
    // Every callback gave a full block to every output.
    let blocks = (io.heard[0].len() - played) / BLOCK;
    assert!(blocks > 0);
    assert!(
        io.heard
            .iter()
            .all(|heard| heard.len() == io.heard[0].len())
    );
}

fn level(io: &mut FakeIo, device: &str) -> f64 {
    let heard = io.listen();
    level_of(device, &heard)
}

/// Whether the first output plays `device`.
fn plays(io: &mut FakeIo, device: &str) -> bool {
    level(io, device) > 0.02
}

fn mute(runtime: &mut AudioEngineRuntime, id: &str) {
    let id = runtime.input_id(id).unwrap();
    let command = EngineCommand::SetInputMute { id, muted: true };
    runtime.send_client_command(command).unwrap();
}

/// Leaves room for `count` commands besides the places of the stops.
fn fill_queue_except(runtime: &mut AudioEngineRuntime, count: usize) {
    let id = runtime.input_id("in-1").unwrap();
    for _ in 0..DEFAULT_COMMAND_QUEUE_CAPACITY - count {
        let command = EngineCommand::SetInputGainDb { id, gain_db: 0.0 };
        runtime.send_command(command).unwrap();
    }
}

fn add_ducking(config: &mut VoxidConfig) {
    let target = DuckingTarget::Input("in-2".to_string());
    let rule = SidechainDuckingConfig::new("duck", "in-1", target);
    config.ducking.push(rule);
}

/// Everything that keeps a state between two blocks: ducking, delay, EQ, a track that plays, and in
/// the node graph a reverb and a limiter.
fn config_with_state(has_node_graph: bool, assets: &Assets) -> VoxidConfig {
    let mut config = two_mics();
    add_ducking(&mut config);
    input_mut(&mut config, "in-1").delay_ms = 20.0;
    config.bgm_deck.tracks = vec![assets.track("song")];
    config.bgm_deck.active_track_id = Some("song".to_string());
    let deck = InputDevice {
        source_kind: InputSourceKind::BgmDeck,
        ..InputDevice::new("in-15", "deck")
    };
    add_input(&mut config, deck);
    if has_node_graph {
        with_node_graph(config)
    } else {
        config.normalized()
    }
}

struct Assets(std::path::PathBuf);

impl Assets {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("v0279-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn track(&self, id: &str) -> AudioTrackConfig {
        let path = self.0.join(format!("{id}.wav"));
        let frames = 96_000_u32;
        let mut bytes = write_wav_header_bytes(frames * 8).to_vec();
        for n in 0..frames {
            let sample = ((n % 480) as f32 / 480.0 - 0.5) * 0.1;
            bytes.extend([sample, -sample].iter().flat_map(|s| s.to_le_bytes()));
        }
        std::fs::write(&path, bytes).unwrap();
        AudioTrackConfig {
            playback_mode: Default::default(),
            id: id.to_string(),
            name: id.to_string(),
            path: path.display().to_string(),
        }
    }
}

impl Drop for Assets {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn adr0279_i2_other_outputs_keep_their_samples() {
    for has_node_graph in [false, true] {
        let assets = Assets::new(&format!("i2-{has_node_graph}"));
        let config = config_with_state(has_node_graph, &assets);
        let run = |changes: bool| {
            let mut runtime =
                AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                    .unwrap();
            assert!(runtime.load_file_sources(&SymphoniaAudioDecoder).is_empty());
            let play = EngineCommand::BgmPlay {
                track_idx: Some(0),
                mode: BgmTransitionMode::Instant,
                fade_seconds: 0.0,
            };
            runtime.send_command(play).unwrap();
            let mut io = FakeIo::started(&mut runtime);
            io.run_blocks(40);
            if changes {
                commit(&mut runtime, &mut io, |c| {
                    add_input(c, mic("in-10", "silent 1"));
                    add_input(c, mic("in-0", "silent 2"));
                })
                .unwrap();
                io.run_blocks(20);
                commit(&mut runtime, &mut io, |c| {
                    remove_input(c, "in-0");
                    input_mut(c, "in-10").driver_device = Some("silent 3".to_string());
                })
                .unwrap();
                assert!(!io.log.iter().any(|line| line == "stop"), "{:?}", io.log);
            }
            let left = 300 - io.heard[0].len() / BLOCK;
            io.run_blocks(left);
            io.heard
        };
        let (quiet, changed) = (run(false), run(true));
        assert!(quiet[1].iter().any(|frame| frame[0].abs() > 0.05));
        for (output, (quiet, changed)) in quiet.iter().zip(&changed).enumerate() {
            let same = quiet.iter().zip(changed).position(|(a, b)| a != b);
            assert_eq!(same, None, "nodes: {has_node_graph}, output {output}");
            assert_eq!(quiet.len(), changed.len());
        }
    }
}

#[test]
fn adr0279_i4_commands_reach_their_input_before_and_after_the_change() {
    for has_node_graph in [false, true] {
        for reopens in [false, true] {
            let mut config = two_mics();
            add_input(&mut config, mic("in-3", "mic 3"));
            if has_node_graph {
                config = with_node_graph(config);
            }
            let (mut runtime, mut io) = start(config);
            // Still in the queue when the numbers change.
            mute(&mut runtime, "in-2");
            commit(&mut runtime, &mut io, |c| {
                add_input(c, mic("in-10", "mic 10"));
                if reopens {
                    c.audio.buffer_frames = 256;
                }
            })
            .unwrap();
            assert_eq!(io.log.contains(&"stop".to_string()), reopens);
            assert_eq!(runtime.input_id("in-3").unwrap().0, 3);
            let case = format!("nodes: {has_node_graph}, reopens: {reopens}");
            let heard = io.listen();
            for (device, is_heard) in [("mic 1", true), ("mic 2", false), ("mic 3", true)] {
                assert_eq!(
                    level_of(device, &heard) > 0.02,
                    is_heard,
                    "{case}: {device}"
                );
            }
            assert!(level_of("mic 10", &heard) > 0.02, "{case}");
            mute(&mut runtime, "in-3");
            let heard = io.listen();
            for (device, is_heard) in [("mic 1", true), ("mic 3", false), ("mic 10", true)] {
                assert_eq!(
                    level_of(device, &heard) > 0.02,
                    is_heard,
                    "{case}: {device}"
                );
            }
        }
    }
}

#[test]
fn adr0279_i4_ducking_and_nodes_keep_their_targets() {
    for has_node_graph in [false, true] {
        let mut config = two_mics();
        if has_node_graph {
            config = with_node_graph(config);
        }
        add_ducking(&mut config);
        let (mut runtime, mut io) = start(config);
        let before = level(&mut io, "mic 2");
        commit(&mut runtime, &mut io, |c| {
            add_input(c, mic("in-10", "mic 10"))
        })
        .unwrap();
        let heard = io.listen();
        assert!((level_of("mic 2", &heard) / before - 1.0).abs() < 0.2);
        assert!(
            level_of("mic 10", &heard) > 2.0 * before,
            "{has_node_graph}"
        );

        // The rule goes with its trigger, and a node still gets its own commands.
        commit(&mut runtime, &mut io, |c| {
            remove_input(c, "in-1");
            c.ducking.clear();
        })
        .unwrap();
        assert!(level(&mut io, "mic 2") > 2.0 * before);
        assert!(!io.log.iter().any(|line| line == "stop"));
        if has_node_graph {
            let node_index = runtime.graph_node_index("node of in-2").unwrap();
            let enabled = false;
            let off = EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled,
            };
            runtime.send_command(off).unwrap();
            let heard = io.listen();
            assert!(level_of("mic 2", &heard) < 0.001);
            assert!(level_of("mic 10", &heard) > 0.02);
        }
    }
}

/// Records `target` while `change` is made, and returns the left channel.
fn record_during(
    name: &str,
    target: &str,
    changes: &[&dyn Fn(&mut VoxidConfig)],
    stuck: Option<Stuck>,
    runs_late: bool,
) -> Vec<StereoFrame> {
    let assets = Assets::new(name);
    let mut config = two_mics();
    add_input(&mut config, mic("in-3", "mic 3"));
    let (mut runtime, mut io) = start(config);
    io.runs_late = runs_late;
    let id = target.to_string();
    let path = runtime
        .start_recording(
            &assets.0.join("config.toml"),
            Some(RecordingTarget::Input { id }),
        )
        .unwrap();
    for change in changes {
        io.run_blocks(100);
        io.stuck = stuck;
        commit(&mut runtime, &mut io, change).unwrap();
    }
    io.run_blocks(200);
    let summary = runtime.stop_recording().unwrap();
    assert_eq!(summary.dropped_frames, 0);
    let bytes = std::fs::read(path).unwrap();
    let samples: Vec<f32> = bytes[WAV_HEADER_SIZE..]
        .chunks(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    samples.chunks(2).map(|s| [s[0], s[1]]).collect()
}

#[test]
fn adr0279_i5_recording_follows_the_id() {
    let add = |c: &mut VoxidConfig| add_input(c, mic("in-10", "mic 10"));
    let select = |c: &mut VoxidConfig| {
        input_mut(c, "in-2").driver_device = Some("mic 12".to_string());
    };
    let remove = |c: &mut VoxidConfig| remove_input(c, "in-2");
    let add_again = |c: &mut VoxidConfig| add_input(c, mic("in-2", "mic 2"));
    let reopen = |c: &mut VoxidConfig| {
        add_input(c, mic("in-10", "mic 10"));
        c.audio.buffer_frames = 256;
    };
    let tail = |frames: &[StereoFrame]| frames[frames.len() - 8192..].to_vec();

    let remove_first = |c: &mut VoxidConfig| remove_input(c, "in-1");
    for (name, change, stuck, runs_late) in [
        ("add", &add as &dyn Fn(&mut VoxidConfig), None, false),
        ("reopen", &reopen, None, false),
        ("stuck", &add, Some(Stuck::Now), false),
        ("late", &add, Some(Stuck::Now), true),
        ("stuck-1", &add, Some(Stuck::AfterBlocks(1)), false),
        // The late block makes the swap, and the numbers change only once.
        ("late-4", &remove_first, Some(Stuck::AfterBlocks(4)), true),
    ] {
        let end = tail(&record_during(name, "in-2", &[change], stuck, runs_late));
        assert!(level_of("mic 2", &end) > 0.02, "{name}");
        assert!(level_of("mic 3", &end) < 0.001, "{name}");
        assert!(level_of("mic 10", &end) < 0.001, "{name}");
    }
    let end = tail(&record_during("select", "in-2", &[&select], None, false));
    assert!(level_of("mic 12", &end) > 0.02);

    // Removed, and then another input of the same name: nothing more is written.
    let gone = record_during("gone", "in-2", &[&remove], None, false);
    let again = record_during("again", "in-2", &[&remove, &add_again], None, false);
    assert!(gone.len() < 110 * BLOCK, "{}", gone.len());
    assert_eq!(gone.len(), again.len());
}

#[test]
fn adr0279_i6_device_that_does_not_open_faults_only_its_input() {
    let (mut runtime, mut io) = start(two_mics());
    io.broken
        .extend(["mic 10".to_string(), "mic 11".to_string()]);
    commit(&mut runtime, &mut io, |c| {
        add_input(c, mic("in-10", "mic 10"))
    })
    .unwrap();
    assert_eq!(io.log, ["fail in-10"]);
    assert_eq!(io.faulted.iter().collect::<Vec<_>>(), ["in-10"]);
    assert!(
        runtime
            .config()
            .inputs
            .iter()
            .any(|i| i.id == "in-10" && i.enabled)
    );
    assert!(plays(&mut io, "mic 1") && plays(&mut io, "mic 2"));

    // Selected anew, it is reported for the new device, and once it is gone not at all.
    let epoch = io.stream_epoch;
    commit(&mut runtime, &mut io, |c| {
        input_mut(c, "in-10").driver_device = Some("mic 12".to_string());
    })
    .unwrap();
    assert!(io.faulted.is_empty());
    assert!(io.stream_epoch > epoch);
    assert!(plays(&mut io, "mic 12"));
    commit(&mut runtime, &mut io, |c| {
        input_mut(c, "in-10").driver_device = Some("mic 11".to_string());
    })
    .unwrap();
    commit(&mut runtime, &mut io, |c| remove_input(c, "in-10")).unwrap();
    assert!(io.faulted.is_empty());
}

#[test]
fn adr0279_i7_one_swap_takes_all_changes_and_an_off_comes_before_the_new_device() {
    let mut config = two_mics();
    add_input(&mut config, mic("in-3", "mic 3"));
    add_input(&mut config, mic("in-4", "mic 4"));
    let (mut runtime, mut io) = start(config);
    let revision = runtime.config_revision();
    let plan = commit(&mut runtime, &mut io, |c| {
        remove_input(c, "in-1");
        add_input(c, mic("in-10", "mic 10"));
        input_mut(c, "in-2").driver_device = Some("mic 12".to_string());
        input_mut(c, "in-3").enabled = false;
        input_mut(c, "in-4").gain_db = -60.0;
    })
    .unwrap();
    assert!(matches!(plan, ReconcilePlan::InputTopology(_)));
    assert_eq!(
        io.log,
        [
            "close in-1",
            "close in-2",
            "close in-3",
            "open in-10",
            "open in-2"
        ]
    );
    assert_eq!(runtime.config_revision(), revision + 1);
    let heard = io.listen();
    for (number, is_heard) in [
        (1, false),
        (2, false),
        (3, false),
        (4, false),
        (10, true),
        (12, true),
    ] {
        let device = format!("mic {number}");
        assert_eq!(level_of(&device, &heard) > 0.02, is_heard, "{device}");
    }
}

#[test]
fn adr0279_i7_first_input_and_the_32nd_can_be_added_but_not_the_33rd() {
    let (mut runtime, mut io) = start(config_with(Vec::new()));
    commit(&mut runtime, &mut io, |c| {
        add_input(c, mic("in-1", "mic 1"))
    })
    .unwrap();
    assert!(plays(&mut io, "mic 1"));
    for n in 2..=32 {
        let id = format!("in-{n}");
        commit(&mut runtime, &mut io, |c| add_input(c, mic(&id, "silent"))).unwrap();
    }
    let before = runtime.config().clone();
    let err = commit(&mut runtime, &mut io, |c| {
        add_input(c, mic("in-33", "silent"))
    })
    .unwrap_err();
    assert!(matches!(err, EngineError::InvalidConfig(_)), "{err}");
    assert_eq!(*runtime.config(), before);
    assert!(plays(&mut io, "mic 1"));
    commit(&mut runtime, &mut io, |c| {
        c.inputs.clear();
        c.sends.clear();
    })
    .unwrap();
    assert!(!plays(&mut io, "mic 1"));
    assert!(!io.log.iter().any(|line| line == "stop"));
}

#[test]
fn adr0279_i7_swap_needs_room_for_the_whole_change() {
    // The end of two inputs, the swap, one mute, and one volume.
    const NEEDED: usize = 5;
    for (room, fits) in [(NEEDED - 1, false), (NEEDED, true)] {
        let mut config = two_mics();
        add_input(&mut config, mic("in-3", "mic 3"));
        add_input(&mut config, mic("in-4", "mic 4"));
        let (mut runtime, mut io) = start(config);
        let before = runtime.config().clone();
        fill_queue_except(&mut runtime, room);
        let result = commit(&mut runtime, &mut io, |c| {
            remove_input(c, "in-1");
            input_mut(c, "in-2").driver_device = Some("mic 12".to_string());
            input_mut(c, "in-3").mute = true;
            input_mut(c, "in-4").gain_db = -60.0;
        });
        let heard = io.listen();
        let is_heard = |device: &str| level_of(device, &heard) > 0.02;
        assert!(!is_heard("mic 1") && !is_heard("mic 3"));
        assert_eq!(is_heard("mic 12"), fits);
        assert_eq!(is_heard("mic 2"), !fits);
        assert_eq!(is_heard("mic 4"), !fits);
        if fits {
            result.unwrap();
            continue;
        }
        let Err(EngineError::OnlyStopsApplied(reason)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(*reason, EngineError::CommandQueueFull);
        let mut stopped = before;
        input_mut(&mut stopped, "in-1").enabled = false;
        input_mut(&mut stopped, "in-3").mute = true;
        assert_eq!(*runtime.config(), stopped);
        assert_eq!(io.log, ["close in-1"]);
    }
}

#[test]
fn adr0279_i7_stop_by_command_outlives_a_new_device() {
    let (mut runtime, mut io) = start(two_mics());
    mute(&mut runtime, "in-2");
    commit(&mut runtime, &mut io, |c| {
        input_mut(c, "in-2").driver_device = Some("mic 12".to_string());
    })
    .unwrap();
    assert_eq!(io.log, ["close in-2", "open in-2"]);
    assert!(!plays(&mut io, "mic 12"));
    assert!(!runtime.config().inputs[1].mute);
    let id = runtime.input_id("in-2").unwrap();
    let unmute = EngineCommand::SetInputMute { id, muted: false };
    runtime.send_client_command(unmute).unwrap();
    assert!(plays(&mut io, "mic 12"));
}

#[test]
fn adr0279_i7_changes_of_streams_are_refused_during_a_recovery() {
    type Change = (&'static str, fn(&mut VoxidConfig));
    let changes: [Change; 4] = [
        ("add", |c| add_input(c, mic("in-10", "mic 10"))),
        ("remove", |c| remove_input(c, "in-1")),
        ("select", |c| {
            input_mut(c, "in-1").driver_device = Some("mic 12".to_string());
        }),
        ("block", |c| c.audio.buffer_frames = 256),
    ];
    for is_away in [false, true] {
        for (name, change) in changes {
            for mutes in [false, true] {
                let mut config = two_mics();
                add_input(&mut config, mic("in-3", "mic 3"));
                let (mut runtime, mut io) = start(config);
                let before = runtime.config().clone();
                let revision = runtime.config_revision();
                io.lost.extend((!is_away).then(|| "in-3".to_string()));
                let mut next = before.clone();
                change(&mut next);
                input_mut(&mut next, "in-2").mute = mutes;
                let driver = (!is_away).then_some(&mut io).map(|io| io as _);
                let err = commit_config_on_runtime(&mut runtime, next, driver).unwrap_err();

                let case = format!("{name}, mutes: {mutes}, away: {is_away}");
                let removes = name == "remove";
                if mutes || removes {
                    let reason = Box::new(EngineError::IoRecovering);
                    assert_eq!(err, EngineError::OnlyStopsApplied(reason), "{case}");
                } else {
                    assert_eq!(err, EngineError::IoRecovering, "{case}");
                }
                let mut stopped = before;
                input_mut(&mut stopped, "in-2").mute = mutes;
                input_mut(&mut stopped, "in-1").enabled = !removes;
                assert_eq!(*runtime.config(), stopped, "{case}");
                let steps = u64::from(mutes || removes);
                assert_eq!(runtime.config_revision(), revision + steps, "{case}");
                assert!(io.log.is_empty(), "{case}: {:?}", io.log);
                // The numbers are those of the graph.
                let volume = runtime.config().inputs.iter().position(|i| i.id == "in-3");
                assert_eq!(
                    runtime.input_id("in-3").unwrap().0 as usize,
                    volume.unwrap()
                );
                let heard = io.listen();
                assert_eq!(level_of("mic 2", &heard) > 0.02, !mutes, "{case}");
                assert_eq!(level_of("mic 1", &heard) > 0.02, !removes, "{case}");
            }
        }
    }
}

#[test]
fn adr0279_i7_devices_lost_during_the_swap_only_delay_the_devices() {
    let change = |c: &mut VoxidConfig| {
        remove_input(c, "in-1");
        add_input(c, mic("in-10", "mic 10"));
    };
    // One that is to be closed anyway: after a second, and the new device opens at once.
    let (mut runtime, mut io) = start(two_mics());
    io.loses_while_waiting = Some("in-1".to_string());
    commit(&mut runtime, &mut io, change).unwrap();
    assert_eq!(io.log, ["close in-1", "open in-10"]);
    assert!(io.elapsed() >= Duration::from_secs(1));

    // One that stays: the resync after the recovery opens the new device.
    let (mut runtime, mut io) = start(two_mics());
    io.loses_while_waiting = Some("in-2".to_string());
    commit(&mut runtime, &mut io, change).unwrap();
    assert_eq!(io.log, ["close in-1"]);
    let mut wanted = two_mics();
    change(&mut wanted);
    assert_eq!(*runtime.config(), wanted.normalized());
    let running = io.running_config().unwrap();
    assert_eq!(running.inputs[0].id, "in-10");
    assert!(
        !running.inputs[0].enabled,
        "the resync must see a difference"
    );

    // The master: its callbacks may pause for up to three seconds.
    let (mut runtime, mut io) = start(two_mics());
    io.stuck = Some(Stuck::Now);
    io.loses_master_after = Some(Duration::from_millis(900));
    commit(&mut runtime, &mut io, change).unwrap();
    assert_eq!(io.log[..2], ["stop", "start"]);
    assert!(io.elapsed() >= Duration::from_secs(3));
}

#[test]
fn adr0279_i7_new_direct_input_opens_all_once_and_an_off_one_does_not() {
    for enabled in [true, false] {
        let (mut runtime, mut io) = start(two_mics());
        commit(&mut runtime, &mut io, |c| {
            // The device of the monitor.
            add_input(
                c,
                InputDevice {
                    enabled,
                    ..mic("in-10", "speaker")
                },
            );
        })
        .unwrap();
        let stops = io.log.iter().filter(|line| *line == "stop").count();
        assert_eq!(stops, usize::from(enabled));
        // The direct input gets another number, which is no change of the direct inputs.
        io.log.clear();
        commit(&mut runtime, &mut io, |c| {
            add_input(c, mic("in-0", "mic 5"))
        })
        .unwrap();
        assert_eq!(io.log, ["open in-0"]);
        let heard = io.listen();
        for device in ["mic 1", "mic 2", "mic 5"] {
            assert!(level_of(device, &heard) > 0.02, "{enabled} {device}");
        }
        commit(&mut runtime, &mut io, |c| remove_input(c, "in-10")).unwrap();
        let stops = io.log.iter().filter(|line| *line == "stop").count();
        assert_eq!(stops, usize::from(enabled));
    }
}

#[test]
fn adr0279_i8_swap_that_does_not_come_back_opens_all_again_without_leftovers() {
    // The silence takes four blocks, and the swap one more.
    for (blocks, runs_late) in (0..=6).flat_map(|n| [(n, false), (n, true)]) {
        let (mut runtime, mut io) = start(two_mics());
        io.runs_late = runs_late;
        mute(&mut runtime, "in-2");
        io.stuck = Some(Stuck::AfterBlocks(blocks));
        let change = |c: &mut VoxidConfig| {
            remove_input(c, "in-1");
            add_input(c, mic("in-10", "mic 10"));
        };
        commit(&mut runtime, &mut io, change).unwrap();
        let reopened = io.log.iter().any(|line| line == "stop");
        assert_eq!(reopened, blocks < 5, "{blocks}");
        if reopened {
            assert_eq!(io.elapsed(), Duration::from_secs(1), "{blocks}");
        }
        assert_eq!(io.log.iter().filter(|l| *l == "open in-10").count(), 1);
        let (live, used) = io.swapped_slots();
        assert_eq!(live, used, "{blocks} {runs_late}");
        // A late block that finds the swap makes it, and all is opened again nevertheless.
        let is_used = !reopened || (runs_late && blocks == 4);
        assert!(used <= usize::from(is_used), "{blocks} {runs_late}");
        io.stuck = None;
        let heard = io.listen();
        for (device, is_heard) in [("mic 1", false), ("mic 2", false), ("mic 10", true)] {
            assert_eq!(
                level_of(device, &heard) > 0.02,
                is_heard,
                "{blocks}: {device}"
            );
        }

        // The next change uses its own state.
        io.log.clear();
        commit(&mut runtime, &mut io, |c| {
            add_input(c, mic("in-11", "mic 11"))
        })
        .unwrap();
        assert_eq!(io.log, ["open in-11"]);
        let heard = io.listen();
        for (device, is_heard) in [("mic 2", false), ("mic 10", true), ("mic 11", true)] {
            assert_eq!(
                level_of(device, &heard) > 0.02,
                is_heard,
                "{blocks}: {device}"
            );
        }
        let (live, used) = io.swapped_slots();
        assert_eq!(live, used, "{blocks}");
    }
}

#[test]
fn adr0279_i10_meters_follow_their_channels() {
    for has_node_graph in [false, true] {
        let mut config = two_mics();
        if has_node_graph {
            config = with_node_graph(config);
        }
        let (mut runtime, mut io) = start(config);
        let last_seqs = |runtime: &mut AudioEngineRuntime| {
            let mut last = std::collections::BTreeMap::new();
            runtime.drain_waveform_buckets(|bucket| {
                last.insert(format!("{:?}", bucket.channel_id), (bucket.seq, bucket));
            });
            last
        };
        let key = |runtime: &AudioEngineRuntime, id: &str| {
            format!("{:?}", ChannelId(runtime.input_id(id).unwrap().0))
        };
        let before = last_seqs(&mut runtime);
        let old_key = key(&runtime, "in-2");
        commit(&mut runtime, &mut io, |c| {
            add_input(c, mic("in-10", "silent"))
        })
        .unwrap();
        io.run_blocks(10);
        let after = last_seqs(&mut runtime);
        let new_key = key(&runtime, "in-2");
        assert_ne!(old_key, new_key);
        let added = after[&key(&runtime, "in-10")];
        assert!(added.1.peak_l_linear < 1e-6);
        assert!(added.0 < before[&old_key].0, "the new input starts anew");
        assert!(after[&new_key].0 > before[&old_key].0);
        assert!(after[&new_key].1.peak_l_linear > 0.1);
        for (channel, (seq, _)) in &before {
            if *channel != old_key {
                assert!(after[channel].0 > *seq, "{channel}");
            }
        }
    }
}
