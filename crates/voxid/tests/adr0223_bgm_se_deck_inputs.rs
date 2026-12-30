//! Tests for root ADR 0223: BGM, foley, and SE assets play through deck inputs, and legacy
//! per-asset file inputs migrate without losing content.
#![cfg(all(feature = "fs", not(target_arch = "wasm32")))]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use voxid::config::{
    AudioFileSourceConfig, AudioGraphConfig, AudioTrackConfig, BgmTransitionMode, ChannelGroup,
    ConfigProfile, DuckingTarget, GraphNodeKind, GroupKind, InputDevice, InputSourceKind,
    LoopAudioRole, MigrationReport, MixerSend, MixerSnapshot, OutputDevice, RecordingTarget,
    SeButtonConfig, SeQueueConfig, SendTap, SidechainDuckingConfig, ValidationError, VoxidConfig,
    migrate_file_audio_inputs,
};
use voxid::edit::{self, TrackDeck};
use voxid::engine::{AudioEngineRuntime, EngineCommand, IpcRequest, IpcResponse, RuntimeMode};
use voxid::file_source::DecodedAudioClip;
use voxid::fs as vfs;
use voxid::group_sync::detect_group_sync_conflicts;
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const LEGACY_TOML: &str = include_str!("fixtures/adr0223_file_inputs.toml");

fn loop_input(id: &str, role: LoopAudioRole, enabled: bool) -> InputDevice {
    let mut dev = InputDevice::new(id, format!("Name {id}"));
    dev.enabled = enabled;
    dev.source_kind = InputSourceKind::LoopAudio;
    dev.audio_file = Some(AudioFileSourceConfig {
        path: format!("/a/{id}.wav"),
        auto_play: true,
        role,
    });
    dev
}

fn bgm(id: &str) -> InputDevice {
    loop_input(id, LoopAudioRole::Bgm, true)
}

fn one_shot(id: &str, path: &str) -> InputDevice {
    let mut dev = InputDevice::new(id, format!("Name {id}"));
    dev.source_kind = InputSourceKind::OneShotAudio;
    dev.audio_file = Some(AudioFileSourceConfig::new(path, false));
    dev
}

fn kind_input(id: &str, kind: InputSourceKind) -> InputDevice {
    let mut dev = InputDevice::new(id, id);
    dev.source_kind = kind;
    dev
}

fn se_queue(id: &str) -> SeQueueConfig {
    SeQueueConfig {
        id: id.to_string(),
        name: format!("Queue {id}"),
        max_queue_len: 8,
    }
}

fn send(input: &str, output: &str, level_db: f32) -> MixerSend {
    MixerSend {
        input_id: input.to_string(),
        output_id: output.to_string(),
        level_db,
        tap: SendTap::PostFader,
        enabled: true,
    }
}

fn group(id: &str, members: &[&str]) -> ChannelGroup {
    let mut g = ChannelGroup::new(id, format!("Group {id}"), GroupKind::Dca);
    g.member_ids = members.iter().map(ToString::to_string).collect();
    g
}

fn base(inputs: Vec<InputDevice>) -> VoxidConfig {
    VoxidConfig {
        inputs,
        outputs: vec![
            OutputDevice::new("out-1", "Out 1"),
            OutputDevice::new("out-2", "Out 2"),
        ],
        ..VoxidConfig::default()
    }
}

/// Serializes without normalization so that the TOML keeps the `inputs` order under test.
fn load(config: &VoxidConfig) -> (VoxidConfig, Option<MigrationReport>) {
    let text = toml::to_string(config).expect("serialize fixture");
    VoxidConfig::from_toml_str_with_report(&text).expect("load migrated config")
}

fn input<'a>(config: &'a VoxidConfig, id: &str) -> &'a InputDevice {
    config
        .inputs
        .iter()
        .find(|d| d.id == id)
        .unwrap_or_else(|| panic!("input `{id}` missing: {:?}", ids(&config.inputs)))
}

fn ids(inputs: &[InputDevice]) -> Vec<&str> {
    inputs.iter().map(|d| d.id.as_str()).collect()
}

fn is_file_input(input: &InputDevice) -> bool {
    matches!(
        input.source_kind,
        InputSourceKind::LoopAudio | InputSourceKind::OneShotAudio
    )
}

