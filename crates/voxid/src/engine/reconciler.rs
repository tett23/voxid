//! Pure declarative state reconciler between committed and desired [`VoxidConfig`]
//! trees (docs/adr/0158-declarative-state-reconciler-architecture.md).

use std::collections::{BTreeMap, BTreeSet};

use crate::config::{
    AudioTrackConfig, BinauralMode, DuckingTarget, GraphNodeKind, InputSoloMode,
    SendTap as ConfigSendTap, VoiceConversionLatencyMode, VoiceIsolationPreset, VoiceTuningMode,
    VoxidConfig,
};
use crate::mixer::{BusId, GroupId, InputId, SendTap, SoloMode};

use super::compiled_graph::{
    CompiledDuckingRule, CompiledDuckingTarget, GraphNodeParamKey, MAX_DUCKING_RULES,
    ParametricEqSnapshot,
};
use super::{EngineCommand, EngineError};

mod input_topology;

pub use input_topology::InputTopologyPlan;

/// Outcome of diffing `committed` and `desired` [`VoxidConfig`] trees.
#[derive(Debug, Clone, PartialEq)]
pub enum ReconcilePlan {
    /// No audio-relevant difference; only persistence or UI layout changed.
    NoOp,
    /// Parameter or toggle changes that can be applied with clickless live commands.
    LiveCommands {
        commands: Vec<EngineCommand>,
        output_driver_toggles: Vec<(usize, bool)>,
        input_driver_toggles: Vec<(usize, bool)>,
    },
    /// Topology, device list, or audio format changes requiring graph swap or stream rebuild.
    Structural {
        requires_stream_rebuild: bool,
        output_driver_toggles: Vec<(usize, bool)>,
        input_driver_toggles: Vec<(usize, bool)>,
    },
    /// Inputs with a device are added, removed, or selected anew, which leaves the other streams
    /// running unless the driver needs a restart for it (root ADR 0279).
    InputTopology(Box<InputTopologyPlan>),
}

impl ReconcilePlan {
    /// Whether the daemon opens or closes audio devices for the plan before it answers
    /// (docs/adr/0278-apply-device-changes-off-ui-thread.md).
    #[must_use]
    pub const fn opens_or_closes_devices(&self) -> bool {
        match self {
            Self::NoOp => false,
            Self::LiveCommands {
                commands: _,
                output_driver_toggles,
                input_driver_toggles,
            } => !output_driver_toggles.is_empty() || !input_driver_toggles.is_empty(),
            Self::Structural {
                requires_stream_rebuild,
                output_driver_toggles,
                input_driver_toggles,
            } => {
                *requires_stream_rebuild
                    || !output_driver_toggles.is_empty()
                    || !input_driver_toggles.is_empty()
            }
            Self::InputTopology(_) => true,
        }
    }

    /// Whether the audio graph gets new nodes, inputs, or outputs, and not only values.
    #[must_use]
    pub const fn swaps_graph(&self) -> bool {
        matches!(self, Self::Structural { .. } | Self::InputTopology(_))
    }
}

/// Pure diff engine between committed and desired [`VoxidConfig`].
pub struct EngineReconciler;

impl EngineReconciler {
    /// Returns `desired` with the same ON/OFF state for each device and its graph nodes, taken from
    /// the one that differs from `committed`.
    pub fn sync_endpoints(
        committed: &VoxidConfig,
        desired: &VoxidConfig,
    ) -> Result<VoxidConfig, EngineError> {
        let mut desired = desired.normalized();
        normalize_endpoint_enabled(&committed.normalized(), &mut desired)?;
        Ok(desired)
    }

    /// Computes the minimal [`ReconcilePlan`] to transition from `committed` to `desired`.
    pub fn diff(
        committed: &VoxidConfig,
        desired: &VoxidConfig,
    ) -> Result<ReconcilePlan, EngineError> {
        Self::diff_with_crossfade(committed, desired, None)
    }

