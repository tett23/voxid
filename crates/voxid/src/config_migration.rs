//! Load-time migration of per-asset file inputs (`loop_audio` / `one_shot_audio`) into
//! deck tracks and SE pads (docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md).
//!
//! The migration is pure and one-way. Every migrated input disappears from `inputs`, except
//! that one representative per deck is rewritten into the deck's own mixer input so that the
//! mixer settings and routes the user hears today survive.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::{
    AudioTrackConfig, ConfigProfile, DEFAULT_SE_QUEUE_CAPACITY, DuckingTarget, GraphNodeKind,
    InputDevice, InputSourceKind, LoopAudioRole, MixerSnapshot, RecordingTarget, SeButtonConfig,
    SeQueueConfig, VoxidConfig, merge_config_profile,
};
use crate::group_sync::{detect_group_sync_conflicts, sync_endpoint_groups_from_channel_groups};

/// Default `id` of the BGM deck input.
pub const BGM_DECK_INPUT_ID: &str = "bgm-deck";
/// Default `name` of the BGM deck input.
pub const BGM_DECK_INPUT_NAME: &str = "BGM Deck";
/// Default `id` of the foley loops input.
pub const FOLEY_LOOPS_INPUT_ID: &str = "foley-loops";
/// Default `name` of the foley loops input.
pub const FOLEY_LOOPS_INPUT_NAME: &str = "Foley Loops";

/// Counts of what [`migrate_file_audio_inputs`] moved or removed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrationReport {
    /// BGM deck tracks created.
    pub bgm_tracks: usize,
    /// Foley loop tracks created.
    pub foley_tracks: usize,
    /// SE pads created (pads that already existed are not counted).
    pub se_buttons: usize,
    /// Ids of the inputs that no longer exist. Representatives rewritten into a deck input
    /// are not listed.
    pub removed_inputs: Vec<String>,
    /// References dropped because they became redundant or self-referencing after re-pointing.
    pub dropped_duplicate_refs: usize,
}

impl MigrationReport {
    /// One-line summary for the GUI notification.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "Moved file inputs to decks: {} BGM tracks, {} foley loops, {} SE pads ({} inputs and {} duplicate references removed)",
            self.bgm_tracks,
            self.foley_tracks,
            self.se_buttons,
            self.removed_inputs.len(),
            self.dropped_duplicate_refs,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegacyKind {
    Bgm,
    Foley,
    OneShot,
}

fn legacy_kind(input: &InputDevice) -> Option<LegacyKind> {
    match input.source_kind {
        InputSourceKind::LoopAudio => Some(
            match input
                .audio_file
                .as_ref()
                .map(|f| f.role)
                .unwrap_or_default()
            {
                LoopAudioRole::Bgm => LegacyKind::Bgm,
                LoopAudioRole::Foley => LegacyKind::Foley,
            },
        ),
        InputSourceKind::OneShotAudio => Some(LegacyKind::OneShot),
        _ => None,
    }
}

/// Returns `true` when `inputs` still holds an input that [`migrate_file_audio_inputs`] would move.
#[must_use]
pub fn has_file_audio_inputs(inputs: &[InputDevice]) -> bool {
    inputs.iter().any(|d| legacy_kind(d).is_some())
}

fn legacy_path(input: &InputDevice) -> String {
    input
        .audio_file
        .as_ref()
        .map(|f| f.path.clone())
        .unwrap_or_default()
}

/// Where a reference to a migrated input points afterwards.
struct Destination {
    /// Id of the deck input, or `None` when the reference is dropped.
    new_id: Option<String>,
    /// Priority among sources of the same destination: the representative is `0`, the others
    /// follow in `inputs` order.
    rank: usize,
}

type Destinations = BTreeMap<String, Destination>;

/// Destination of `id`, or `None` when `id` is not a migrated input.
fn lookup<'a>(map: &'a Destinations, id: &str) -> Option<&'a Destination> {
    map.get(id)
}

/// Lowest rank per key among the re-pointed references.
fn best_ranks<K: Ord>(refs: impl Iterator<Item = (K, usize)>) -> BTreeMap<K, usize> {
    refs.fold(BTreeMap::new(), |mut best, (key, rank)| {
        best.entry(key)
            .and_modify(|r: &mut usize| *r = (*r).min(rank))
            .or_insert(rank);
        best
    })
}