/// Asserts `I1`, `I3`, and `I9` for the migration of `before`.
fn assert_migration_invariants(before: &VoxidConfig) -> VoxidConfig {
    let (after, _) = migrate_file_audio_inputs(before.clone());
    assert!(!after.inputs.iter().any(is_file_input), "I1");
    assert!(after.inputs.len() <= before.inputs.len(), "I3 input count");
    assert_eq!(
        migrate_file_audio_inputs(after.clone()),
        (after.clone(), MigrationReport::default()),
        "I3 idempotence"
    );
    after
        .validate()
        .unwrap_or_else(|e| panic!("migrated config must validate: {e}\n{after:#?}"));

    let known: BTreeSet<&str> = ids(&after.inputs).into_iter().collect();
    assert!(after.sends.iter().all(|s| known.contains(&*s.input_id)));
    assert!(
        after
            .groups
            .iter()
            .filter(|g| !g.kind.is_output())
            .flat_map(|g| &g.member_ids)
            .all(|m| known.contains(m.as_str()))
    );
    assert!(after.input_order.iter().all(|i| known.contains(&**i)));
    for rule in &after.ducking {
        assert!(known.contains(&*rule.trigger_source_id));
        if let DuckingTarget::Input(id) = &rule.target_id {
            assert!(known.contains(&**id));
        }
    }
    if let Some(graph) = &after.graph {
        assert!(
            graph
                .nodes
                .iter()
                .filter(|n| n.kind == GraphNodeKind::Input)
                .filter_map(|n| n.device_id.as_deref())
                .all(|id| known.contains(id))
        );
    }
    if let RecordingTarget::Input { id } = &after.recording.target {
        assert!(known.contains(&**id));
    }
    if let Some(active) = &after.bgm_deck.active_track_id {
        assert!(after.bgm_deck.has_track(active));
    }

    let had = |kind| before.inputs.iter().any(|d| d.source_kind == kind);
    let any_enabled = |role| {
        before.inputs.iter().any(|d| {
            d.enabled
                && d.source_kind == InputSourceKind::LoopAudio
                && d.audio_file.as_ref().is_some_and(|f| f.role == role)
        })
    };
    for (kind, role) in [
        (InputSourceKind::BgmDeck, LoopAudioRole::Bgm),
        (InputSourceKind::FoleyLoops, LoopAudioRole::Foley),
    ] {
        if !had(kind)
            && let Some(deck) = after.inputs.iter().find(|d| d.source_kind == kind)
        {
            assert_eq!(deck.enabled, any_enabled(role), "I9 {kind:?}");
        }
    }
    after
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 16
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

fn random_config(rng: &mut Rng) -> VoxidConfig {
    let mut inputs = vec![
        InputDevice::new("mic", "Mic"),
        InputDevice::new("aux", "Aux"),
    ];
    for n in 0..rng.below(9) {
        let mut dev = match rng.below(3) {
            0 => loop_input(&format!("in-{n}"), LoopAudioRole::Bgm, true),
            1 => loop_input(&format!("in-{n}"), LoopAudioRole::Foley, true),
            _ => one_shot(&format!("in-{n}"), &format!("/a/shot-{}.wav", rng.below(3))),
        };
        dev.enabled = rng.chance(50);
        dev.gain_db = -(n as f32);
        let at = rng.below(inputs.len() + 1);
        inputs.insert(at, dev);
    }
    if rng.chance(20) {
        inputs.push(kind_input("deck", InputSourceKind::BgmDeck));
    }
    if rng.chance(20) {
        // An unrelated input already owns the default id.
        inputs.push(InputDevice::new("bgm-deck", "Not a deck"));
    }
    let mut cfg = base(Vec::new());
    for n in 1..=rng.below(3) {
        let id = format!("se-queue-{n}");
        cfg.se_queues.push(se_queue(&id));
        if rng.chance(50) {
            let mut dev = kind_input(&id, InputSourceKind::SeQueue);
            dev.enabled = rng.chance(70);
            inputs.push(dev);
        }
        if rng.chance(50) {
            cfg.se_buttons.push(SeButtonConfig {
                id: format!("se-pad-in-{n}"),
                label: "Pad".to_string(),
                queue_id: id,
                asset_path: format!("/a/shot-{}.wav", rng.below(3)),
                shortcut: None,
            });
        }
    }
    let input_ids: Vec<String> = inputs.iter().map(|d| d.id.clone()).collect();
    cfg.inputs = inputs;
    for id in &input_ids {
        for out in ["out-1", "out-2"] {
            if rng.chance(40) {
                cfg.sends.push(send(id, out, -(rng.below(20) as f32)));
            }
        }
        if rng.chance(70) {
            cfg.input_order.push(id.clone());
        }
    }
    if rng.chance(60) {
        cfg.graph = Some(AudioGraphConfig::from_legacy_sends(&cfg));
        if let Some(graph) = &mut cfg.graph {
            // Some inputs have no node.
            let dropped: Vec<String> = graph
                .nodes
                .iter()
                .filter(|n| n.kind == GraphNodeKind::Input && rng.chance(30))
                .map(|n| n.id.clone())
                .collect();
            graph.nodes.retain(|n| !dropped.contains(&n.id));
            graph
                .edges
                .retain(|e| !dropped.contains(&e.from.node_id) && !dropped.contains(&e.to.node_id));
        }
    }
    let mut groups = vec![group("grp-1", &[]), group("grp-2", &[])];
    for id in &input_ids {
        if rng.chance(60) {
            groups[rng.below(2)].member_ids.push(id.clone());
        }
    }
    cfg.groups = groups;
    voxid::group_sync::sync_endpoint_groups_from_channel_groups(&mut cfg).unwrap();
    for n in 0..rng.below(4) {
        let trigger = &input_ids[rng.below(input_ids.len())];
        let target = &input_ids[rng.below(input_ids.len())];
        if trigger != target {
            cfg.ducking.push(SidechainDuckingConfig::new(
                format!("duck-{n}"),
                trigger.clone(),
                DuckingTarget::Input(target.clone()),
            ));
        }
    }
    if rng.chance(50) {
        cfg.recording.target = RecordingTarget::Input {
            id: input_ids[rng.below(input_ids.len())].clone(),
        };
    }
    // Without file inputs the migration does not run; the loader alone clears stale track ids.
    if cfg.inputs.iter().any(is_file_input) && rng.chance(70) {
        cfg.bgm_deck.active_track_id = Some(input_ids[rng.below(input_ids.len())].clone());
    }
    cfg
}

#[test]
fn adr0223_i1_i3_migration_removes_file_audio_inputs_and_is_idempotent() {
    // No file input: nothing changes and nothing is reported.
    let plain = base(vec![InputDevice::new("mic", "Mic")]);
    assert_eq!(
        migrate_file_audio_inputs(plain.clone()),
        (plain.clone(), MigrationReport::default())
    );
    assert_eq!(load(&plain).1, None);

    // One BGM input that is also the active track.
    let mut cfg = base(vec![bgm("in-1")]);
    cfg.bgm_deck.active_track_id = Some("in-1".to_string());
    let (next, report) = load(&cfg);
    assert_eq!(ids(&next.inputs), ["bgm-deck"]);
    assert_eq!(input(&next, "bgm-deck").name, "BGM Deck");
    assert_eq!(next.bgm_deck.tracks.len(), 1);
    assert_eq!(next.bgm_deck.active_track_id.as_deref(), Some("in-1"));
    assert_eq!(report.unwrap().bgm_tracks, 1);

    // An active track that is not a BGM input is cleared, with or without file inputs.
    for active in [None, Some("gone"), Some("foley"), Some("mic")] {
        let mut cfg = base(vec![
            InputDevice::new("mic", "Mic"),
            loop_input("foley", LoopAudioRole::Foley, true),
            bgm("in-1"),
            bgm("in-2"),
        ]);
        cfg.inputs[2].gain_db = -7.0;
        cfg.bgm_deck.active_track_id = active.map(str::to_string);
        let next = assert_migration_invariants(&cfg);
        assert_eq!(next.bgm_deck.active_track_id, None);
        assert_eq!(input(&next, "bgm-deck").gain_db, -7.0, "first BGM input");
    }
    let mut dangling = plain;
    dangling.bgm_deck.active_track_id = Some("gone".to_string());
    let (next, report) = load(&dangling);
    next.validate()
        .expect("a stale id must not reject the file");
    assert_eq!((next.bgm_deck.active_track_id, report), (None, None));

    // Default id taken by another input.
    let next = assert_migration_invariants(&base(vec![
        InputDevice::new("bgm-deck", "Not a deck"),
        bgm("in-1"),
    ]));
    assert_eq!(ids(&next.inputs), ["bgm-deck", "bgm-deck-2"]);

    // Existing deck input: tracks move in, its settings stay, references are dropped.
    let mut deck = kind_input("deck", InputSourceKind::BgmDeck);
    deck.gain_db = -3.0;
    let mut cfg = base(vec![deck.clone(), bgm("in-1")]);
    cfg.sends = vec![send("deck", "out-1", -1.0), send("in-1", "out-2", 0.0)];
    let next = assert_migration_invariants(&cfg);
    assert_eq!(next.inputs, [deck]);
    assert_eq!(next.sends, [send("deck", "out-1", -1.0)]);
    assert_eq!(next.bgm_deck.tracks.len(), 1);

    // Trigger and target merged into one deck input: the rule cannot survive validation.
    let mut cfg = base(vec![bgm("in-1"), bgm("in-2")]);
    cfg.ducking = vec![SidechainDuckingConfig::new(
        "duck".to_string(),
        "in-1".to_string(),
        DuckingTarget::Input("in-2".to_string()),
    )];
    assert!(assert_migration_invariants(&cfg).ducking.is_empty());

    // Profiles and snapshots.
    let mut cfg = base(vec![
        InputDevice::new("mic", "Mic"),
        bgm("in-1"),
        one_shot("in-2", "/a/shot.wav"),
        loop_input("in-3", LoopAudioRole::Foley, false),
    ]);
    cfg.sends = vec![send("in-1", "out-1", -2.0), send("in-2", "out-1", -2.0)];
    let profile = ConfigProfile::from_config("p", "P", Some("d".to_string()), true, &cfg);
    let profile = ConfigProfile::from_toml_str(&toml::to_string(&profile).unwrap()).unwrap();
    profile.validate().unwrap();
    assert!(!profile.inputs.iter().any(is_file_input));
    assert_eq!(
        (&*profile.id, &*profile.name, profile.description.as_deref()),
        ("p", "P", Some("d"))
    );
    assert_eq!(profile.audio.as_ref(), Some(&cfg.audio));
    assert_eq!(profile.bgm_deck.tracks.len(), 1);
    assert_eq!(profile.foley_loops.tracks.len(), 1);
    assert_eq!(profile.se_buttons.len(), 1);

    let snapshot = MixerSnapshot {
        schema_version: 1,
        id: "s".to_string(),
        name: "S".to_string(),
        inputs: cfg.inputs.clone(),
        outputs: cfg.outputs.clone(),
        groups: cfg.groups.clone(),
        sends: cfg.sends.clone(),
    };
    let snapshot = MixerSnapshot::from_toml_str(&toml::to_string(&snapshot).unwrap()).unwrap();
    snapshot.validate().unwrap();
    assert_eq!(ids(&snapshot.inputs), ["mic", "bgm-deck", "foley-loops"]);
    assert_eq!(snapshot.sends, [send("bgm-deck", "out-1", -2.0)]);

    // Random mixers with 0..=8 file inputs.
    let mut rng = Rng(0x0223_DECC_1234_5678);
    for case in 0..400 {
        let cfg = random_config(&mut rng);
        if let Err(e) = cfg.validate() {
            assert!(
                matches!(
                    e,
                    ValidationError::LegacyFileAudioInput { .. }
                        | ValidationError::DanglingActiveBgmTrack { .. }
                ),
                "case {case}: the generator must build otherwise valid mixers: {e}"
            );
        }
        let next = assert_migration_invariants(&cfg);
        assert!(
            !detect_group_sync_conflicts(&cfg).is_empty()
                || detect_group_sync_conflicts(&next).is_empty(),
            "case {case}: migration must not create group sync conflicts"
        );
        let (loaded, _) = load(&cfg);
        assert_eq!(loaded, next, "case {case}");
        let saved = loaded.to_toml_string().unwrap();
        assert_eq!(
            VoxidConfig::from_toml_str(&saved).unwrap(),
            loaded.normalized(),
            "case {case}: save and reload"
        );
    }
}

#[test]
fn adr0223_i2_migration_moves_each_asset_path_once() {
    let paths = |tracks: &[AudioTrackConfig]| {
        let mut paths: Vec<String> = tracks.iter().map(|t| t.path.clone()).collect();
        paths.sort();
        paths
    };
    let legacy_paths = |cfg: &VoxidConfig, role: LoopAudioRole| {
        let mut paths: Vec<String> = cfg
            .inputs
            .iter()
            .filter(|d| d.source_kind == InputSourceKind::LoopAudio)
            .filter_map(|d| d.audio_file.as_ref())
            .filter(|f| f.role == role)
            .map(|f| f.path.clone())
            .collect();
        paths.sort();
        paths
    };
    let mut rng = Rng(0x0223_0002_1234_5678);
    for _ in 0..1_000 {
        let cfg = random_config(&mut rng);
        let (next, report) = migrate_file_audio_inputs(cfg.clone());
        assert_eq!(
            paths(&next.bgm_deck.tracks),
            legacy_paths(&cfg, LoopAudioRole::Bgm)
        );
        assert_eq!(
            paths(&next.foley_loops.tracks),
            legacy_paths(&cfg, LoopAudioRole::Foley)
        );
        let (old, added) = next.se_buttons.split_at(cfg.se_buttons.len());
        assert_eq!(old, cfg.se_buttons, "existing pads stay as they are");
        assert_eq!(added.len(), report.se_buttons);
        let mut seen: BTreeSet<(&str, &str)> =
            old.iter().map(|b| (&*b.queue_id, &*b.asset_path)).collect();
        let distinct_old = seen.len();
        seen.extend(added.iter().map(|b| (&*b.queue_id, &*b.asset_path)));
        assert_eq!(seen.len(), distinct_old + added.len(), "no repeated pads");
        let shots: BTreeSet<String> = cfg
            .inputs
            .iter()
            .filter(|d| d.source_kind == InputSourceKind::OneShotAudio)
            .map(|d| d.audio_file.as_ref().unwrap().path.clone())
            .collect();
        for path in shots {
            assert!(
                next.se_buttons
                    .iter()
                    .any(|b| b.asset_path == path && next.is_se_queue_input_enabled(&b.queue_id))
                    || !cfg
                        .inputs
                        .iter()
                        .any(|d| d.enabled && d.source_kind == InputSourceKind::OneShotAudio),
                "one-shot file must have a playable pad: {path}"
            );
        }
    }

    // No queue at all: a queue is configured and the one-shot input becomes its mixer input.
    let next = assert_migration_invariants(&base(vec![one_shot("in-1", "/a/x.wav")]));
    assert_eq!(ids(&next.inputs), ["se-queue-1"]);
    assert_eq!(input(&next, "se-queue-1").name, "SE Queue 1");
    assert_eq!(next.se_queues.len(), 1);
    assert_eq!(next.se_buttons[0].id, "se-pad-in-1");
    assert_eq!(next.se_buttons[0].queue_id, "se-queue-1");

    // A queue without an input is reused.
    let mut cfg = base(vec![one_shot("in-1", "/a/x.wav")]);
    cfg.se_queues = vec![se_queue("q")];
    let next = assert_migration_invariants(&cfg);
    assert_eq!(ids(&next.inputs), ["q"]);
    assert_eq!(next.se_queues, cfg.se_queues);

    // Same file twice, and the first enabled queue wins.
    let mut cfg = base(vec![
        kind_input("q2", InputSourceKind::SeQueue),
        kind_input("q1", InputSourceKind::SeQueue),
        one_shot("in-1", "/a/x.wav"),
        one_shot("in-2", "/a/x.wav"),
    ]);
    cfg.se_queues = vec![se_queue("q1"), se_queue("q2")];
    cfg.sends = vec![send("in-1", "out-1", 0.0)];
    let next = assert_migration_invariants(&cfg);
    assert_eq!(next.se_buttons.len(), 1);
    assert_eq!(next.se_buttons[0].queue_id, "q1");
    assert!(next.sends.is_empty());

    // The pad already exists.
    cfg.se_buttons = vec![SeButtonConfig {
        id: "pad".to_string(),
        label: "Pad".to_string(),
        queue_id: "q1".to_string(),
        asset_path: "/a/x.wav".to_string(),
        shortcut: Some("1".to_string()),
    }];
    assert_eq!(assert_migration_invariants(&cfg).se_buttons, cfg.se_buttons);
}

#[test]
fn adr0223_i3_representative_routes_follow_active_track() {
    let mut cfg = base(vec![bgm("in-1"), bgm("in-2"), bgm("in-3")]);
    cfg.inputs[1].gain_db = -5.0;
    cfg.bgm_deck.active_track_id = Some("in-2".to_string());
    cfg.sends = vec![
        send("in-1", "out-1", -1.0),
        send("in-2", "out-1", -2.0),
        send("in-3", "out-1", -3.0),
    ];
    cfg.input_order = ["in-1", "in-2", "in-3"].map(str::to_string).to_vec();
    let next = assert_migration_invariants(&cfg);
    assert_eq!(next.sends, [send("bgm-deck", "out-1", -2.0)]);
    assert_eq!(next.input_order, ["bgm-deck"]);
    assert_eq!(input(&next, "bgm-deck").gain_db, -5.0);
    let (_, report) = migrate_file_audio_inputs(cfg);
    assert_eq!(report.removed_inputs, ["in-1", "in-3"]);
    assert_eq!(report.dropped_duplicate_refs, 4);

    // Routes that only the other input had are attached to the deck.
    let mut cfg = base(vec![bgm("in-1"), bgm("in-2")]);
    cfg.sends = vec![send("in-1", "out-1", -1.0), send("in-2", "out-2", -2.0)];
    cfg.groups = vec![group("grp-1", &["in-2"])];
    cfg.recording.target = RecordingTarget::Input {
        id: "in-2".to_string(),
    };
    let next = assert_migration_invariants(&cfg);
    assert_eq!(
        next.sends,
        [
            send("bgm-deck", "out-1", -1.0),
            send("bgm-deck", "out-2", -2.0)
        ]
    );
    assert_eq!(next.groups[0].member_ids, ["bgm-deck"]);
    assert_eq!(
        next.recording.target,
        RecordingTarget::Input {
            id: "bgm-deck".to_string()
        }
    );

    // Different groups: the engine follows one group per input, so the active track's group wins
    // regardless of the group order.
    let mut cfg = base(vec![bgm("in-1"), bgm("in-2")]);
    cfg.bgm_deck.active_track_id = Some("in-2".to_string());
    cfg.groups = vec![group("grp-1", &["in-1"]), group("grp-2", &["in-2"])];
    let next = assert_migration_invariants(&cfg);
    assert!(next.groups[0].member_ids.is_empty());
    assert_eq!(next.groups[1].member_ids, ["bgm-deck"]);
}

#[test]
fn adr0223_i9_migrated_deck_input_enabled_if_any_source_enabled() {
    for (first, second) in [(false, false), (false, true), (true, false), (true, true)] {
        for role in [LoopAudioRole::Bgm, LoopAudioRole::Foley] {
            let next = assert_migration_invariants(&base(vec![
                loop_input("in-1", role, first),
                loop_input("in-2", role, second),
            ]));
            assert_eq!(next.inputs.len(), 1);
            assert_eq!(next.inputs[0].enabled, first || second, "{role:?}");
        }
        let mut cfg = base(vec![
            one_shot("in-1", "/a/1.wav"),
            one_shot("in-2", "/a/2.wav"),
        ]);
        cfg.inputs[0].enabled = first;
        cfg.inputs[1].enabled = second;
        let next = assert_migration_invariants(&cfg);
        assert_eq!(input(&next, "se-queue-1").enabled, first || second);
    }
}

#[test]
fn adr0223_i4_validate_rejects_duplicate_deck_inputs() {
    for kind in [InputSourceKind::BgmDeck, InputSourceKind::FoleyLoops] {
        let cfg = base(vec![kind_input("a", kind), kind_input("b", kind)]);
        assert_eq!(
            cfg.validate(),
            Err(ValidationError::DuplicateDeckInput { source_kind: kind })
        );
    }
    let cfg = base(vec![bgm("in-1")]);
    assert_eq!(
        cfg.validate(),
        Err(ValidationError::LegacyFileAudioInput {
            id: "in-1".to_string()
        })
    );
    let track = |id: &str, path: &str| AudioTrackConfig {
        playback_mode: Default::default(),
        id: id.to_string(),
        name: "T".to_string(),
        path: path.to_string(),
    };
    let mut cfg = base(Vec::new());
    cfg.bgm_deck.tracks = vec![track("a", "/a.wav"), track("a", "/b.wav")];
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::DuplicateId { .. })
    ));
    cfg.bgm_deck.tracks = vec![track("a", " ")];
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::EmptyTrackPath { .. })
    ));
    cfg.bgm_deck.tracks = vec![track("a", "/a.wav")];
    cfg.bgm_deck.active_track_id = Some("b".to_string());
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::DanglingActiveBgmTrack { .. })
    ));
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("voxid-adr0223-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0223_a1_a4_real_world_config_survives_load_save_reload_with_backup() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("config.toml");
    std::fs::write(&path, LEGACY_TOML).unwrap();
    let backup = dir.join("config.toml.pre-adr0223.bak");

    let (cfg, report) = vfs::load_config_with_report(&path).unwrap().unwrap();
    let report = report.expect("the file has file inputs");
    assert_eq!(
        (report.bgm_tracks, report.foley_tracks, report.se_buttons),
        (3, 0, 3)
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        LEGACY_TOML,
        "loading must not touch the file"
    );
    assert!(!backup.exists());

    // A1: device inputs, both SE queues, and one deck input.
    let mut listed = ids(&cfg.inputs);
    listed.sort_unstable();
    assert_eq!(
        listed,
        [
            "bgm-deck",
            "in-3",
            "in-4",
            "in-7",
            "se-queue-1",
            "se-queue-2"
        ]
    );
    assert_eq!(
        cfg.effective_input_order(),
        [
            "in-3",
            "bgm-deck",
            "in-4",
            "in-7",
            "se-queue-1",
            "se-queue-2"
        ]
    );
    let tracks: Vec<(&str, &str, &str)> = cfg
        .bgm_deck
        .tracks
        .iter()
        .map(|t| (&*t.id, &*t.name, &*t.path))
        .collect();
    assert_eq!(
        tracks,
        [
            ("in-5", "BGM Loop", "assets/bgm_loop.wav"),
            ("in-10", "Song A (mp3)", "/music/song-a.mp3"),
            ("in-11", "Song B (mp3)", "/music/song-b.mp3"),
        ]
    );
    assert_eq!(cfg.bgm_deck.active_track_id.as_deref(), Some("in-11"));
    let deck = input(&cfg, "bgm-deck");
    assert!(deck.enabled);
    assert_eq!(deck.gain_db, -6.0);

    let pads: Vec<(&str, &str, &str, &str)> = cfg
        .se_buttons
        .iter()
        .map(|b| (&*b.id, &*b.label, &*b.queue_id, &*b.asset_path))
        .collect();
    assert_eq!(
        pads,
        [
            ("song-b", "Song B", "se-queue-2", "/music/song-b.mp3"),
            (
                "se-pad-in-6",
                "SFX One-Shot",
                "se-queue-1",
                "assets/sfx.wav"
            ),
            (
                "se-pad-in-8",
                "voxid-rec-20260101-000000",
                "se-queue-1",
                "recordings/voxid-rec-20260101-000000.wav"
            ),
            (
                "se-pad-in-9",
                "Song B (mp3)",
                "se-queue-1",
                "/music/song-b.mp3"
            ),
        ]
    );
    let grp = cfg.groups.iter().find(|g| g.id == "grp-2").unwrap();
    assert_eq!(grp.member_ids, ["bgm-deck", "se-queue-1", "se-queue-2"]);
    let deck_sends: Vec<(&str, f32)> = cfg
        .sends
        .iter()
        .filter(|s| s.input_id == "bgm-deck")
        .map(|s| (&*s.output_id, s.level_db))
        .collect();
    assert_eq!(deck_sends, [("out-2", -3.0), ("out-3", -1.0)]);
    let graph = cfg.graph.as_ref().unwrap();
    let node = graph.nodes.iter().find(|n| n.id == "in-in-5").unwrap();
    assert_eq!(node.device_id.as_deref(), Some("bgm-deck"));
    assert!(node.enabled, "the node mirrors its input");
    assert!(!graph.nodes.iter().any(|n| n.id == "in-in-6"));
    assert!(detect_group_sync_conflicts(&cfg).is_empty());

    // Everything the migration does not own is unchanged.
    let raw: VoxidConfig = toml::from_str(LEGACY_TOML).unwrap();
    for id in ["in-3", "in-4", "in-7", "se-queue-1", "se-queue-2"] {
        assert_eq!(input(&cfg, id), input(&raw, id));
    }
    assert_eq!(cfg.outputs, raw.outputs);
    assert_eq!(cfg.ducking, raw.ducking);
    assert_eq!(cfg.se_queues, raw.se_queues);
    assert_eq!(cfg.recording, raw.recording);
    assert_eq!(cfg.assets, raw.assets);
    assert_eq!(cfg.ui_layout, raw.ui_layout);
    assert_eq!(cfg.window_bounds, raw.window_bounds);
    let raw_graph = raw.graph.as_ref().unwrap();
    assert_eq!(graph.edges, raw_graph.edges);
    for raw_node in raw_graph
        .nodes
        .iter()
        .filter(|n| !["in-in-5", "in-in-6", "in-in-8"].contains(&n.id.as_str()))
    {
        assert!(graph.nodes.contains(raw_node), "{}", raw_node.id);
    }

    // First save keeps the original text; later saves leave the backup alone.
    vfs::save_config(&path, &cfg).unwrap();
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), LEGACY_TOML);
    let (reloaded, report) = vfs::load_config_with_report(&path).unwrap().unwrap();
    assert_eq!(report, None, "nothing is left to migrate or to announce");
    assert_eq!(reloaded, cfg.normalized());
    let first = std::fs::read_to_string(&path).unwrap();
    vfs::save_config(&path, &reloaded).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), LEGACY_TOML);

    // An existing backup is never replaced, even if an old file comes back.
    std::fs::write(&path, LEGACY_TOML.replace("Song A", "Song C")).unwrap();
    vfs::save_config(&path, &cfg).unwrap();
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), LEGACY_TOML);
    let _ = std::fs::remove_dir_all(&dir);

    // A file with nothing to migrate gets no backup.
    let dir = temp_dir("no-backup");
    let path = dir.join("config.toml");
    vfs::save_config(&path, &cfg).unwrap();
    vfs::save_config(&path, &cfg).unwrap();
    assert!(!dir.join("config.toml.pre-adr0223.bak").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0223_a4_failed_backup_leaves_the_original_file() {
    let dir = temp_dir("backup-fails");
    let path = dir.join("config.toml");
    std::fs::write(&path, LEGACY_TOML).unwrap();
    let cfg = vfs::load_config(&path).unwrap().unwrap();
    // Occupy the temporary file name of the backup with a directory.
    let tmp = dir.join(format!(
        ".config.toml.pre-adr0223.bak.tmp-{}",
        std::process::id()
    ));
    std::fs::create_dir(&tmp).unwrap();
    assert!(vfs::save_config(&path, &cfg).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), LEGACY_TOML);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adr0223_i5_track_edits_add_at_most_one_input_per_deck() {
    let mut cfg = base(vec![InputDevice::new("mic", "Mic")]);
    for deck in [TrackDeck::Bgm, TrackDeck::Foley] {
        let before = cfg.inputs.len();
        for n in 0..3 {
            let (next, id) = edit::add_track(&cfg, deck, "T", &format!("/{n}.wav")).unwrap();
            assert!(deck.tracks(&next).iter().any(|t| t.id == id));
            cfg = next;
            assert_eq!(cfg.inputs.len(), before + 1);
        }
        assert_eq!(deck.tracks(&cfg).len(), 3);
    }
    cfg.bgm_deck.active_track_id = Some("bgm-2".to_string());
    let (moved, id) = edit::move_track(&cfg, TrackDeck::Bgm, "bgm-2").unwrap();
    assert_eq!(moved.bgm_deck.active_track_id, None);
    assert_eq!((moved.bgm_deck.tracks.len(), id.as_str()), (2, "bgm-2"));
    assert_eq!(moved.inputs, cfg.inputs);
    let removed = edit::remove_track(&cfg, TrackDeck::Bgm, "bgm-2").unwrap();
    assert_eq!(removed.bgm_deck.active_track_id, None);
    assert_eq!(removed.inputs, cfg.inputs, "the deck input stays");
    assert!(edit::remove_track(&cfg, TrackDeck::Bgm, "nope").is_err());

    // Moving out of a mixer without the other deck's input adds it.
    let (cfg, id) = edit::add_track(&base(Vec::new()), TrackDeck::Bgm, "T", "/t.wav").unwrap();
    let (cfg, _) = edit::move_track(&cfg, TrackDeck::Bgm, &id).unwrap();
    assert_eq!(ids(&cfg.inputs), ["bgm-deck", "foley-loops"]);
}

const BLOCK: usize = 256;

fn clip(value: f32) -> DecodedAudioClip {
    DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[value, value]; 48_000]),
    }
}