    /// Computes the minimal [`ReconcilePlan`] to transition from `committed` to `desired`,
    /// wrapping live command batches with `SetSmoothingMs(crossfade_ms)` when requested
    /// (ADR 0161) and restoring the engine default ramp immediately afterward.
    pub fn diff_with_crossfade(
        committed: &VoxidConfig,
        desired: &VoxidConfig,
        crossfade_ms: Option<f32>,
    ) -> Result<ReconcilePlan, EngineError> {
        if let Some(ms) = crossfade_ms
            && (!ms.is_finite() || !(0.0..=crate::config::OBS_CROSSFADE_MS_MAX).contains(&ms))
        {
            return Err(EngineError::InvalidConfig(format!(
                "crossfade_ms `{ms}` must be finite and within 0.0..={}",
                crate::config::OBS_CROSSFADE_MS_MAX
            )));
        }
        desired
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let committed = committed.normalized();
        let mut desired = desired.normalized();
        if committed == desired {
            return Ok(ReconcilePlan::NoOp);
        }
        normalize_endpoint_enabled(&committed, &mut desired)?;
        if committed == desired {
            return Ok(ReconcilePlan::NoOp);
        }

        let mut output_toggles = collect_output_driver_toggles(&committed, &desired);
        let mut input_toggles = collect_input_driver_toggles(&committed, &desired);

        if requires_stream_rebuild(&committed, &desired) {
            if let Some(plan) = InputTopologyPlan::new(&committed, &desired, crossfade_ms)? {
                return Ok(ReconcilePlan::InputTopology(Box::new(plan)));
            }
            return Ok(ReconcilePlan::Structural {
                requires_stream_rebuild: true,
                output_driver_toggles: output_toggles,
                input_driver_toggles: input_toggles,
            });
        }

        if requires_graph_or_topology_rebuild(&committed, &desired) {
            return Ok(ReconcilePlan::Structural {
                requires_stream_rebuild: false,
                output_driver_toggles: output_toggles,
                input_driver_toggles: input_toggles,
            });
        }

        let mut commands = Vec::new();
        diff_howling_guard_mode(&committed, &desired, &mut commands);
        diff_master_eq(&committed, &desired, &mut commands);
        let explicit_input_toggles = diff_inputs(&committed, &desired, &mut commands);
        let explicit_output_toggles = diff_outputs(&committed, &desired, &mut commands);
        diff_groups(&committed, &desired, &mut commands);
        diff_sends(&committed, &desired, &mut commands);
        diff_ducking(&committed, &desired, &mut commands);
        diff_graph(
            &committed,
            &desired,
            &explicit_input_toggles,
            &explicit_output_toggles,
            &mut input_toggles,
            &mut output_toggles,
            &mut commands,
        )?;
        diff_bgm_fade(&committed, &desired, &mut commands);

        if commands.is_empty() && output_toggles.is_empty() && input_toggles.is_empty() {
            Ok(ReconcilePlan::NoOp)
        } else {
            if let Some(ms) = crossfade_ms
                && !commands.is_empty()
            {
                let mut wrapped = Vec::with_capacity(commands.len() + 2);
                wrapped.push(EngineCommand::SetSmoothingMs(ms));
                wrapped.extend(commands);
                wrapped.push(EngineCommand::SetSmoothingMs(
                    super::smoothing::DEFAULT_SMOOTHING_MS,
                ));
                commands = wrapped;
            }
            Ok(ReconcilePlan::LiveCommands {
                commands,
                output_driver_toggles: output_toggles,
                input_driver_toggles: input_toggles,
            })
        }
    }
}

fn collect_output_driver_toggles(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
) -> Vec<(usize, bool)> {
    let mut toggles = Vec::new();
    for (bus_idx, d_out) in desired.outputs.iter().enumerate() {
        let prev = committed.outputs.get(bus_idx).map(|o| o.enabled);
        if prev != Some(d_out.enabled) {
            toggles.push((bus_idx, d_out.enabled));
        }
    }
    toggles
}

fn collect_input_driver_toggles(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
) -> Vec<(usize, bool)> {
    let mut toggles = Vec::new();
    for (idx, d_in) in desired.inputs.iter().enumerate() {
        let prev = committed.inputs.get(idx).map(|i| i.enabled);
        if prev != Some(d_in.enabled) {
            toggles.push((idx, d_in.enabled));
        }
    }
    toggles
}