/// Mixer input that a deck should occupy after the migration.
struct DeckPlan {
    kind: LegacyKind,
    source_kind: InputSourceKind,
    /// `Some((id, name))` when a representative must be rewritten into the deck input.
    create: Option<(String, String)>,
}

/// Returns `base`, or `base-2`, `base-3`, ... when it is taken.
pub(crate) fn unique_id(base: &str, taken: &BTreeSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    (2usize..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !taken.contains(id))
        .expect("unbounded id sequence")
}

fn plan_loop_deck(
    config: &VoxidConfig,
    kind: LegacyKind,
    source_kind: InputSourceKind,
    id: &str,
    name: &str,
    taken: &mut BTreeSet<String>,
) -> DeckPlan {
    let exists = config.inputs.iter().any(|d| d.source_kind == source_kind);
    let create = (!exists).then(|| {
        let id = unique_id(id, taken);
        taken.insert(id.clone());
        (id, name.to_string())
    });
    DeckPlan {
        kind,
        source_kind,
        create,
    }
}

/// Chooses the queue that receives the pads, following the same order as adding a pad in the GUI.
/// Returns the queue id and the plan for its mixer input; may append a `SeQueueConfig`.
fn plan_se_queue(config: &mut VoxidConfig, taken: &BTreeSet<String>) -> (String, DeckPlan) {
    let plan = |create| DeckPlan {
        kind: LegacyKind::OneShot,
        source_kind: InputSourceKind::SeQueue,
        create,
    };
    if let Some(queue) = config
        .se_queues
        .iter()
        .find(|q| config.is_se_queue_input_enabled(&q.id))
    {
        return (queue.id.clone(), plan(None));
    }
    let is_output = |id: &str| config.outputs.iter().any(|o| o.id == id);
    if let Some(queue) = config
        .se_queues
        .iter()
        .find(|q| !taken.contains(&q.id) && !is_output(&q.id))
    {
        return (
            queue.id.clone(),
            plan(Some((queue.id.clone(), queue.name.clone()))),
        );
    }
    let (id, name) = (config.se_queues.len() + 1..)
        .map(|n| (format!("se-queue-{n}"), format!("SE Queue {n}")))
        .find(|(id, _)| {
            !taken.contains(id) && !is_output(id) && !config.se_queues.iter().any(|q| q.id == *id)
        })
        .expect("unbounded id sequence");
    config.se_queues.push(SeQueueConfig {
        id: id.clone(),
        name: name.clone(),
        max_queue_len: DEFAULT_SE_QUEUE_CAPACITY,
    });
    (id.clone(), plan(Some((id, name))))
}

fn push_track(tracks: &mut Vec<AudioTrackConfig>, input: &InputDevice) {
    let taken: BTreeSet<String> = tracks.iter().map(|t| t.id.clone()).collect();
    tracks.push(AudioTrackConfig {
        playback_mode: Default::default(),
        id: unique_id(&input.id, &taken),
        name: input.name.clone(),
        path: legacy_path(input),
    });
}

/// Adds the pad for a one-shot input unless the queue already has a pad for the same file.
fn push_pad(buttons: &mut Vec<SeButtonConfig>, input: &InputDevice, queue_id: &str) -> bool {
    let path = legacy_path(input);
    if buttons
        .iter()
        .any(|b| b.queue_id == queue_id && b.asset_path == path)
    {
        return false;
    }
    let taken: BTreeSet<String> = buttons.iter().map(|b| b.id.clone()).collect();
    buttons.push(SeButtonConfig {
        id: unique_id(&format!("se-pad-{}", input.id), &taken),
        label: input.name.clone(),
        queue_id: queue_id.to_string(),
        asset_path: path,
        shortcut: None,
    });
    true
}

