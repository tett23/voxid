//! Typed state transitions (`StateAction`) and pure reducer (`reduce`) for
//! `VoxidApp` (docs/adr/0158-declarative-state-reconciler-architecture.md).

use voxid::config::{
    AudioGraphConfig, CaptureBlockPolicy, ChannelGroup, FoleyPlaybackMode, GraphNodeKind,
    GroupKind, HowlingProtectionMode, InputChannelMode, InputSoloMode, MixerSend,
    ParametricEqConfig, SendTap as ConfigSendTap, VoxidConfig,
};
use voxid::edit::{self, ChannelReorderTarget, DeviceKind, EditError, TrackDeck};
use voxid::engine::{EngineError, FaultedSourceKind};
use voxid::group_sync::{sync_endpoint_groups_from_channel_groups, validate_group_sync_invariants};
use voxid::ui_state::{clamp_delay_ms, clamp_gain_db};

/// Typed state transitions dispatched by `VoxidApp` and `node_editor` handlers (ADR 0158).
#[derive(Debug, Clone, PartialEq)]
pub enum StateAction {
    // Input channel operations
    SetInputEnabled {
        id: String,
        enabled: bool,
    },
    SetInputGainDb {
        id: String,
        gain_db: f32,
    },
    /// Sets input pan in config range `[-1.0, 1.0]`.
    SetInputPan {
        id: String,
        pan: f32,
    },
    SetInputMute {
        id: String,
        muted: bool,
    },
    SetInputSolo {
        id: String,
        solo: InputSoloMode,
    },
    SetInputPhaseInvert {
        id: String,
        phase_invert: bool,
    },
    SetInputDelayMs {
        id: String,
        delay_ms: f32,
    },
    SetInputBypass {
        id: String,
        bypass: bool,
    },
    SetInputChannelMode {
        id: String,
        channel_mode: InputChannelMode,
    },
    SetInputEq {
        id: String,
        eq: ParametricEqConfig,
    },
    /// Replaces `driver_device` (and display name if requested) of an existing input channel (ADR 0197).
    SetInputDriverDevice {
        id: String,
        name: Option<String>,
        driver_device: Option<String>,
    },
    /// Replaces the file of an existing BGM deck track or foley loop (ADR 0197, ADR 0223).
    SetTrackAudioFile {
        deck: TrackDeck,
        id: String,
        path: String,
    },
    /// Removes a BGM deck track by `id`, keeping the BGM Deck input (ADR 0215, ADR 0223).
    RemoveBgmTrack {
        id: String,
    },
    /// Removes a foley loop track by `id`, keeping the Foley Loops input (ADR 0223).
    RemoveFoleyTrack {
        id: String,
    },
    /// Sets the playback mode of one Foley track (root ADR 0271).
    SetFoleyPlaybackMode {
        id: String,
        mode: FoleyPlaybackMode,
    },
    /// Moves a track from `from` to the other deck, adding that deck's input if missing (ADR 0223).
    MoveTrack {
        from: TrackDeck,
        id: String,
    },
    /// Replaces `asset_path` of an existing SE button (ADR 0197).
    SetSeButtonAudioFile {
        id: String,
        path: String,
    },
    /// Replaces the files of tracks and pads whose path is still `old_path`, all in one change.
    /// Leaves out a file that another track or pad has already
    /// (root ADR 0261).
    RelinkAudioFiles {
        files: Vec<AudioFileRelink>,
    },
    /// Removes an existing SE pad button by `id`, preserving queues and inputs (ADR 0208).
    RemoveSeButton {
        id: String,
    },
    /// Removes an input channel by `id` via `edit::remove_device(..., Some(DeviceKind::Input), ...)` (ADR 0215).
    RemoveInput {
        id: String,
    },