fn push_unique_toggle(toggles: &mut Vec<(usize, bool)>, idx: usize, enabled: bool) {
    if let Some(existing) = toggles.iter_mut().find(|(i, _)| *i == idx) {
        existing.1 = enabled;
    } else {
        toggles.push((idx, enabled));
    }
}

fn sync_endpoint_group(
    kind: GraphNodeKind,
    dev_id: &str,
    c_dev_enabled: Option<bool>,
    d_dev_enabled: &mut bool,
    c_nodes: &[crate::config::GraphNodeConfig],
    d_nodes: &mut [crate::config::GraphNodeConfig],
) -> Result<(), EngineError> {
    let dev_changed = c_dev_enabled != Some(*d_dev_enabled);
    let mut saw_true = false;
    let mut saw_false = false;
    let mut matching_indices = Vec::new();

    for (idx, dn) in d_nodes.iter().enumerate() {
        if dn.kind != kind || dn.device_id.as_deref() != Some(dev_id) {
            continue;
        }
        matching_indices.push(idx);
        let c_node_enabled = c_nodes
            .iter()
            .find(|cn| cn.id == dn.id && cn.kind == kind)
            .map(|cn| cn.enabled);
        if c_node_enabled != Some(dn.enabled) {
            if dn.enabled {
                saw_true = true;
            } else {
                saw_false = true;
            }
        }
    }

    if matching_indices.is_empty() {
        return Ok(());
    }

    if dev_changed {
        let conflict = if *d_dev_enabled { saw_false } else { saw_true };
        if conflict {
            return Err(EngineError::InvalidConfig(format!(
                "conflicting enabled state for endpoint '{dev_id}'"
            )));
        }
        for idx in matching_indices {
            d_nodes[idx].enabled = *d_dev_enabled;
        }
    } else if saw_true && saw_false {
        return Err(EngineError::InvalidConfig(format!(
            "conflicting enabled state for endpoint '{dev_id}'"
        )));
    } else if saw_true || saw_false {
        let target = saw_true;
        *d_dev_enabled = target;
        for idx in matching_indices {
            d_nodes[idx].enabled = target;
        }
    }

    Ok(())
}

fn normalize_endpoint_enabled(
    committed: &VoxidConfig,
    desired: &mut VoxidConfig,
) -> Result<(), EngineError> {
    let Some(ref mut dg) = desired.graph else {
        return Ok(());
    };
    let c_nodes = committed
        .graph
        .as_ref()
        .map(|g| g.nodes.as_slice())
        .unwrap_or(&[]);

    for d_in in &mut desired.inputs {
        let c_enabled = committed
            .inputs
            .iter()
            .find(|c| c.id == d_in.id)
            .map(|c| c.enabled);
        sync_endpoint_group(
            GraphNodeKind::Input,
            &d_in.id,
            c_enabled,
            &mut d_in.enabled,
            c_nodes,
            &mut dg.nodes,
        )?;
    }

    for d_out in &mut desired.outputs {
        let c_enabled = committed
            .outputs
            .iter()
            .find(|c| c.id == d_out.id)
            .map(|c| c.enabled);
        sync_endpoint_group(
            GraphNodeKind::Output,
            &d_out.id,
            c_enabled,
            &mut d_out.enabled,
            c_nodes,
            &mut dg.nodes,
        )?;
    }

    Ok(())
}

/// Returns `true` when the playback slots of the audio graph no longer match the tracks.
/// A rename alone leaves the slots valid.
fn track_slots_differ(committed: &[AudioTrackConfig], desired: &[AudioTrackConfig]) -> bool {
    !committed
        .iter()
        .map(|t| (&t.id, &t.path))
        .eq(desired.iter().map(|t| (&t.id, &t.path)))
}

pub(super) fn track_lists_differ(committed: &VoxidConfig, desired: &VoxidConfig) -> bool {
    track_slots_differ(&committed.bgm_deck.tracks, &desired.bgm_deck.tracks)
        || !committed
            .foley_loops
            .tracks
            .iter()
            .map(|t| (&t.id, &t.path, t.playback_mode))
            .eq(desired
                .foley_loops
                .tracks
                .iter()
                .map(|t| (&t.id, &t.path, t.playback_mode)))
}