/// Rewrites the inputs of one deck and records where their references go.
fn rewrite_deck_inputs(
    inputs: &mut Vec<InputDevice>,
    plan: &DeckPlan,
    preferred_representative: Option<&str>,
    destinations: &mut Destinations,
    removed: &mut Vec<String>,
) {
    let sources: Vec<usize> = (0..inputs.len())
        .filter(|&i| legacy_kind(&inputs[i]) == Some(plan.kind))
        .collect();
    let representative = plan.create.as_ref().and_then(|_| {
        sources
            .iter()
            .copied()
            .find(|&i| Some(inputs[i].id.as_str()) == preferred_representative)
            .or_else(|| sources.first().copied())
    });
    let any_enabled = sources.iter().any(|&i| inputs[i].enabled);
    let new_id = plan.create.as_ref().map(|(id, _)| id.clone());
    for (order, &i) in sources.iter().enumerate() {
        let rank = if Some(i) == representative {
            0
        } else {
            order + 1
        };
        destinations.insert(
            inputs[i].id.clone(),
            Destination {
                new_id: new_id.clone(),
                rank,
            },
        );
        if Some(i) != representative {
            removed.push(inputs[i].id.clone());
        }
    }
    if let (Some(i), Some((id, name))) = (representative, plan.create.as_ref()) {
        let input = &mut inputs[i];
        input.id.clone_from(id);
        input.name.clone_from(name);
        input.source_kind = plan.source_kind;
        input.audio_file = None;
        input.enabled = any_enabled;
    }
    inputs.retain(|d| legacy_kind(d) != Some(plan.kind));
}

fn repoint_sends(config: &mut VoxidConfig, map: &Destinations) -> usize {
    let best = best_ranks(config.sends.iter().filter_map(|s| {
        let dest = lookup(map, &s.input_id)?;
        Some(((dest.new_id.clone()?, s.output_id.clone()), dest.rank))
    }));
    let mut duplicates = 0;
    config.sends.retain_mut(|send| {
        let Some(dest) = lookup(map, &send.input_id) else {
            return true;
        };
        let Some(new_id) = &dest.new_id else {
            return false;
        };
        let keep = best.get(&(new_id.clone(), send.output_id.clone())) == Some(&dest.rank);
        if keep {
            send.input_id.clone_from(new_id);
        } else {
            duplicates += 1;
        }
        keep
    });
    duplicates
}

/// Re-points group members. A mixer input follows a single DCA group and a graph node can sit in
/// a single node group, so when sources of one deck were in different groups only the membership
/// of the highest-priority source survives; that is the route heard before the migration.
fn repoint_groups(config: &mut VoxidConfig, map: &Destinations) -> usize {
    let input_groups = || config.groups.iter().filter(|g| !g.kind.is_output());
    let best = best_ranks(input_groups().flat_map(|g| &g.member_ids).filter_map(|m| {
        let dest = lookup(map, m)?;
        Some((dest.new_id.clone()?, dest.rank))
    }));
    let mut duplicates = 0;
    for group in config.groups.iter_mut().filter(|g| !g.kind.is_output()) {
        let members = std::mem::take(&mut group.member_ids);
        for member in members {
            let Some(dest) = lookup(map, &member) else {
                group.member_ids.push(member);
                continue;
            };
            let Some(new_id) = &dest.new_id else {
                continue;
            };
            if best.get(new_id) == Some(&dest.rank) && !group.member_ids.contains(new_id) {
                group.member_ids.push(new_id.clone());
            } else {
                duplicates += 1;
            }
        }
    }
    duplicates
}

fn repoint_ducking(config: &mut VoxidConfig, map: &Destinations) -> usize {
    // `Err(())` means the referenced input is gone without a replacement.
    let resolve = |id: &str| match lookup(map, id) {
        None => Ok(id.to_string()),
        Some(dest) => dest.new_id.clone().ok_or(()),
    };
    let mut self_references = 0;
    config.ducking.retain_mut(|rule| {
        let Ok(trigger) = resolve(&rule.trigger_source_id) else {
            return false;
        };
        let target = match &rule.target_id {
            DuckingTarget::Input(id) => match resolve(id) {
                Ok(id) => DuckingTarget::Input(id),
                Err(()) => return false,
            },
            other => other.clone(),
        };
        // Trigger and target merged into the same deck input: the rule has no meaning any more
        // and would be rejected by validation.
        let changed = trigger != rule.trigger_source_id || target != rule.target_id;
        if changed && target == DuckingTarget::Input(trigger.clone()) {
            self_references += 1;
            return false;
        }
        rule.trigger_source_id = trigger;
        rule.target_id = target;
        true
    });
    self_references
}