    // Output bus operations
    SetBusEnabled {
        id: String,
        enabled: bool,
    },
    SetBusGainDb {
        id: String,
        gain_db: f32,
    },
    SetBusMute {
        id: String,
        muted: bool,
    },
    SetBusMonitor {
        id: String,
        monitor: bool,
    },
    SetBusEq {
        id: String,
        eq: ParametricEqConfig,
    },
    /// Replaces `driver_device` (and display name if requested) of an existing output bus (ADR 0197).
    SetBusDriverDevice {
        id: String,
        name: Option<String>,
        driver_device: Option<String>,
    },

    // Channel group operations
    CreateChannelGroup {
        id: String,
        name: String,
        kind: GroupKind,
        member_ids: Vec<String>,
    },
    DeleteChannelGroup {
        id: String,
    },
    RenameChannelGroup {
        id: String,
        new_name: String,
    },
    AssignDeviceToGroup {
        device_id: String,
        group_id: Option<String>,
    },
    ReorderChannel {
        direction: DeviceKind,
        source_id: String,
        target: ChannelReorderTarget,
        target_group_id: Option<Option<String>>,
    },
    ResolveGroupSyncConflicts {
        resolved_config: Box<VoxidConfig>,
    },
    ResolveSingleGroupSyncConflict {
        conflict_id: String,
        resolution: voxid::group_sync::ConflictResolution,
    },
    SetGroupEnabled {
        id: String,
        enabled: bool,
    },
    SetGroupMute {
        id: String,
        muted: bool,
    },
    SetGroupSolo {
        id: String,
        solo: bool,
    },
    SetGroupMonitor {
        id: String,
        monitor: bool,
    },
    SetGroupGainDb {
        id: String,
        gain_db: f32,
    },

    // Audio graph operations
    SetGraph {
        graph: AudioGraphConfig,
    },
    SetGraphNodeEnabled {
        node_id: String,
        enabled: bool,
    },
    SetGraphNodeBypass {
        node_id: String,
        bypass: bool,
    },
    SetGraphNodeParam {
        node_id: String,
        key: String,
        value: toml::Value,
    },
    SetNodeGroupEnabled {
        group_id: String,
        enabled: bool,
    },
    SetNodeGroupBypass {
        group_id: String,
        bypass: bool,
    },

    // Master controls, EQ, howling protection, and sends
    SetMasterBypass {
        bypass: bool,
    },
    SetMasterEq {
        eq: ParametricEqConfig,
    },
    SetHowlingProtectionMode {
        mode: HowlingProtectionMode,
    },
    /// Sets non-direct capture callback block size policy (root ADR 0203).
    SetCaptureBlockPolicy {
        policy: CaptureBlockPolicy,
    },
    SetSend {
        input_id: String,
        output_id: String,
        level_db: f32,
        tap: ConfigSendTap,
        enabled: bool,
    },
}

fn map_edit_err(err: EditError) -> EngineError {
    EngineError::InvalidConfig(err.to_string())
}

fn validate_and_normalize(config: VoxidConfig) -> Result<VoxidConfig, EngineError> {
    config
        .validate()
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    Ok(config.normalized())
}

fn endpoint_nodes_signature(graph: &AudioGraphConfig) -> Vec<(&str, GraphNodeKind, Option<&str>)> {
    let mut sig: Vec<(&str, GraphNodeKind, Option<&str>)> = graph
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, GraphNodeKind::Input | GraphNodeKind::Output))
        .map(|n| (n.id.as_str(), n.kind, n.device_id.as_deref()))
        .collect();
    sig.sort_by_key(|(id, kind, _)| (*id, *kind));
    sig
}

fn graph_change_touches_group_sync(current: &VoxidConfig, next_graph: &AudioGraphConfig) -> bool {
    let Some(ref cur_graph) = current.graph else {
        return !next_graph.node_groups.is_empty()
            || !endpoint_nodes_signature(next_graph).is_empty();
    };
    cur_graph.node_groups != next_graph.node_groups
        || endpoint_nodes_signature(cur_graph) != endpoint_nodes_signature(next_graph)
}