/// Returns `true` when the track lists are the only difference that reaches the audio graph or the
/// devices, so the lists can be swapped while the devices run (root ADR 0252).
pub(super) fn only_track_lists_differ(committed: &VoxidConfig, desired: &VoxidConfig) -> bool {
    track_lists_differ(committed, desired) && {
        let mut rest = committed.clone();
        rest.bgm_deck.tracks.clone_from(&desired.bgm_deck.tracks);
        rest.bgm_deck
            .active_track_id
            .clone_from(&desired.bgm_deck.active_track_id);
        rest.bgm_deck.transition_mode = desired.bgm_deck.transition_mode;
        rest.foley_loops.clone_from(&desired.foley_loops);
        rest.ui_layout.clone_from(&desired.ui_layout);
        rest.last_monitor_device
            .clone_from(&desired.last_monitor_device);
        rest == *desired
    }
}

fn requires_stream_rebuild(committed: &VoxidConfig, desired: &VoxidConfig) -> bool {
    if committed.schema_version != desired.schema_version
        || committed.audio != desired.audio
        || committed.monitor_device != desired.monitor_device
        || committed.se_queues != desired.se_queues
        || (track_lists_differ(committed, desired) && !only_track_lists_differ(committed, desired))
    {
        return true;
    }

    let c_hg = &committed.howling_guard;
    let d_hg = &desired.howling_guard;
    if c_hg.threshold_dbfs != d_hg.threshold_dbfs
        || c_hg.sustain_ms != d_hg.sustain_ms
        || c_hg.attenuation_db != d_hg.attenuation_db
        || c_hg.safety_ceiling_dbfs != d_hg.safety_ceiling_dbfs
    {
        return true;
    }

    if committed.inputs.len() != desired.inputs.len()
        || committed
            .inputs
            .iter()
            .zip(desired.inputs.iter())
            .any(|(c, d)| {
                c.id != d.id
                    || c.source_kind != d.source_kind
                    || c.app_selector != d.app_selector
                    || c.driver_device != d.driver_device
                    || c.mute_system_output != d.mute_system_output
            })
    {
        return true;
    }

    if committed.outputs.len() != desired.outputs.len()
        || committed
            .outputs
            .iter()
            .zip(desired.outputs.iter())
            .any(|(c, d)| {
                c.id != d.id || c.target_kind != d.target_kind || c.driver_device != d.driver_device
            })
    {
        return true;
    }

    false
}

fn requires_graph_or_topology_rebuild(committed: &VoxidConfig, desired: &VoxidConfig) -> bool {
    if track_lists_differ(committed, desired) {
        return true;
    }

    if committed
        .inputs
        .iter()
        .zip(desired.inputs.iter())
        .any(|(c, d)| c.name != d.name)
        || committed
            .outputs
            .iter()
            .zip(desired.outputs.iter())
            .any(|(c, d)| c.name != d.name)
    {
        return true;
    }

    if committed.groups.len() != desired.groups.len()
        || committed
            .groups
            .iter()
            .zip(desired.groups.iter())
            .any(|(c, d)| c.id != d.id || c.kind != d.kind || c.member_ids != d.member_ids)
    {
        return true;
    }

    if sends_require_rebuild(committed, desired) {
        return true;
    }

    if committed.ducking.len() != desired.ducking.len()
        || committed
            .ducking
            .iter()
            .zip(desired.ducking.iter())
            .any(|(c, d)| {
                c.id != d.id
                    || c.trigger_source_id != d.trigger_source_id
                    || c.target_id != d.target_id
            })
    {
        return true;
    }

    if committed.se_buttons.len() != desired.se_buttons.len()
        || committed
            .se_buttons
            .iter()
            .zip(desired.se_buttons.iter())
            .any(|(c, d)| c.id != d.id || c.queue_id != d.queue_id || c.asset_path != d.asset_path)
    {
        return true;
    }

    match (&committed.graph, &desired.graph) {
        (None, None) => false,
        (Some(_), None) | (None, Some(_)) => true,
        (Some(cg), Some(dg)) => {
            cg.nodes.len() != dg.nodes.len()
                || cg.nodes.iter().zip(dg.nodes.iter()).any(|(cn, dn)| {
                    cn.id != dn.id
                        || cn.kind != dn.kind
                        || cn.device_id != dn.device_id
                        || cn.params.keys().any(|k| !dn.params.contains_key(k))
                })
                || cg.edges != dg.edges
                || cg.node_groups.len() != dg.node_groups.len()
                || cg
                    .node_groups
                    .iter()
                    .zip(dg.node_groups.iter())
                    .any(|(cng, dng)| cng.id != dng.id || cng.node_ids != dng.node_ids)
        }
    }
}