/// Mic, BGM Deck, Foley Loops, and one SE queue, all routed to `out-1`.
fn deck_config(bgm_tracks: usize, foley_tracks: usize, with_graph: bool) -> VoxidConfig {
    let mut cfg = base(vec![
        InputDevice::new("mic", "Mic"),
        kind_input("se-queue-1", InputSourceKind::SeQueue),
    ]);
    cfg.se_queues = vec![se_queue("se-queue-1")];
    for (deck, count) in [
        (TrackDeck::Bgm, bgm_tracks),
        (TrackDeck::Foley, foley_tracks),
    ] {
        cfg = edit::ensure_deck_input(&cfg, deck).unwrap();
        for n in 0..count {
            cfg = edit::add_track(&cfg, deck, "T", &format!("/missing/{n}.wav"))
                .unwrap()
                .0;
        }
    }
    cfg.sends = cfg
        .inputs
        .iter()
        .map(|d| send(&d.id, "out-1", 0.0))
        .collect();
    if with_graph {
        cfg.graph = Some(AudioGraphConfig::from_legacy_sends(&cfg));
    }
    cfg.normalized()
}

fn process(rt: &mut AudioEngineRuntime) -> Vec<StereoFrame> {
    let mut out = [vec![[0.0; 2]; BLOCK], vec![[0.0; 2]; BLOCK]];
    let mut monitor = vec![[0.0; 2]; BLOCK];
    let [a, b] = &mut out;
    rt.process_block(&[], &mut [a, b], &mut monitor, BLOCK);
    let [a, _] = out;
    a
}