fn validate_sync_and_normalize(mut config: VoxidConfig) -> Result<VoxidConfig, EngineError> {
    sync_endpoint_groups_from_channel_groups(&mut config)?;
    config
        .validate()
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    let normalized = config.normalized();
    validate_group_sync_invariants(&normalized)?;
    Ok(normalized)
}

fn clamp_config_pan(pan: f32) -> f32 {
    if !pan.is_finite() {
        0.0
    } else {
        pan.clamp(-1.0, 1.0)
    }
}

/// Runtime audio control state outside [`VoxidConfig`], managed by the pure reducer
/// (root ADR 0178, invariant `I4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionAudioState {
    pub master_bypass: bool,
}

fn has_audio_file(config: &VoxidConfig, path: &str) -> bool {
    let decks = [TrackDeck::Bgm, TrackDeck::Foley];
    let mut tracks = decks.iter().flat_map(|deck| deck.tracks(config));
    tracks.any(|track| track.path == path)
        || config.se_buttons.iter().any(|pad| pad.asset_path == path)
}

/// New file of a BGM track, a foley track, or an SE pad (root ADR 0261).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFileRelink {
    pub source_kind: FaultedSourceKind,
    pub source_id: String,
    /// Path when the search began.
    pub old_path: String,
    pub path: String,
}

/// Path of a BGM track, a foley track, or an SE pad.
pub(crate) fn deck_item_path<'a>(
    config: &'a VoxidConfig,
    kind: FaultedSourceKind,
    id: &str,
) -> Option<&'a str> {
    let deck = match kind {
        FaultedSourceKind::BgmTrack => TrackDeck::Bgm,
        FaultedSourceKind::FoleyTrack => TrackDeck::Foley,
        FaultedSourceKind::SeButton => {
            let mut pads = config.se_buttons.iter();
            return pads.find(|b| b.id == id).map(|b| b.asset_path.as_str());
        }
        _ => return None,
    };
    let mut tracks = deck.tracks(config).iter();
    tracks.find(|t| t.id == id).map(|t| t.path.as_str())
}

/// Pure reducer producing the next validated & normalized `(VoxidConfig, SessionAudioState)`
/// pair from `(config, session)` and `action` (root ADR 0178, invariant `I4`).
pub fn reduce_with_session(
    config: &VoxidConfig,
    session: &SessionAudioState,
    action: StateAction,
) -> Result<(VoxidConfig, SessionAudioState), EngineError> {
    match action {
        StateAction::SetMasterBypass { bypass } => {
            let next_cfg = validate_and_normalize(config.clone())?;
            Ok((
                next_cfg,
                SessionAudioState {
                    master_bypass: bypass,
                },
            ))
        }
        other => {
            let next_cfg = reduce(config, other)?;
            Ok((next_cfg, *session))
        }
    }
}