fn sends_require_rebuild(committed: &VoxidConfig, desired: &VoxidConfig) -> bool {
    if committed.sends.len() != desired.sends.len() {
        return true;
    }
    let committed_map: BTreeMap<(&str, &str), bool> = committed
        .sends
        .iter()
        .map(|s| ((s.input_id.as_str(), s.output_id.as_str()), s.enabled))
        .collect();
    for d in &desired.sends {
        let key = (d.input_id.as_str(), d.output_id.as_str());
        let Some(&prev_enabled) = committed_map.get(&key) else {
            return true;
        };
        // `config_to_snapshot` registers only enabled sends, so enabling a
        // previously disabled send requires a snapshot rebuild.
        if !prev_enabled && d.enabled {
            return true;
        }
    }
    false
}

fn diff_howling_guard_mode(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
    commands: &mut Vec<EngineCommand>,
) {
    if committed.howling_guard.mode != desired.howling_guard.mode {
        commands.push(EngineCommand::SetHowlingProtectionMode(
            desired.howling_guard.mode,
        ));
    }
}

fn diff_master_eq(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
    commands: &mut Vec<EngineCommand>,
) {
    if committed.master_eq != desired.master_eq {
        commands.push(EngineCommand::SetMasterEq {
            eq: ParametricEqSnapshot::from_config(&desired.master_eq),
        });
    }
}

fn diff_inputs(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
    commands: &mut Vec<EngineCommand>,
) -> BTreeSet<usize> {
    let mut toggled_indices = BTreeSet::new();
    for (idx, (c_in, d_in)) in committed
        .inputs
        .iter()
        .zip(desired.inputs.iter())
        .enumerate()
    {
        let id = InputId(idx as u32);
        if c_in.enabled != d_in.enabled {
            toggled_indices.insert(idx);
            commands.push(EngineCommand::SetInputEnabled {
                id,
                enabled: d_in.enabled,
            });
        }
        if c_in.gain_db != d_in.gain_db {
            commands.push(EngineCommand::SetInputGainDb {
                id,
                gain_db: d_in.gain_db,
            });
        }
        if c_in.pan != d_in.pan {
            commands.push(EngineCommand::SetInputPan {
                id,
                pan: d_in.pan * 100.0,
            });
        }
        if c_in.mute != d_in.mute {
            commands.push(EngineCommand::SetInputMute {
                id,
                muted: d_in.mute,
            });
        }
        if c_in.solo != d_in.solo {
            let solo = match d_in.solo {
                InputSoloMode::Off => SoloMode::Off,
                InputSoloMode::Pfl => SoloMode::Pfl,
                InputSoloMode::Afl => SoloMode::Afl,
            };
            commands.push(EngineCommand::SetInputSolo { id, solo });
        }
        if c_in.phase_invert != d_in.phase_invert {
            commands.push(EngineCommand::SetInputPhaseInvert {
                id,
                phase_invert: d_in.phase_invert,
            });
        }
        if c_in.delay_ms != d_in.delay_ms {
            commands.push(EngineCommand::SetInputDelayMs {
                id,
                delay_ms: d_in.delay_ms,
            });
        }
        if c_in.bypass != d_in.bypass {
            commands.push(EngineCommand::SetInputBypass {
                id,
                bypass: d_in.bypass,
            });
        }
        if c_in.channel_mode != d_in.channel_mode {
            commands.push(EngineCommand::SetInputChannelMode {
                id,
                channel_mode: d_in.channel_mode,
            });
        }
        if c_in.eq != d_in.eq {
            commands.push(EngineCommand::SetInputEq {
                id,
                eq: ParametricEqSnapshot::from_config(&d_in.eq),
            });
        }
    }
    toggled_indices
}