/// Ids of the inputs that carried any signal in the latest block of a graph-based runtime.
fn sounding_inputs(rt: &mut AudioEngineRuntime) -> Vec<String> {
    let inputs = rt.config().inputs.clone();
    let graph = rt.take_graph().unwrap();
    let sounding = inputs
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            graph
                .compiled_input_block(*i, BLOCK)
                .unwrap()
                .iter()
                .any(|f| *f != [0.0, 0.0])
        })
        .map(|(_, d)| d.id.clone())
        .collect();
    rt.restore_graph(graph);
    sounding
}

#[test]
fn adr0223_i6_a3_bgm_mix_goes_to_bgm_deck_input_only() {
    let cfg = deck_config(2, 0, true);
    let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    for (track_idx, value) in [(0, 0.2), (1, 0.6)] {
        let clip = clip(value);
        rt.send_command(EngineCommand::BgmLoadClip { track_idx, clip })
            .unwrap();
    }
    process(&mut rt);
    assert!(sounding_inputs(&mut rt).is_empty());

    rt.bgm_play(Some("bgm-1"), Some(BgmTransitionMode::Instant), None)
        .unwrap();
    for _ in 0..8 {
        process(&mut rt);
        assert_eq!(sounding_inputs(&mut rt), ["bgm-deck"]);
    }
    rt.bgm_switch("bgm-2", Some(BgmTransitionMode::Fade), Some(0.1))
        .unwrap();
    // 0.1 s is 4800 frames: before, during, and after the fade.
    for _ in 0..30 {
        process(&mut rt);
        assert_eq!(sounding_inputs(&mut rt), ["bgm-deck"]);
    }
    let out = process(&mut rt);
    assert!((out[BLOCK - 1][0] - 0.6).abs() < 0.01, "{:?}", out[0]);

    // Adding a track rebuilds the graph without interrupting playback (ADR 0209 I1).
    let (next, _) = edit::add_track(rt.config(), TrackDeck::Bgm, "New", "/new.wav").unwrap();
    rt.reload_config(next).unwrap();
    for _ in 0..8 {
        process(&mut rt);
    }
    assert_eq!(sounding_inputs(&mut rt), ["bgm-deck"]);
    // Removing the playing track stops it.
    let next = edit::remove_track(rt.config(), TrackDeck::Bgm, "bgm-2").unwrap();
    rt.reload_config(next).unwrap();
    process(&mut rt);
    assert!(sounding_inputs(&mut rt).is_empty());
}