/// Pure reducer producing the next validated & normalized [`VoxidConfig`] from `current` and `action` (ADR 0158).
///
/// Enforces ADR 0109 invariants: toggling an input/output device `enabled` also toggles
/// matching `graph.nodes` (`device_id`) `enabled`, and toggling an `Input`/`Output`
/// graph node `enabled` also toggles matching device `enabled` and sibling nodes.
pub fn reduce(current: &VoxidConfig, action: StateAction) -> Result<VoxidConfig, EngineError> {
    match action {
        StateAction::SetInputEnabled { id, enabled } => {
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            dev.enabled = enabled;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Input
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = enabled;
                    }
                }
            }
            validate_and_normalize(next)
        }
        StateAction::SetInputGainDb { id, gain_db } => {
            let clamped = clamp_gain_db(gain_db);
            edit::set_gain(current, Some(DeviceKind::Input), &id, clamped).map_err(map_edit_err)
        }
        StateAction::SetInputPan { id, pan } => {
            let clamped = clamp_config_pan(pan);
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            dev.pan = clamped;
            validate_and_normalize(next)
        }
        StateAction::SetInputMute { id, muted } => {
            edit::set_mute(current, Some(DeviceKind::Input), &id, muted).map_err(map_edit_err)
        }
        StateAction::SetInputSolo { id, solo } => {
            edit::set_input_solo(current, &id, solo).map_err(map_edit_err)
        }
        StateAction::SetInputPhaseInvert { id, phase_invert } => {
            edit::set_input_phase(current, &id, phase_invert).map_err(map_edit_err)
        }
        StateAction::SetInputDelayMs { id, delay_ms } => {
            let clamped = clamp_delay_ms(delay_ms);
            edit::set_input_delay(current, &id, clamped).map_err(map_edit_err)
        }
        StateAction::SetInputBypass { id, bypass } => {
            edit::set_input_bypass(current, &id, bypass).map_err(map_edit_err)
        }
        StateAction::SetInputChannelMode { id, channel_mode } => {
            edit::set_input_channel_mode(current, &id, channel_mode).map_err(map_edit_err)
        }
        StateAction::SetInputEq { id, eq } => {
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            dev.eq = eq.normalized();
            validate_and_normalize(next)
        }
        StateAction::SetInputDriverDevice {
            id,
            name,
            driver_device,
        } => {
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            if let Some(new_name) = name {
                dev.name = new_name;
            }
            dev.driver_device = driver_device;
            dev.enabled = true;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Input
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = true;
                    }
                }
            }
            validate_and_normalize(next)
        }
        StateAction::SetTrackAudioFile { deck, id, path } => {
            edit::set_track_path(current, deck, &id, &path).map_err(map_edit_err)
        }
        StateAction::RemoveBgmTrack { id } => {
            edit::remove_track(current, TrackDeck::Bgm, &id).map_err(map_edit_err)
        }
        StateAction::RemoveFoleyTrack { id } => {
            edit::remove_track(current, TrackDeck::Foley, &id).map_err(map_edit_err)
        }
        StateAction::SetFoleyPlaybackMode { id, mode } => {
            edit::set_foley_playback_mode(current, &id, mode).map_err(map_edit_err)
        }
        StateAction::MoveTrack { from, id } => edit::move_track(current, from, &id)
            .map(|(next, _)| next)
            .map_err(map_edit_err),
        StateAction::SetSeButtonAudioFile { id, path } => {
            let mut next = current.clone();
            let Some(btn) = next.se_buttons.iter_mut().find(|b| b.id == id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown se button `{id}`"
                )));
            };
            btn.asset_path = path;
            validate_and_normalize(next)
        }
        StateAction::RelinkAudioFiles { files } => {
            let mut next = current.clone();
            for file in files {
                let (kind, id) = (file.source_kind, &file.source_id);
                if deck_item_path(&next, kind, id) != Some(file.old_path.as_str())
                    || has_audio_file(current, &file.path)
                {
                    continue;
                }
                match kind {
                    FaultedSourceKind::BgmTrack => {
                        next = edit::set_track_path(&next, TrackDeck::Bgm, id, &file.path)
                            .map_err(map_edit_err)?;
                    }
                    FaultedSourceKind::FoleyTrack => {
                        next = edit::set_track_path(&next, TrackDeck::Foley, id, &file.path)
                            .map_err(map_edit_err)?;
                    }
                    _ => {
                        if let Some(btn) = next.se_buttons.iter_mut().find(|b| b.id == *id) {
                            btn.asset_path = file.path;
                        }
                    }
                }
            }
            validate_and_normalize(next)
        }
        StateAction::RemoveSeButton { id } => {
            edit::remove_se_button(current, &id).map_err(map_edit_err)
        }
        StateAction::RemoveInput { id } => {
            edit::remove_device(current, Some(DeviceKind::Input), &id).map_err(map_edit_err)
        }

        StateAction::SetBusEnabled { id, enabled } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            dev.enabled = enabled;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Output
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = enabled;
                    }
                }
            }
            validate_and_normalize(next)
        }
        StateAction::SetBusGainDb { id, gain_db } => {
            let clamped = clamp_gain_db(gain_db);
            edit::set_bus_gain(current, &id, clamped).map_err(map_edit_err)
        }
        StateAction::SetBusMute { id, muted } => {
            edit::set_bus_mute(current, &id, muted).map_err(map_edit_err)
        }
        StateAction::SetBusMonitor { id, monitor } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            dev.monitor = monitor;
            validate_and_normalize(next)
        }
        StateAction::SetBusEq { id, eq } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            dev.eq = eq.normalized();
            validate_and_normalize(next)
        }
        StateAction::SetBusDriverDevice {
            id,
            name,
            driver_device,
        } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            if let Some(new_name) = name {
                dev.name = new_name;
            }
            dev.driver_device = driver_device;
            dev.enabled = true;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Output
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = true;
                    }
                }
            }
            validate_and_normalize(next)
        }

        StateAction::CreateChannelGroup {
            id,
            name,
            kind,
            member_ids,
        } => {
            validate_group_sync_invariants(current)?;
            let mut next = current.clone();
            let is_output = kind.is_output();
            for existing in &mut next.groups {
                if existing.kind.is_output() == is_output {
                    existing.member_ids.retain(|m| !member_ids.contains(m));
                }
            }
            let mut group = ChannelGroup::new(id, name.trim(), kind);
            let mut deduped = Vec::new();
            for mid in member_ids {
                if !deduped.contains(&mid) {
                    deduped.push(mid);
                }
            }
            group.member_ids = deduped;
            next.groups.push(group);
            validate_sync_and_normalize(next)
        }
        StateAction::DeleteChannelGroup { id } => {
            validate_group_sync_invariants(current)?;
            let next = edit::delete_group(current, &id).map_err(map_edit_err)?;
            validate_sync_and_normalize(next)
        }
        StateAction::RenameChannelGroup { id, new_name } => {
            validate_group_sync_invariants(current)?;
            let next = edit::rename_group(current, &id, &new_name).map_err(map_edit_err)?;
            validate_sync_and_normalize(next)
        }
        StateAction::AssignDeviceToGroup {
            device_id,
            group_id,
        } => {
            validate_group_sync_invariants(current)?;
            let next = edit::assign_device_group(current, None, &device_id, group_id.as_deref())
                .map_err(map_edit_err)?;
            validate_sync_and_normalize(next)
        }
        StateAction::ReorderChannel {
            direction,
            source_id,
            target,
            target_group_id,
        } => {
            let next = edit::reorder_channel_and_group(
                current,
                direction,
                &source_id,
                &target,
                target_group_id.as_ref().map(Option::as_deref),
            )
            .map_err(map_edit_err)?;
            if target_group_id.is_some() && next.groups != current.groups {
                validate_group_sync_invariants(current)?;
                validate_sync_and_normalize(next)
            } else {
                Ok(next)
            }
        }
        StateAction::ResolveGroupSyncConflicts { resolved_config } => {
            let next = validate_and_normalize(*resolved_config)?;
            validate_group_sync_invariants(&next)?;
            Ok(next)
        }
        StateAction::ResolveSingleGroupSyncConflict {
            conflict_id,
            resolution,
        } => {
            let resolved = voxid::group_sync::resolve_single_group_sync_conflict(
                current,
                &conflict_id,
                resolution,
            )
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            validate_and_normalize(resolved)
        }
        StateAction::SetGroupEnabled { id, enabled } => {
            validate_group_sync_invariants(current)?;
            let next = edit::set_group_enabled(current, &id, enabled).map_err(map_edit_err)?;
            validate_sync_and_normalize(next)
        }
        StateAction::SetGroupMute { id, muted } => {
            validate_group_sync_invariants(current)?;
            let mut next = current.clone();
            let Some(group) = next.groups.iter_mut().find(|g| g.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown group `{id}`")));
            };
            group.mute = muted;
            validate_sync_and_normalize(next)
        }
        StateAction::SetGroupSolo { id, solo } => {
            edit::set_group_solo(current, &id, solo).map_err(map_edit_err)
        }
        StateAction::SetGroupMonitor { id, monitor } => {
            edit::set_group_monitor(current, &id, monitor).map_err(map_edit_err)
        }
        StateAction::SetGroupGainDb { id, gain_db } => {
            let clamped = clamp_gain_db(gain_db);
            edit::set_group_gain(current, &id, clamped).map_err(map_edit_err)
        }

        StateAction::SetGraph { graph } => {
            let touches_groups = graph_change_touches_group_sync(current, &graph);
            if touches_groups {
                validate_group_sync_invariants(current)?;
            }
            let mut next = current.clone();
            next.graph = Some(graph);
            let normalized = validate_and_normalize(next)?;
            if touches_groups {
                validate_group_sync_invariants(&normalized)?;
            }
            Ok(normalized)
        }
        StateAction::SetGraphNodeEnabled { node_id, enabled } => {
            edit::set_graph_node_enabled(current, &node_id, enabled).map_err(map_edit_err)
        }
        StateAction::SetGraphNodeBypass { node_id, bypass } => {
            edit::set_graph_node_bypass(current, &node_id, bypass).map_err(map_edit_err)
        }
        StateAction::SetGraphNodeParam {
            node_id,
            key,
            value,
        } => edit::set_graph_node_param(current, &node_id, &key, value).map_err(map_edit_err),
        StateAction::SetNodeGroupEnabled { group_id, enabled } => {
            validate_group_sync_invariants(current)?;
            let mut next = current.clone();
            if let Some(cg) = next.groups.iter_mut().find(|g| g.id == group_id) {
                cg.enabled = enabled;
                if enabled {
                    cg.mute = false;
                }
                return validate_sync_and_normalize(next);
            }
            let Some(ref mut graph) = next.graph else {
                return Err(EngineError::InvalidConfig(
                    "audio graph is not configured".to_string(),
                ));
            };
            let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "node group `{group_id}` not found"
                )));
            };
            group.enabled = enabled;
            let normalized = validate_and_normalize(next)?;
            validate_group_sync_invariants(&normalized)?;
            Ok(normalized)
        }
        StateAction::SetNodeGroupBypass { group_id, bypass } => {
            let mut next = current.clone();
            let Some(ref mut graph) = next.graph else {
                return Err(EngineError::InvalidConfig(
                    "audio graph is not configured".to_string(),
                ));
            };
            let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "node group `{group_id}` not found"
                )));
            };
            group.bypass = bypass;
            validate_and_normalize(next)
        }

        StateAction::SetMasterBypass { .. } => validate_and_normalize(current.clone()),
        StateAction::SetMasterEq { eq } => {
            let mut next = current.clone();
            next.master_eq = eq.normalized();
            validate_and_normalize(next)
        }
        StateAction::SetHowlingProtectionMode { mode } => {
            let mut next = current.clone();
            next.howling_guard.mode = mode;
            validate_and_normalize(next)
        }
        StateAction::SetCaptureBlockPolicy { policy } => {
            let mut next = current.clone();
            next.audio.capture_block_policy = policy;
            validate_and_normalize(next)
        }
        StateAction::SetSend {
            input_id,
            output_id,
            level_db,
            tap,
            enabled,
        } => {
            let clamped = clamp_gain_db(level_db);
            let mut next = current.clone();
            if !next.inputs.iter().any(|d| d.id == input_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown input `{input_id}`"
                )));
            }
            if !next.outputs.iter().any(|d| d.id == output_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown bus `{output_id}`"
                )));
            }
            if let Some(existing) = next
                .sends
                .iter_mut()
                .find(|s| s.input_id == input_id && s.output_id == output_id)
            {
                existing.level_db = clamped;
                existing.tap = tap;
                existing.enabled = enabled;
            } else {
                next.sends.push(MixerSend {
                    input_id,
                    output_id,
                    level_db: clamped,
                    tap,
                    enabled,
                });
            }
            validate_and_normalize(next)
        }
    }
}