fn diff_outputs(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
    commands: &mut Vec<EngineCommand>,
) -> BTreeSet<usize> {
    let mut toggled_indices = BTreeSet::new();
    for (bus_idx, (c_out, d_out)) in committed
        .outputs
        .iter()
        .zip(desired.outputs.iter())
        .enumerate()
    {
        let id = BusId(bus_idx as u32);
        if c_out.enabled != d_out.enabled {
            toggled_indices.insert(bus_idx);
            commands.push(EngineCommand::SetBusMute {
                id,
                muted: !d_out.enabled || d_out.mute,
            });
        } else if c_out.mute != d_out.mute {
            commands.push(EngineCommand::SetBusMute {
                id,
                muted: !d_out.enabled || d_out.mute,
            });
        }
        if c_out.gain_db != d_out.gain_db {
            commands.push(EngineCommand::SetBusGainDb {
                id,
                gain_db: d_out.gain_db,
            });
        }
        if c_out.monitor != d_out.monitor {
            commands.push(EngineCommand::SetBusMonitor {
                id,
                monitor: d_out.monitor,
            });
        }
        if c_out.eq != d_out.eq {
            commands.push(EngineCommand::SetBusEq {
                id,
                eq: ParametricEqSnapshot::from_config(&d_out.eq),
            });
        }
    }
    toggled_indices
}

fn diff_groups(committed: &VoxidConfig, desired: &VoxidConfig, commands: &mut Vec<EngineCommand>) {
    for (grp_idx, (c_grp, d_grp)) in committed
        .groups
        .iter()
        .zip(desired.groups.iter())
        .enumerate()
    {
        let id = GroupId(grp_idx as u32);
        if c_grp.enabled != d_grp.enabled {
            commands.push(EngineCommand::SetGroupEnabled {
                id,
                enabled: d_grp.enabled,
            });
        }
        if c_grp.mute != d_grp.mute {
            commands.push(EngineCommand::SetGroupMute {
                id,
                muted: d_grp.mute,
            });
        }
        if c_grp.solo != d_grp.solo {
            commands.push(EngineCommand::SetGroupSolo {
                id,
                solo: d_grp.solo,
            });
        }
        if c_grp.monitor != d_grp.monitor {
            commands.push(EngineCommand::SetGroupMonitor {
                id,
                monitor: d_grp.monitor,
            });
        }
        if c_grp.gain_db != d_grp.gain_db {
            commands.push(EngineCommand::SetGroupGainDb {
                id,
                gain_db: d_grp.gain_db,
            });
        }
    }
}

fn diff_sends(committed: &VoxidConfig, desired: &VoxidConfig, commands: &mut Vec<EngineCommand>) {
    let input_map: BTreeMap<&str, InputId> = desired
        .inputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), InputId(i as u32)))
        .collect();
    let bus_map: BTreeMap<&str, BusId> = desired
        .outputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), BusId(i as u32)))
        .collect();
    let committed_sends: BTreeMap<(&str, &str), _> = committed
        .sends
        .iter()
        .map(|s| ((s.input_id.as_str(), s.output_id.as_str()), s))
        .collect();

    for d in &desired.sends {
        let key = (d.input_id.as_str(), d.output_id.as_str());
        if let Some(&c) = committed_sends.get(&key)
            && c != d
            && let (Some(&input_id), Some(&bus_id)) = (
                input_map.get(d.input_id.as_str()),
                bus_map.get(d.output_id.as_str()),
            )
        {
            let tap = match d.tap {
                ConfigSendTap::PreFader => SendTap::PreFader,
                ConfigSendTap::PostFader => SendTap::PostFader,
            };
            commands.push(EngineCommand::SetSend {
                input_id,
                bus_id,
                level_db: d.level_db,
                tap,
                enabled: d.enabled,
            });
        }
    }
}