#[test]
fn adr0223_i7_foley_loops_sum_without_allocation() {
    const MAX: usize = 48;
    for with_graph in [false, true] {
        for count in [0, 1, MAX] {
            let cfg = deck_config(0, count, with_graph);
            let ids: Vec<String> = cfg
                .foley_loops
                .tracks
                .iter()
                .map(|t| t.id.clone())
                .collect();
            let mut rt =
                AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
            for (track_idx, id) in ids.iter().enumerate() {
                let mut frames = vec![[0.01, 0.01]; 48_000];
                frames[7] = [f32::NAN, f32::INFINITY];
                frames[8] = [f32::MAX, f32::MAX];
                rt.send_command(EngineCommand::FoleyLoadClip {
                    track_idx,
                    clip: DecodedAudioClip {
                        sample_rate_hz: 48_000,
                        frames: Arc::from(frames),
                    },
                })
                .unwrap();
                rt.foley_play(id, true).unwrap();
            }
            let mut out = [vec![[0.0; 2]; BLOCK], vec![[0.0; 2]; BLOCK]];
            let mut monitor = vec![[0.0; 2]; BLOCK];
            reset_thread_counters();
            for _ in 0..16 {
                let [a, b] = &mut out;
                let mut slices: [&mut [StereoFrame]; 2] = [a, b];
                set_thread_counting(true);
                rt.process_block(&[], &mut slices, &mut monitor, BLOCK);
                set_thread_counting(false);
                assert!(
                    out.iter()
                        .flatten()
                        .chain(&monitor)
                        .all(|f| f[0].is_finite() && f[1].is_finite())
                );
            }
            assert_eq!((thread_alloc_count(), thread_dealloc_count()), (0, 0));
            let expected = 0.01 * count as f32;
            assert!(
                (out[0][BLOCK - 1][0] - expected).abs() < 1e-3,
                "graph={with_graph} count={count}: {} vs {expected}",
                out[0][BLOCK - 1][0]
            );
            if with_graph {
                let sounding = sounding_inputs(&mut rt);
                assert_eq!(sounding, vec!["foley-loops"; usize::from(count > 0)]);
            }
            if count > 0 {
                // Tracks stop independently.
                rt.foley_play(&ids[0], false).unwrap();
                let out = process(&mut rt);
                let expected = 0.01 * (count - 1) as f32;
                assert!((out[BLOCK - 1][0] - expected).abs() < 1e-3);
            }
        }
    }
}