fn repoint_graph(config: &mut VoxidConfig, map: &Destinations) -> usize {
    let inputs = &config.inputs;
    let Some(graph) = config.graph.as_mut() else {
        return 0;
    };
    let dest_of = |device_id: &Option<String>| device_id.as_deref().and_then(|id| lookup(map, id));
    let best = best_ranks(
        graph
            .nodes
            .iter()
            .filter(|n| n.kind == GraphNodeKind::Input)
            .filter_map(|n| {
                let dest = dest_of(&n.device_id)?;
                Some((dest.new_id.clone()?, dest.rank))
            }),
    );
    let mut duplicates = 0;
    let mut removed_nodes: BTreeSet<String> = BTreeSet::new();
    graph.nodes.retain_mut(|node| {
        if node.kind != GraphNodeKind::Input {
            return true;
        }
        let Some(dest) = dest_of(&node.device_id) else {
            return true;
        };
        let keep = dest
            .new_id
            .as_ref()
            .is_some_and(|id| best.get(id) == Some(&dest.rank));
        if !keep {
            duplicates += usize::from(dest.new_id.is_some());
            removed_nodes.insert(node.id.clone());
            return false;
        }
        node.device_id.clone_from(&dest.new_id);
        // An endpoint node mirrors the name and ON/OFF state of its device (ADR 0109).
        if let Some(input) = inputs.iter().find(|d| Some(&d.id) == dest.new_id.as_ref()) {
            node.label = Some(input.name.clone());
            node.enabled = input.enabled;
        }
        true
    });
    graph.edges.retain(|e| {
        !removed_nodes.contains(&e.from.node_id) && !removed_nodes.contains(&e.to.node_id)
    });
    for group in &mut graph.node_groups {
        group.node_ids.retain(|id| !removed_nodes.contains(id));
    }
    duplicates
}

fn repoint_input_order(config: &mut VoxidConfig, map: &Destinations) -> usize {
    let best = best_ranks(config.input_order.iter().filter_map(|id| {
        let dest = lookup(map, id)?;
        Some((dest.new_id.clone()?, dest.rank))
    }));
    let mut duplicates = 0;
    config.input_order.retain_mut(|id| {
        let Some(dest) = lookup(map, id) else {
            return true;
        };
        let Some(new_id) = &dest.new_id else {
            return false;
        };
        let keep = best.get(new_id) == Some(&dest.rank);
        if keep {
            id.clone_from(new_id);
        } else {
            duplicates += 1;
        }
        keep
    });
    duplicates
}

fn repoint_recording_target(config: &mut VoxidConfig, map: &Destinations) {
    if let RecordingTarget::Input { id } = &config.recording.target
        && let Some(dest) = lookup(map, id)
    {
        config.recording.target = match &dest.new_id {
            Some(new_id) => RecordingTarget::Input { id: new_id.clone() },
            None => RecordingTarget::MonitorOutput,
        };
    }
}

/// Keeps `graph.node_groups` in step with `groups` when the re-pointing separated them.
/// Configurations that already had conflicts are left for the user to resolve (ADR 0196).
fn keep_groups_in_sync(config: &mut VoxidConfig, was_in_sync: bool) {
    if !was_in_sync || detect_group_sync_conflicts(config).is_empty() {
        return;
    }
    let mut synced = config.clone();
    if sync_endpoint_groups_from_channel_groups(&mut synced).is_ok()
        && detect_group_sync_conflicts(&synced).is_empty()
        && synced
            .graph
            .as_ref()
            .is_none_or(|g| g.validate_and_sort(&synced.inputs, &synced.outputs).is_ok())
    {
        *config = synced;
    }
}