fn diff_ducking(committed: &VoxidConfig, desired: &VoxidConfig, commands: &mut Vec<EngineCommand>) {
    let input_dev_map: BTreeMap<&str, usize> = desired
        .inputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), i))
        .collect();
    let output_dev_map: BTreeMap<&str, usize> = desired
        .outputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), i))
        .collect();
    let sample_rate_hz = desired.audio.sample_rate.max(1);

    for (index, (c_duck, d_duck)) in committed
        .ducking
        .iter()
        .zip(desired.ducking.iter())
        .enumerate()
        .take(MAX_DUCKING_RULES)
    {
        if c_duck == d_duck {
            continue;
        }
        let only_enabled_changed = c_duck.enabled != d_duck.enabled
            && c_duck.threshold_db == d_duck.threshold_db
            && c_duck.range_db == d_duck.range_db
            && c_duck.ratio == d_duck.ratio
            && c_duck.attack_ms == d_duck.attack_ms
            && c_duck.hold_ms == d_duck.hold_ms
            && c_duck.release_ms == d_duck.release_ms;
        if only_enabled_changed {
            commands.push(EngineCommand::SetDuckingRuleEnabled {
                index,
                enabled: d_duck.enabled,
            });
            continue;
        }
        let Some(&trigger_idx) = input_dev_map.get(d_duck.trigger_source_id.as_str()) else {
            continue;
        };
        let Some(target_kind) = (match &d_duck.target_id {
            DuckingTarget::Input(id) => input_dev_map
                .get(id.as_str())
                .copied()
                .map(CompiledDuckingTarget::Input),
            DuckingTarget::OutputBus(id) => output_dev_map
                .get(id.as_str())
                .copied()
                .map(CompiledDuckingTarget::OutputBus),
        }) else {
            continue;
        };
        let rule =
            CompiledDuckingRule::from_config(d_duck, trigger_idx, target_kind, sample_rate_hz);
        commands.push(EngineCommand::SetDuckingRule { index, rule });
    }
}