#[test]
fn adr0223_i8_bgm_commands_rejected_without_bgm_deck_input() {
    let mut disabled = deck_config(2, 1, false);
    for d in &mut disabled.inputs {
        d.enabled = false;
    }
    let mut missing = disabled.clone();
    missing.sends.clear();
    missing.inputs.retain(|d| {
        !matches!(
            d.source_kind,
            InputSourceKind::BgmDeck | InputSourceKind::FoleyLoops
        )
    });
    for cfg in [disabled, missing] {
        let mut rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
        rt.send_command(EngineCommand::BgmLoadClip {
            track_idx: 0,
            clip: clip(0.5),
        })
        .unwrap();
        assert!(rt.bgm_play(Some("bgm-1"), None, None).is_err());
        assert!(rt.bgm_play(None, None, None).is_err());
        assert!(rt.bgm_switch("bgm-1", None, None).is_err());
        assert!(rt.bgm_stop(None, None).is_err());
        assert!(rt.foley_play("foley-1", true).is_err());
        assert!(
            rt.send_client_command(EngineCommand::BgmPlay {
                track_idx: Some(0),
                mode: BgmTransitionMode::Instant,
                fade_seconds: 1.0,
            })
            .is_err()
        );
        for req in [
            IpcRequest::BgmPlay {
                track_id: Some("bgm-1".to_string()),
                mode: None,
                fade_seconds: None,
            },
            IpcRequest::BgmSwitch {
                track_id: "bgm-1".to_string(),
                mode: None,
                fade_seconds: None,
            },
            IpcRequest::FoleyPlay {
                track_id: "foley-1".to_string(),
                playing: true,
            },
        ] {
            assert!(matches!(
                rt.handle_bgm_se_ipc_request(&req),
                Some(IpcResponse::Error { .. })
            ));
        }
        process(&mut rt);
        let graph = rt.take_graph().unwrap();
        assert!(
            !graph.bgm_deck().is_playing(),
            "no command reached the engine"
        );
    }
}