fn migrate(mut config: VoxidConfig, is_snapshot: bool) -> (VoxidConfig, MigrationReport) {
    let legacy: Vec<(LegacyKind, InputDevice)> = config
        .inputs
        .iter()
        .filter_map(|d| legacy_kind(d).map(|k| (k, d.clone())))
        .collect();
    if legacy.is_empty() {
        return (config, MigrationReport::default());
    }
    let has = |kind| legacy.iter().any(|(k, _)| *k == kind);
    let was_in_sync = detect_group_sync_conflicts(&config).is_empty();
    let mut report = MigrationReport::default();

    // Ids that stay in use once the legacy inputs are gone.
    let mut taken: BTreeSet<String> = config
        .inputs
        .iter()
        .filter(|d| legacy_kind(d).is_none())
        .map(|d| d.id.clone())
        .collect();

    // `active_track_id` pointed at an input before, and may already point at an existing track.
    let active = config.bgm_deck.active_track_id.clone().filter(|id| {
        config.bgm_deck.tracks.iter().any(|t| t.id == *id)
            || legacy
                .iter()
                .any(|(k, d)| *k == LegacyKind::Bgm && d.id == *id)
    });
    config.bgm_deck.active_track_id.clone_from(&active);

    let mut plans = Vec::new();
    if has(LegacyKind::Bgm) {
        plans.push(plan_loop_deck(
            &config,
            LegacyKind::Bgm,
            InputSourceKind::BgmDeck,
            BGM_DECK_INPUT_ID,
            BGM_DECK_INPUT_NAME,
            &mut taken,
        ));
    }
    if has(LegacyKind::Foley) {
        plans.push(plan_loop_deck(
            &config,
            LegacyKind::Foley,
            InputSourceKind::FoleyLoops,
            FOLEY_LOOPS_INPUT_ID,
            FOLEY_LOOPS_INPUT_NAME,
            &mut taken,
        ));
    }
    let mut pad_queue = None;
    if has(LegacyKind::OneShot) {
        let plan = if is_snapshot {
            // Snapshots hold no pads or queues, so one-shot inputs simply go away.
            DeckPlan {
                kind: LegacyKind::OneShot,
                source_kind: InputSourceKind::SeQueue,
                create: None,
            }
        } else {
            let (queue_id, plan) = plan_se_queue(&mut config, &taken);
            pad_queue = Some(queue_id);
            plan
        };
        plans.push(plan);
    }

    if !is_snapshot {
        for (kind, input) in &legacy {
            match kind {
                LegacyKind::Bgm => {
                    push_track(&mut config.bgm_deck.tracks, input);
                    report.bgm_tracks += 1;
                }
                LegacyKind::Foley => {
                    push_track(&mut config.foley_loops.tracks, input);
                    report.foley_tracks += 1;
                }
                LegacyKind::OneShot => {
                    if let Some(queue_id) = &pad_queue
                        && push_pad(&mut config.se_buttons, input, queue_id)
                    {
                        report.se_buttons += 1;
                    }
                }
            }
        }
    }

    let mut destinations = Destinations::new();
    for plan in &plans {
        let preferred = (plan.kind == LegacyKind::Bgm)
            .then_some(active.as_deref())
            .flatten();
        rewrite_deck_inputs(
            &mut config.inputs,
            plan,
            preferred,
            &mut destinations,
            &mut report.removed_inputs,
        );
    }

    report.dropped_duplicate_refs = repoint_sends(&mut config, &destinations)
        + repoint_groups(&mut config, &destinations)
        + repoint_ducking(&mut config, &destinations)
        + repoint_graph(&mut config, &destinations)
        + repoint_input_order(&mut config, &destinations);
    repoint_recording_target(&mut config, &destinations);
    keep_groups_in_sync(&mut config, was_in_sync);
    (config, report)
}

/// Moves `loop_audio` and `one_shot_audio` inputs into deck tracks and SE pads (ADR 0223).
///
/// Returns `config` unchanged when it has no such input, so applying it twice is a no-op.
#[must_use]
pub fn migrate_file_audio_inputs(config: VoxidConfig) -> (VoxidConfig, MigrationReport) {
    migrate(config, false)
}

/// Applies [`migrate_file_audio_inputs`] to a configuration profile, which holds the same
/// collections as `config.toml` except `recording`.
#[must_use]
pub(crate) fn migrate_config_profile(profile: ConfigProfile) -> ConfigProfile {
    if !has_file_audio_inputs(&profile.inputs) {
        return profile;
    }
    let merged = merge_config_profile(&VoxidConfig::default(), &profile);
    let (migrated, _) = migrate(merged, false);
    ConfigProfile {
        audio: profile.audio,
        ..ConfigProfile::from_config(
            profile.id,
            profile.name,
            profile.description,
            false,
            &migrated,
        )
    }
}

/// Re-points or removes file inputs in a mixer snapshot. Snapshots have no decks or pads, so no
/// track or pad is created.
#[must_use]
pub(crate) fn migrate_snapshot(snapshot: MixerSnapshot) -> MixerSnapshot {
    let (migrated, _) = migrate(
        VoxidConfig {
            inputs: snapshot.inputs,
            outputs: snapshot.outputs,
            groups: snapshot.groups,
            sends: snapshot.sends,
            ..VoxidConfig::default()
        },
        true,
    );
    MixerSnapshot {
        inputs: migrated.inputs,
        outputs: migrated.outputs,
        groups: migrated.groups,
        sends: migrated.sends,
        ..snapshot
    }
}