fn diff_graph(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
    explicit_input_toggles: &BTreeSet<usize>,
    explicit_output_toggles: &BTreeSet<usize>,
    input_toggles: &mut Vec<(usize, bool)>,
    output_toggles: &mut Vec<(usize, bool)>,
    commands: &mut Vec<EngineCommand>,
) -> Result<(), EngineError> {
    let (Some(cg), Some(dg)) = (&committed.graph, &desired.graph) else {
        return Ok(());
    };
    let sorted_ids = dg
        .sorted_node_ids(&desired.inputs, &desired.outputs)
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    let node_index_map: BTreeMap<&str, usize> = sorted_ids
        .iter()
        .enumerate()
        .map(|(idx, id)| (id.as_str(), idx))
        .collect();

    for (cn, dn) in cg.nodes.iter().zip(dg.nodes.iter()) {
        let Some(&node_index) = node_index_map.get(dn.id.as_str()) else {
            continue;
        };
        if cn.enabled != dn.enabled {
            commands.push(EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled: dn.enabled,
            });
            match dn.kind {
                GraphNodeKind::Input => {
                    if let Some(dev_id) = dn.device_id.as_deref()
                        && let Some(idx) = desired.inputs.iter().position(|d| d.id == dev_id)
                        && !explicit_input_toggles.contains(&idx)
                    {
                        push_unique_toggle(input_toggles, idx, dn.enabled);
                        commands.push(EngineCommand::SetInputEnabled {
                            id: InputId(idx as u32),
                            enabled: dn.enabled,
                        });
                    }
                }
                GraphNodeKind::Output => {
                    if let Some(dev_id) = dn.device_id.as_deref()
                        && let Some(bus_idx) = desired.outputs.iter().position(|d| d.id == dev_id)
                        && !explicit_output_toggles.contains(&bus_idx)
                    {
                        push_unique_toggle(output_toggles, bus_idx, dn.enabled);
                        commands.push(EngineCommand::SetBusMute {
                            id: BusId(bus_idx as u32),
                            muted: !dn.enabled || desired.outputs[bus_idx].mute,
                        });
                    }
                }
                _ => {}
            }
        }
        if cn.bypass != dn.bypass {
            commands.push(EngineCommand::SetGraphNodeBypass {
                node_index,
                bypass: dn.bypass,
            });
        }
        if cn.params != dn.params {
            match dn.kind {
                GraphNodeKind::GainPan => {
                    let gain_db = dn.params.get("gain_db").and_then(toml_f32).unwrap_or(0.0);
                    let pan = dn.params.get("pan").and_then(toml_f32).unwrap_or(0.0);
                    commands.push(EngineCommand::SetGraphNodeGainPan {
                        node_index,
                        gain_db,
                        pan,
                    });
                }
                GraphNodeKind::Delay => {
                    let delay_ms = dn.params.get("delay_ms").and_then(toml_f32).unwrap_or(0.0);
                    commands.push(EngineCommand::SetGraphNodeDelayMs {
                        node_index,
                        delay_ms,
                    });
                }
                GraphNodeKind::Compressor
                | GraphNodeKind::Limiter
                | GraphNodeKind::NoiseGate
                | GraphNodeKind::Equalizer
                | GraphNodeKind::NoiseSuppressor
                | GraphNodeKind::VoiceConversion
                | GraphNodeKind::VoiceProfile
                | GraphNodeKind::BinauralPanner
                | GraphNodeKind::Reverb
                | GraphNodeKind::VoiceIsolation => {
                    for (k, v) in &dn.params {
                        if cn.params.get(k) != Some(v)
                            && let Some(param_key) = GraphNodeParamKey::parse(k)
                            && let Some(val) = toml_param_f32(param_key, v)
                        {
                            commands.push(EngineCommand::SetGraphNodeParam {
                                node_index,
                                key: param_key,
                                value: val,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    for (group_index, (cng, dng)) in cg.node_groups.iter().zip(dg.node_groups.iter()).enumerate() {
        if cng.enabled != dng.enabled {
            commands.push(EngineCommand::SetNodeGroupEnabled {
                group_index,
                enabled: dng.enabled,
            });
        }
        if cng.bypass != dng.bypass {
            commands.push(EngineCommand::SetNodeGroupBypass {
                group_index,
                bypass: dng.bypass,
            });
        }
    }

    Ok(())
}

fn diff_bgm_fade(
    committed: &VoxidConfig,
    desired: &VoxidConfig,
    commands: &mut Vec<EngineCommand>,
) {
    if committed.bgm_deck.fade_seconds != desired.bgm_deck.fade_seconds {
        commands.push(EngineCommand::BgmSetFade {
            fade_seconds: desired.bgm_deck.fade_seconds,
        });
    }
}

fn toml_f32(val: &toml::Value) -> Option<f32> {
    match val {
        toml::Value::Float(v) => Some(*v as f32),
        toml::Value::Integer(v) => Some(*v as f32),
        _ => None,
    }
}

fn toml_param_f32(key: GraphNodeParamKey, val: &toml::Value) -> Option<f32> {
    toml_f32(val).or_else(|| match (key, val) {
        (GraphNodeParamKey::NsEnabled | GraphNodeParamKey::AecEnabled, toml::Value::Boolean(b)) => {
            Some(if *b { 1.0 } else { 0.0 })
        }
        (GraphNodeParamKey::VoiceTuningMode, toml::Value::String(s)) => {
            VoiceTuningMode::parse(s).map(VoiceTuningMode::to_param_f32)
        }
        (GraphNodeParamKey::LatencyMode, toml::Value::String(s)) => {
            VoiceConversionLatencyMode::parse(s).map(VoiceConversionLatencyMode::to_param_f32)
        }
        (GraphNodeParamKey::BinauralMode, toml::Value::String(s)) => {
            BinauralMode::parse(s).map(BinauralMode::to_param_f32)
        }
        (GraphNodeParamKey::VoiceIsolationPreset, toml::Value::String(s)) => {
            VoiceIsolationPreset::parse(s).map(VoiceIsolationPreset::to_param_f32)
        }
        _ => None,
    })
}
