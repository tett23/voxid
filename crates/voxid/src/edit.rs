//! Pure editing operations on [`VoxidConfig`].
//!
//! Every operation returns a new, validated configuration and leaves the
//! input untouched, so callers write the result only on success.

use std::collections::BTreeMap;
use std::fmt;

use crate::asset_catalog::normalize_asset_path;
use crate::config::{
    AudioAssetCategory, AudioAssetDirsConfig, AudioGraphConfig, AudioTrackConfig,
    BGM_DECK_INPUT_ID, BGM_DECK_INPUT_NAME, BuiltInVoicePreset, ChannelGroup, DuckingTarget,
    FOLEY_LOOPS_INPUT_ID, FOLEY_LOOPS_INPUT_NAME, FoleyPlaybackMode, GraphEdgeConfig,
    GraphNodeConfig, GraphNodeKind, GraphPortRef, GroupKind, InputChannelMode, InputDevice,
    InputSoloMode, InputSourceKind, ManualAudioAsset, MixerSend, MixerSnapshot, NodePosition,
    OutputDevice, SeButtonConfig, SeQueueConfig, SendTap, SidechainDuckingConfig, SpeakerBaseline,
    ValidationError, VoiceProfileConfig, VoiceTuningMode, VoxidConfig, is_valid_profile_id,
    normalize_and_validate_asset_dir,
};

use crate::config_migration::unique_id;

/// Input or output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Input,
    Output,
}

/// Failure of an editing operation.
#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    DeviceNotFound {
        kind: Option<DeviceKind>,
        id: String,
    },
    AmbiguousDevice {
        id: String,
    },
    InvalidGain {
        db: f32,
    },
    InputOnlyOperation {
        id: String,
    },
    OutputOnlyOperation {
        id: String,
    },
    InvalidPan {
        pan: f32,
    },
    InvalidDelayMs {
        ms: f32,
    },
    GroupNotFound {
        id: String,
    },
    GroupDirectionMismatch {
        group_id: String,
        device_id: String,
    },
    OutputGroupOnlyOperation {
        id: String,
    },
    InputGroupOnlyOperation {
        id: String,
    },
    MemberAlreadyInGroup {
        group_id: String,
        member_id: String,
    },
    MemberNotInGroup {
        group_id: String,
        member_id: String,
    },
    SendNotFound {
        input_id: String,
        output_id: String,
    },
    GraphNodeNotFound {
        id: String,
    },
    GraphEdgeNotFound {
        from: GraphPortRef,
        to: GraphPortRef,
    },
    DuckingRuleNotFound {
        id: String,
    },
    TrackNotFound {
        id: String,
    },
    SeButtonNotFound {
        id: String,
    },
    EmptyName,
    EmptyAssetPath,
    Invalid(ValidationError),
}

impl fmt::Display for DeviceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DeviceKind::Input => "input",
            DeviceKind::Output => "output",
        })
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::DeviceNotFound {
                kind: Some(kind),
                id,
            } => {
                write!(f, "no {kind} device with id `{id}`")
            }
            EditError::DeviceNotFound { kind: None, id } => {
                write!(f, "no device with id `{id}`")
            }
            EditError::AmbiguousDevice { id } => write!(
                f,
                "both an input and an output have id `{id}`; specify --kind"
            ),
            EditError::InvalidGain { db } => write!(f, "gain must be finite, got {db}"),
            EditError::InputOnlyOperation { id } => {
                write!(
                    f,
                    "device `{id}` is an output; this operation is input-only"
                )
            }
            EditError::OutputOnlyOperation { id } => {
                write!(
                    f,
                    "device `{id}` is an input; this operation is output-only"
                )
            }
            EditError::InvalidPan { pan } => {
                write!(f, "pan must be finite and within -1.0..=1.0, got {pan}")
            }
            EditError::InvalidDelayMs { ms } => {
                write!(
                    f,
                    "delay_ms must be finite and within 0.0..=500.0, got {ms}"
                )
            }
            EditError::GroupNotFound { id } => write!(f, "no group with id `{id}`"),
            EditError::GroupDirectionMismatch {
                group_id,
                device_id,
            } => write!(
                f,
                "device `{device_id}` cannot belong to group `{group_id}` due to direction mismatch"
            ),
            EditError::OutputGroupOnlyOperation { id } => {
                write!(f, "group `{id}` is not an output group")
            }
            EditError::InputGroupOnlyOperation { id } => {
                write!(
                    f,
                    "group `{id}` is an output group and does not support solo"
                )
            }
            EditError::MemberAlreadyInGroup {
                group_id,
                member_id,
            } => write!(
                f,
                "device `{member_id}` is already a member of group `{group_id}`"
            ),
            EditError::MemberNotInGroup {
                group_id,
                member_id,
            } => write!(
                f,
                "device `{member_id}` is not a member of group `{group_id}`"
            ),
            EditError::SendNotFound {
                input_id,
                output_id,
            } => write!(f, "no send from `{input_id}` to `{output_id}`"),
            EditError::GraphNodeNotFound { id } => write!(f, "no graph node with id `{id}`"),
            EditError::GraphEdgeNotFound { from, to } => write!(
                f,
                "no graph edge from `{}.{}` to `{}.{}`",
                from.node_id, from.port, to.node_id, to.port
            ),
            EditError::DuckingRuleNotFound { id } => {
                write!(f, "no ducking rule with id `{id}`")
            }
            EditError::SeButtonNotFound { id } => write!(f, "no SE button with id `{id}`"),
            EditError::TrackNotFound { id } => write!(f, "no track with id `{id}`"),
            EditError::EmptyName => write!(f, "name must not be empty"),
            EditError::EmptyAssetPath => write!(f, "asset path must not be empty"),
            EditError::Invalid(error) => write!(f, "invalid configuration: {error}"),
        }
    }
}

impl std::error::Error for EditError {}

impl From<ValidationError> for EditError {
    fn from(error: ValidationError) -> Self {
        EditError::Invalid(error)
    }
}

/// Adds a device with neutral parameters.
/// Fails when the id is empty or already used in the same collection.
pub fn add_device(
    config: &VoxidConfig,
    kind: DeviceKind,
    id: &str,
    name: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    match kind {
        DeviceKind::Input => {
            next.inputs.push(InputDevice::new(id, name));
            if !next.input_order.is_empty()
                && !next.input_order.iter().any(|existing| existing == id)
            {
                next.input_order.push(id.to_string());
            }
            if let Some(ref mut g) = next.graph {
                let node_id = format!("in-{id}");
                if !g.nodes.iter().any(|n| n.id == node_id) {
                    let y = 80.0 + (g.nodes.len() as f32) * 40.0;
                    g.nodes.push(GraphNodeConfig {
                        id: node_id,
                        kind: GraphNodeKind::Input,
                        label: Some(name.to_string()),
                        device_id: Some(id.to_string()),
                        enabled: true,
                        bypass: false,
                        position: NodePosition { x: 80.0, y },
                        params: BTreeMap::new(),
                    });
                }
            }
        }
        DeviceKind::Output => {
            next.outputs.push(OutputDevice::new(id, name));
            if !next.output_order.is_empty()
                && !next.output_order.iter().any(|existing| existing == id)
            {
                next.output_order.push(id.to_string());
            }
            if let Some(ref mut g) = next.graph {
                let node_id = format!("out-{id}");
                if !g.nodes.iter().any(|n| n.id == node_id) {
                    let y = 80.0 + (g.nodes.len() as f32) * 40.0;
                    g.nodes.push(GraphNodeConfig {
                        id: node_id,
                        kind: GraphNodeKind::Output,
                        label: Some(name.to_string()),
                        device_id: Some(id.to_string()),
                        enabled: true,
                        bypass: false,
                        position: NodePosition { x: 560.0, y },
                        params: BTreeMap::new(),
                    });
                }
            }
        }
    }
    validated(next)
}

/// Ensures an input endpoint node `in-{id}` exists in `graph` when absent.
fn ensure_input_graph_node(graph: &mut AudioGraphConfig, id: &str, name: &str) {
    let node_id = format!("in-{id}");
    if !graph.nodes.iter().any(|n| n.id == node_id) {
        let y = 80.0 + (graph.nodes.len() as f32) * 40.0;
        graph.nodes.push(GraphNodeConfig {
            id: node_id,
            kind: GraphNodeKind::Input,
            label: Some(name.to_string()),
            device_id: Some(id.to_string()),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 80.0, y },
            params: BTreeMap::new(),
        });
    }
}

/// Deck whose tracks are played through one shared mixer input (ADR 0223).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TrackDeck {
    Bgm,
    Foley,
}

impl TrackDeck {
    /// Mixer input kind that carries this deck.
    #[must_use]
    pub const fn source_kind(self) -> InputSourceKind {
        match self {
            Self::Bgm => InputSourceKind::BgmDeck,
            Self::Foley => InputSourceKind::FoleyLoops,
        }
    }

    /// The deck a track moves to when it leaves this one.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Bgm => Self::Foley,
            Self::Foley => Self::Bgm,
        }
    }

    const fn default_input(self) -> (&'static str, &'static str) {
        match self {
            Self::Bgm => (BGM_DECK_INPUT_ID, BGM_DECK_INPUT_NAME),
            Self::Foley => (FOLEY_LOOPS_INPUT_ID, FOLEY_LOOPS_INPUT_NAME),
        }
    }

    const fn track_id_prefix(self) -> &'static str {
        match self {
            Self::Bgm => "bgm",
            Self::Foley => "foley",
        }
    }

    /// Tracks registered on this deck.
    #[must_use]
    pub fn tracks(self, config: &VoxidConfig) -> &[AudioTrackConfig] {
        match self {
            Self::Bgm => &config.bgm_deck.tracks,
            Self::Foley => &config.foley_loops.tracks,
        }
    }

    fn tracks_mut(self, config: &mut VoxidConfig) -> &mut Vec<AudioTrackConfig> {
        match self {
            Self::Bgm => &mut config.bgm_deck.tracks,
            Self::Foley => &mut config.foley_loops.tracks,
        }
    }

    fn next_track_id(self, config: &VoxidConfig) -> String {
        let tracks = self.tracks(config);
        let prefix = self.track_id_prefix();
        (tracks.len() + 1..)
            .map(|n| format!("{prefix}-{n}"))
            .find(|id| !tracks.iter().any(|t| t.id == *id))
            .expect("unbounded id sequence")
    }
}

/// Adds the mixer input that carries `deck`. Returns `config` unchanged when it already has one,
/// because a deck never has more than one input (ADR 0223).
pub fn ensure_deck_input(config: &VoxidConfig, deck: TrackDeck) -> Result<VoxidConfig, EditError> {
    if config
        .inputs
        .iter()
        .any(|d| d.source_kind == deck.source_kind())
    {
        return Ok(config.clone());
    }
    let (base_id, name) = deck.default_input();
    let taken = config
        .inputs
        .iter()
        .map(|d| d.id.clone())
        .chain(config.outputs.iter().map(|d| d.id.clone()))
        .collect();
    add_deck_input(config, deck, &unique_id(base_id, &taken), name)
}

/// Adds the mixer input that carries `deck` under a caller-chosen id. Fails validation when the
/// deck already has an input.
pub fn add_deck_input(
    config: &VoxidConfig,
    deck: TrackDeck,
    id: &str,
    name: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = add_device(config, DeviceKind::Input, id, name)?;
    for input in next.inputs.iter_mut().filter(|d| d.id == id) {
        input.source_kind = deck.source_kind();
    }
    validated(next)
}

/// Registers `path` as a track of `deck`, adding the deck's mixer input when it is missing.
/// Returns the new configuration and the track id.
pub fn add_track(
    config: &VoxidConfig,
    deck: TrackDeck,
    name: &str,
    path: &str,
) -> Result<(VoxidConfig, String), EditError> {
    let mut next = ensure_deck_input(config, deck)?;
    let id = deck.next_track_id(&next);
    deck.tracks_mut(&mut next).push(AudioTrackConfig {
        playback_mode: Default::default(),
        id: id.clone(),
        name: name.to_string(),
        path: path.to_string(),
    });
    Ok((validated(next)?, id))
}

/// Changes how the Foley track ends while keeping its identity and audio file (root ADR 0271).
pub fn set_foley_playback_mode(
    config: &VoxidConfig,
    id: &str,
    mode: FoleyPlaybackMode,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let track = next
        .foley_loops
        .tracks
        .iter_mut()
        .find(|track| track.id == id)
        .ok_or_else(|| EditError::TrackNotFound { id: id.to_string() })?;
    track.playback_mode = mode;
    validated(next)
}

fn take_track(
    config: &VoxidConfig,
    deck: TrackDeck,
    id: &str,
) -> Result<(VoxidConfig, AudioTrackConfig), EditError> {
    let mut next = config.clone();
    let tracks = deck.tracks_mut(&mut next);
    let index = tracks
        .iter()
        .position(|t| t.id == id)
        .ok_or_else(|| EditError::TrackNotFound { id: id.to_string() })?;
    let track = tracks.remove(index);
    if deck == TrackDeck::Bgm && next.bgm_deck.active_track_id.as_deref() == Some(id) {
        next.bgm_deck.active_track_id = None;
    }
    Ok((next, track))
}

/// Removes a track from `deck`, clearing `bgm_deck.active_track_id` when it named the track.
/// The deck's mixer input stays (ADR 0215, ADR 0223).
pub fn remove_track(
    config: &VoxidConfig,
    deck: TrackDeck,
    id: &str,
) -> Result<VoxidConfig, EditError> {
    let (next, _) = take_track(config, deck, id)?;
    validated(next)
}

/// Moves a track from `from` to the other deck, adding that deck's mixer input when it is missing.
/// Returns the new configuration and the track id on the destination deck.
pub fn move_track(
    config: &VoxidConfig,
    from: TrackDeck,
    id: &str,
) -> Result<(VoxidConfig, String), EditError> {
    let to = from.other();
    let (next, mut track) = take_track(config, from, id)?;
    let mut next = ensure_deck_input(&next, to)?;
    if to.tracks(&next).iter().any(|t| t.id == track.id) {
        track.id = to.next_track_id(&next);
    }
    track.playback_mode = FoleyPlaybackMode::default();
    let id = track.id.clone();
    to.tracks_mut(&mut next).push(track);
    Ok((validated(next)?, id))
}

/// Points an existing track of `deck` at another file (used to relink a missing file).
pub fn set_track_path(
    config: &VoxidConfig,
    deck: TrackDeck,
    id: &str,
    path: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let track = deck
        .tracks_mut(&mut next)
        .iter_mut()
        .find(|t| t.id == id)
        .ok_or_else(|| EditError::TrackNotFound { id: id.to_string() })?;
    track.path = path.to_string();
    validated(next)
}

/// Adds an `SeQueue` input channel and links it 1:1 to a `SeQueueConfig` (creating the queue if absent) (ADR 0076).
pub fn add_se_queue_input(
    config: &VoxidConfig,
    queue_id: &str,
    queue_name: &str,
    max_queue_len: usize,
) -> Result<VoxidConfig, EditError> {
    if config.outputs.iter().any(|d| d.id == queue_id) {
        return Err(EditError::AmbiguousDevice {
            id: queue_id.to_string(),
        });
    }
    let mut next = config.clone();
    if !next.se_queues.iter().any(|q| q.id == queue_id) {
        next.se_queues.push(SeQueueConfig {
            id: queue_id.to_string(),
            name: queue_name.to_string(),
            max_queue_len,
        });
    }
    let mut dev = InputDevice::new(queue_id, queue_name);
    dev.source_kind = InputSourceKind::SeQueue;
    next.inputs.push(dev);
    if let Some(ref mut g) = next.graph {
        ensure_input_graph_node(g, queue_id, queue_name);
    }
    validated(next)
}

/// Adds an SE pad button configuration and validates queue references and asset path (ADR 0076).
pub fn add_se_button(
    config: &VoxidConfig,
    button: SeButtonConfig,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    next.se_buttons.push(button);
    validated(next)
}

/// Removes an SE pad button by `id`, preserving `se_queues` and `inputs` (ADR 0208).
pub fn remove_se_button(config: &VoxidConfig, id: &str) -> Result<VoxidConfig, EditError> {
    if !config.se_buttons.iter().any(|b| b.id == id) {
        return Err(EditError::SeButtonNotFound { id: id.to_string() });
    }
    let mut next = config.clone();
    next.se_buttons.retain(|b| b.id != id);
    validated(next)
}

/// Removes a device and every send and group membership that refers to it.
pub fn remove_device(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
) -> Result<VoxidConfig, EditError> {
    let kind = resolve_kind(config, kind, id)?;
    let mut next = config.clone();
    match kind {
        DeviceKind::Input => {
            next.inputs.retain(|d| d.id != id);
            next.input_order.retain(|existing| existing != id);
            next.sends.retain(|s| s.input_id != id);
            next.ducking.retain(|r| {
                r.trigger_source_id != id && r.target_id != DuckingTarget::Input(id.to_string())
            });
            if let Some(ref mut g) = next.graph {
                remove_endpoint_nodes_for_device(g, GraphNodeKind::Input, id);
            }
            if matches!(&next.recording.target, crate::config::RecordingTarget::Input { id: t } if t == id)
            {
                next.recording.target = crate::config::RecordingTarget::MonitorOutput;
            }
        }
        DeviceKind::Output => {
            next.outputs.retain(|d| d.id != id);
            next.output_order.retain(|existing| existing != id);
            next.sends.retain(|s| s.output_id != id);
            next.ducking
                .retain(|r| r.target_id != DuckingTarget::OutputBus(id.to_string()));
            if let Some(ref mut g) = next.graph {
                remove_endpoint_nodes_for_device(g, GraphNodeKind::Output, id);
            }
            if matches!(&next.recording.target, crate::config::RecordingTarget::OutputBus { id: t } if t == id)
            {
                next.recording.target = crate::config::RecordingTarget::MonitorOutput;
            }
        }
    }
    let still_referenced =
        next.inputs.iter().any(|d| d.id == id) || next.outputs.iter().any(|d| d.id == id);
    if !still_referenced {
        next.groups
            .iter_mut()
            .for_each(|g| g.member_ids.retain(|m| m != id));
    }
    validated(next)
}

/// Renames an input or output device, trimming leading and trailing whitespace.
/// Returns `EditError::EmptyName` if the trimmed name is empty.
/// When `config.graph` is `Some`, updates the `label` of matching endpoint nodes.
pub fn rename_device(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    new_name: &str,
) -> Result<VoxidConfig, EditError> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(EditError::EmptyName);
    }
    let kind = resolve_kind(config, kind, id)?;
    let mut next = config.clone();
    let endpoint_kind = match kind {
        DeviceKind::Input => {
            next.inputs
                .iter_mut()
                .filter(|d| d.id == id)
                .for_each(|d| d.name = trimmed.to_string());
            GraphNodeKind::Input
        }
        DeviceKind::Output => {
            next.outputs
                .iter_mut()
                .filter(|d| d.id == id)
                .for_each(|d| d.name = trimmed.to_string());
            GraphNodeKind::Output
        }
    };
    if let Some(ref mut g) = next.graph {
        for node in &mut g.nodes {
            if node.kind == endpoint_kind && node.device_id.as_deref() == Some(id) {
                node.label = Some(trimmed.to_string());
            }
        }
    }
    validated(next)
}

/// Enables or disables a device.
pub fn set_enabled(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    enabled: bool,
) -> Result<VoxidConfig, EditError> {
    update_device(
        config,
        kind,
        id,
        |d| d.enabled = enabled,
        |d| d.enabled = enabled,
    )
}

/// Sets the gain of a device in dB. The value must be finite.
pub fn set_gain(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    db: f32,
) -> Result<VoxidConfig, EditError> {
    if !db.is_finite() {
        return Err(EditError::InvalidGain { db });
    }
    update_device(config, kind, id, |d| d.gain_db = db, |d| d.gain_db = db)
}

/// Mutes or unmutes a device.
pub fn set_mute(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    muted: bool,
) -> Result<VoxidConfig, EditError> {
    update_device(config, kind, id, |d| d.mute = muted, |d| d.mute = muted)
}

/// Sets the stereo pan of an input device (`-1.0..=1.0`).
pub fn set_input_pan(config: &VoxidConfig, id: &str, pan: f32) -> Result<VoxidConfig, EditError> {
    if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
        return Err(EditError::InvalidPan { pan });
    }
    update_input_only(config, id, |d| d.pan = pan)
}

/// Sets the solo monitor mode of an input device.
pub fn set_input_solo(
    config: &VoxidConfig,
    id: &str,
    solo: InputSoloMode,
) -> Result<VoxidConfig, EditError> {
    update_input_only(config, id, |d| d.solo = solo)
}

/// Sets phase inversion of an input device.
pub fn set_input_phase(
    config: &VoxidConfig,
    id: &str,
    phase_invert: bool,
) -> Result<VoxidConfig, EditError> {
    update_input_only(config, id, |d| d.phase_invert = phase_invert)
}

/// Sets delay compensation in milliseconds of an input device (`0.0..=500.0`).
pub fn set_input_delay(
    config: &VoxidConfig,
    id: &str,
    delay_ms: f32,
) -> Result<VoxidConfig, EditError> {
    if !delay_ms.is_finite() || !(0.0..=500.0).contains(&delay_ms) {
        return Err(EditError::InvalidDelayMs { ms: delay_ms });
    }
    update_input_only(config, id, |d| d.delay_ms = delay_ms)
}

/// Sets voice conversion bypass of an input device.
pub fn set_input_bypass(
    config: &VoxidConfig,
    id: &str,
    bypass: bool,
) -> Result<VoxidConfig, EditError> {
    update_input_only(config, id, |d| d.bypass = bypass)
}

/// Sets the mono/stereo channel routing mode of an input device (ADR 0077).
pub fn set_input_channel_mode(
    config: &VoxidConfig,
    id: &str,
    channel_mode: InputChannelMode,
) -> Result<VoxidConfig, EditError> {
    update_input_only(config, id, |d| d.channel_mode = channel_mode)
}

/// Creates a new channel group with neutral parameters.
pub fn create_group(
    config: &VoxidConfig,
    id: &str,
    name: &str,
    kind: GroupKind,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    next.groups.push(ChannelGroup::new(id, name, kind));
    validated(next)
}

/// Deletes an existing channel group.
pub fn delete_group(config: &VoxidConfig, id: &str) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let before = next.groups.len();
    next.groups.retain(|g| g.id != id);
    if next.groups.len() == before {
        return Err(EditError::GroupNotFound { id: id.to_string() });
    }
    validated(next)
}

/// Adds a device member to a channel group.
pub fn add_group_member(
    config: &VoxidConfig,
    group_id: &str,
    member_id: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let group_is_output = next
        .groups
        .iter()
        .find(|g| g.id == group_id)
        .ok_or_else(|| EditError::GroupNotFound {
            id: group_id.to_string(),
        })?
        .kind
        .is_output();
    if let Ok(device_kind) = resolve_kind(config, None, member_id)
        && (device_kind == DeviceKind::Output) != group_is_output
    {
        return Err(EditError::GroupDirectionMismatch {
            group_id: group_id.to_string(),
            device_id: member_id.to_string(),
        });
    }
    let group = next
        .groups
        .iter_mut()
        .find(|g| g.id == group_id)
        .ok_or_else(|| EditError::GroupNotFound {
            id: group_id.to_string(),
        })?;
    if group.member_ids.iter().any(|m| m == member_id) {
        return Err(EditError::MemberAlreadyInGroup {
            group_id: group_id.to_string(),
            member_id: member_id.to_string(),
        });
    }
    group.member_ids.push(member_id.to_string());
    validated(next)
}

/// Removes a device member from a channel group.
pub fn remove_group_member(
    config: &VoxidConfig,
    group_id: &str,
    member_id: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let group = next
        .groups
        .iter_mut()
        .find(|g| g.id == group_id)
        .ok_or_else(|| EditError::GroupNotFound {
            id: group_id.to_string(),
        })?;
    let before = group.member_ids.len();
    group.member_ids.retain(|m| m != member_id);
    if group.member_ids.len() == before {
        return Err(EditError::MemberNotInGroup {
            group_id: group_id.to_string(),
            member_id: member_id.to_string(),
        });
    }
    validated(next)
}

/// Renames a channel group, trimming leading and trailing whitespace.
/// Returns `EditError::EmptyName` if the trimmed name is empty.
pub fn rename_group(
    config: &VoxidConfig,
    id: &str,
    new_name: &str,
) -> Result<VoxidConfig, EditError> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(EditError::EmptyName);
    }
    update_group(config, id, |g| g.name = trimmed.to_string())
}

/// Assigns a device to the specified group, or removes it from all groups when `group_id` is `None`.
/// Moving from another group removes the previous membership atomically.
pub fn assign_device_group(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    device_id: &str,
    group_id: Option<&str>,
) -> Result<VoxidConfig, EditError> {
    let resolved_kind = resolve_kind(config, kind, device_id)?;
    let is_output_device = resolved_kind == DeviceKind::Output;
    if let Some(gid) = group_id {
        let Some(target_group) = config.groups.iter().find(|g| g.id == gid) else {
            return Err(EditError::GroupNotFound {
                id: gid.to_string(),
            });
        };
        if target_group.kind.is_output() != is_output_device {
            return Err(EditError::GroupDirectionMismatch {
                group_id: gid.to_string(),
                device_id: device_id.to_string(),
            });
        }
    }
    let mut next = config.clone();
    for group in &mut next.groups {
        if group.kind.is_output() == is_output_device {
            group.member_ids.retain(|m| m != device_id);
        }
    }
    if let Some(gid) = group_id
        && let Some(group) = next.groups.iter_mut().find(|g| g.id == gid)
    {
        group.member_ids.push(device_id.to_string());
    }
    validated(next)
}

/// Target placement when reordering a channel in the sidebar display list (ADR 0078, ADR 0099).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelReorderTarget {
    /// Move to the very top of the direction's list (display index 0).
    Top,
    /// Move to the end of the direction's list.
    Bottom,
    /// Insert immediately before the channel with the given device `id`.
    Before(String),
    /// Insert immediately after the channel with the given device `id`.
    After(String),
}

/// Backward-compatible alias for [`ChannelReorderTarget`] (ADR 0078, ADR 0099).
pub type InputReorderTarget = ChannelReorderTarget;

fn ensure_channel_device(
    config: &VoxidConfig,
    direction: DeviceKind,
    id: &str,
) -> Result<(), EditError> {
    match direction {
        DeviceKind::Input => {
            if config.inputs.iter().any(|d| d.id == id) {
                return Ok(());
            }
            if config.outputs.iter().any(|d| d.id == id) {
                return Err(EditError::InputOnlyOperation { id: id.to_string() });
            }
        }
        DeviceKind::Output => {
            if config.outputs.iter().any(|d| d.id == id) {
                return Ok(());
            }
            if config.inputs.iter().any(|d| d.id == id) {
                return Err(EditError::OutputOnlyOperation { id: id.to_string() });
            }
        }
    }
    Err(EditError::DeviceNotFound {
        kind: Some(direction),
        id: id.to_string(),
    })
}

/// Reorders a channel's UI display position (`input_order` or `output_order`) and
/// optionally updates its group membership atomically (ADR 0078, ADR 0099).
pub fn reorder_channel_and_group(
    config: &VoxidConfig,
    direction: DeviceKind,
    source_id: &str,
    target: &ChannelReorderTarget,
    target_group_id: Option<Option<&str>>,
) -> Result<VoxidConfig, EditError> {
    ensure_channel_device(config, direction, source_id)?;
    if let ChannelReorderTarget::Before(anchor_id) | ChannelReorderTarget::After(anchor_id) = target
    {
        ensure_channel_device(config, direction, anchor_id)?;
    }
    let is_output = direction == DeviceKind::Output;
    if let Some(Some(gid)) = target_group_id {
        let Some(target_group) = config.groups.iter().find(|g| g.id == gid) else {
            return Err(EditError::GroupNotFound {
                id: gid.to_string(),
            });
        };
        if target_group.kind.is_output() != is_output {
            return Err(EditError::GroupDirectionMismatch {
                group_id: gid.to_string(),
                device_id: source_id.to_string(),
            });
        }
    }

    let (prev_order, prev_explicit_empty) = match direction {
        DeviceKind::Input => (
            config.effective_input_order(),
            config.input_order.is_empty(),
        ),
        DeviceKind::Output => (
            config.effective_output_order(),
            config.output_order.is_empty(),
        ),
    };
    let mut order = prev_order.clone();
    let is_self_anchor = matches!(
        target,
        ChannelReorderTarget::Before(anchor_id) | ChannelReorderTarget::After(anchor_id)
            if anchor_id == source_id
    );
    if !is_self_anchor {
        order.retain(|id| id != source_id);
        match target {
            ChannelReorderTarget::Top => order.insert(0, source_id.to_string()),
            ChannelReorderTarget::Bottom => order.push(source_id.to_string()),
            ChannelReorderTarget::Before(anchor_id) => {
                let pos = order.iter().position(|id| id == anchor_id).unwrap_or(0);
                order.insert(pos, source_id.to_string());
            }
            ChannelReorderTarget::After(anchor_id) => {
                let pos = order
                    .iter()
                    .position(|id| id == anchor_id)
                    .map_or(order.len(), |i| i + 1);
                order.insert(pos, source_id.to_string());
            }
        }
    }

    let mut next = config.clone();
    if order != prev_order || !prev_explicit_empty {
        match direction {
            DeviceKind::Input => next.input_order = order,
            DeviceKind::Output => next.output_order = order,
        }
    }

    if let Some(group_opt) = target_group_id {
        for group in &mut next.groups {
            if group.kind.is_output() == is_output {
                group.member_ids.retain(|m| m != source_id);
            }
        }
        if let Some(gid) = group_opt
            && let Some(group) = next.groups.iter_mut().find(|g| g.id == gid)
        {
            group.member_ids.push(source_id.to_string());
        }
    }

    validated(next)
}

/// Reorders an input channel's UI display position (`input_order`) and optionally
/// updates its group membership atomically (ADR 0078).
pub fn reorder_input_and_group(
    config: &VoxidConfig,
    source_id: &str,
    target: &InputReorderTarget,
    target_group_id: Option<Option<&str>>,
) -> Result<VoxidConfig, EditError> {
    reorder_channel_and_group(
        config,
        DeviceKind::Input,
        source_id,
        target,
        target_group_id,
    )
}

/// Enables or disables a channel group.
pub fn set_group_enabled(
    config: &VoxidConfig,
    id: &str,
    enabled: bool,
) -> Result<VoxidConfig, EditError> {
    update_group(config, id, |g| g.enabled = enabled)
}

/// Sets the master gain of a channel group in dB. The value must be finite.
pub fn set_group_gain(config: &VoxidConfig, id: &str, db: f32) -> Result<VoxidConfig, EditError> {
    if !db.is_finite() {
        return Err(EditError::InvalidGain { db });
    }
    update_group(config, id, |g| g.gain_db = db)
}

/// Enables or disables solo on an input channel group.
pub fn set_group_solo(
    config: &VoxidConfig,
    id: &str,
    solo: bool,
) -> Result<VoxidConfig, EditError> {
    let target = config
        .groups
        .iter()
        .find(|g| g.id == id)
        .ok_or_else(|| EditError::GroupNotFound { id: id.to_string() })?;
    if target.kind.is_output() {
        return Err(EditError::InputGroupOnlyOperation { id: id.to_string() });
    }
    update_group(config, id, |g| g.solo = solo)
}

/// Enables or disables monitor routing on an output channel group.
pub fn set_group_monitor(
    config: &VoxidConfig,
    id: &str,
    monitor: bool,
) -> Result<VoxidConfig, EditError> {
    let target = config
        .groups
        .iter()
        .find(|g| g.id == id)
        .ok_or_else(|| EditError::GroupNotFound { id: id.to_string() })?;
    if !target.kind.is_output() {
        return Err(EditError::OutputGroupOnlyOperation { id: id.to_string() });
    }
    update_group(config, id, |g| g.monitor = monitor)
}

/// Creates or updates a send from an input to an output bus.
/// When `tap` is `None`, preserves the existing tap or defaults to `PostFader` for new sends.
pub fn set_send(
    config: &VoxidConfig,
    input_id: &str,
    output_id: &str,
    level_db: f32,
    tap: Option<SendTap>,
) -> Result<VoxidConfig, EditError> {
    if !level_db.is_finite() {
        return Err(EditError::InvalidGain { db: level_db });
    }
    let mut next = config.clone();
    put_send(&mut next, input_id, output_id, level_db, tap);
    validated(next)
}

/// Same as [`set_send`], in place and without validation.
pub(crate) fn put_send(
    config: &mut VoxidConfig,
    input_id: &str,
    output_id: &str,
    level_db: f32,
    tap: Option<SendTap>,
) {
    if let Some(existing) = config
        .sends
        .iter_mut()
        .find(|s| s.input_id == input_id && s.output_id == output_id)
    {
        existing.level_db = level_db;
        existing.enabled = true;
        if let Some(tap) = tap {
            existing.tap = tap;
        }
    } else {
        config.sends.push(MixerSend {
            input_id: input_id.to_string(),
            output_id: output_id.to_string(),
            level_db,
            tap: tap.unwrap_or(SendTap::PostFader),
            enabled: true,
        });
    }
}

/// Removes a send between an input and an output bus.
pub fn remove_send(
    config: &VoxidConfig,
    input_id: &str,
    output_id: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let before = next.sends.len();
    next.sends
        .retain(|s| !(s.input_id == input_id && s.output_id == output_id));
    if next.sends.len() == before {
        return Err(EditError::SendNotFound {
            input_id: input_id.to_string(),
            output_id: output_id.to_string(),
        });
    }
    validated(next)
}

/// Sets the master gain of an output bus in dB. The value must be finite.
pub fn set_bus_gain(config: &VoxidConfig, id: &str, db: f32) -> Result<VoxidConfig, EditError> {
    if !db.is_finite() {
        return Err(EditError::InvalidGain { db });
    }
    update_device(
        config,
        Some(DeviceKind::Output),
        id,
        |_| {},
        |o| o.gain_db = db,
    )
}

/// Mutes or unmutes an output bus.
pub fn set_bus_mute(config: &VoxidConfig, id: &str, muted: bool) -> Result<VoxidConfig, EditError> {
    update_device(
        config,
        Some(DeviceKind::Output),
        id,
        |_| {},
        |o| o.mute = muted,
    )
}

/// Captures the current mixer state as a validated [`MixerSnapshot`].
pub fn capture_snapshot(
    config: &VoxidConfig,
    id: &str,
    name: &str,
) -> Result<MixerSnapshot, EditError> {
    let snapshot = MixerSnapshot {
        schema_version: config.schema_version,
        id: id.to_string(),
        name: name.to_string(),
        inputs: config.inputs.clone(),
        outputs: config.outputs.clone(),
        groups: config.groups.clone(),
        sends: config.sends.clone(),
    }
    .normalized();
    snapshot.validate()?;
    Ok(snapshot)
}

/// Replaces the mixer state (inputs, outputs, groups, and sends) with a
/// snapshot and records it as `active_snapshot`.
pub fn apply_snapshot(
    config: &VoxidConfig,
    snapshot: &MixerSnapshot,
) -> Result<VoxidConfig, EditError> {
    snapshot.validate()?;
    validated(VoxidConfig {
        active_snapshot: Some(snapshot.id.clone()),
        inputs: snapshot.inputs.clone(),
        outputs: snapshot.outputs.clone(),
        groups: snapshot.groups.clone(),
        sends: snapshot.sends.clone(),
        ..config.clone()
    })
}

/// Optional parameter updates for an existing [`SidechainDuckingConfig`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DuckingRuleUpdate {
    pub trigger_source_id: Option<String>,
    pub target_id: Option<DuckingTarget>,
    pub enabled: Option<bool>,
    pub threshold_db: Option<f32>,
    pub range_db: Option<f32>,
    pub ratio: Option<f32>,
    pub attack_ms: Option<f32>,
    pub hold_ms: Option<f32>,
    pub release_ms: Option<f32>,
}

/// Adds a new sidechain ducking rule after validating all invariants.
pub fn add_ducking_rule(
    config: &VoxidConfig,
    rule: SidechainDuckingConfig,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    next.ducking.push(rule);
    validated(next)
}

/// Updates parameters of an existing sidechain ducking rule.
pub fn set_ducking_rule(
    config: &VoxidConfig,
    id: &str,
    update: DuckingRuleUpdate,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let rule = next
        .ducking
        .iter_mut()
        .find(|r| r.id == id)
        .ok_or_else(|| EditError::DuckingRuleNotFound { id: id.to_string() })?;
    if let Some(trigger) = update.trigger_source_id {
        rule.trigger_source_id = trigger;
    }
    if let Some(target) = update.target_id {
        rule.target_id = target;
    }
    if let Some(enabled) = update.enabled {
        rule.enabled = enabled;
    }
    if let Some(v) = update.threshold_db {
        rule.threshold_db = v;
    }
    if let Some(v) = update.range_db {
        rule.range_db = v;
    }
    if let Some(v) = update.ratio {
        rule.ratio = v;
    }
    if let Some(v) = update.attack_ms {
        rule.attack_ms = v;
    }
    if let Some(v) = update.hold_ms {
        rule.hold_ms = v;
    }
    if let Some(v) = update.release_ms {
        rule.release_ms = v;
    }
    validated(next)
}

/// Enables or disables a sidechain ducking rule by id.
pub fn set_ducking_rule_enabled(
    config: &VoxidConfig,
    id: &str,
    enabled: bool,
) -> Result<VoxidConfig, EditError> {
    set_ducking_rule(
        config,
        id,
        DuckingRuleUpdate {
            enabled: Some(enabled),
            ..Default::default()
        },
    )
}

/// Removes a sidechain ducking rule by id.
pub fn remove_ducking_rule(config: &VoxidConfig, id: &str) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let before = next.ducking.len();
    next.ducking.retain(|r| r.id != id);
    if next.ducking.len() == before {
        return Err(EditError::DuckingRuleNotFound { id: id.to_string() });
    }
    validated(next)
}

fn validated(config: VoxidConfig) -> Result<VoxidConfig, EditError> {
    config.validate()?;
    Ok(config.normalized())
}

/// Finds which collection holds `id`, honoring an explicit `kind`.
fn resolve_kind(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
) -> Result<DeviceKind, EditError> {
    let in_inputs = config.inputs.iter().any(|d| d.id == id);
    let in_outputs = config.outputs.iter().any(|d| d.id == id);
    match (kind, in_inputs, in_outputs) {
        (Some(DeviceKind::Input), true, _) => Ok(DeviceKind::Input),
        (Some(DeviceKind::Output), _, true) => Ok(DeviceKind::Output),
        (None, true, false) => Ok(DeviceKind::Input),
        (None, false, true) => Ok(DeviceKind::Output),
        (None, true, true) => Err(EditError::AmbiguousDevice { id: id.to_string() }),
        _ => Err(EditError::DeviceNotFound {
            kind,
            id: id.to_string(),
        }),
    }
}

fn update_device(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    on_input: impl Fn(&mut InputDevice),
    on_output: impl Fn(&mut OutputDevice),
) -> Result<VoxidConfig, EditError> {
    let kind = resolve_kind(config, kind, id)?;
    let mut next = config.clone();
    match kind {
        DeviceKind::Input => next
            .inputs
            .iter_mut()
            .filter(|d| d.id == id)
            .for_each(on_input),
        DeviceKind::Output => next
            .outputs
            .iter_mut()
            .filter(|d| d.id == id)
            .for_each(on_output),
    }
    validated(next)
}

fn update_input_only(
    config: &VoxidConfig,
    id: &str,
    on_input: impl Fn(&mut InputDevice),
) -> Result<VoxidConfig, EditError> {
    let in_inputs = config.inputs.iter().any(|d| d.id == id);
    if !in_inputs {
        if config.outputs.iter().any(|d| d.id == id) {
            return Err(EditError::InputOnlyOperation { id: id.to_string() });
        }
        return Err(EditError::DeviceNotFound {
            kind: Some(DeviceKind::Input),
            id: id.to_string(),
        });
    }
    let mut next = config.clone();
    next.inputs
        .iter_mut()
        .filter(|d| d.id == id)
        .for_each(on_input);
    validated(next)
}

fn update_group(
    config: &VoxidConfig,
    id: &str,
    on_group: impl Fn(&mut ChannelGroup),
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let group = next
        .groups
        .iter_mut()
        .find(|g| g.id == id)
        .ok_or_else(|| EditError::GroupNotFound { id: id.to_string() })?;
    on_group(group);
    validated(next)
}

fn remove_endpoint_nodes_for_device(
    graph: &mut AudioGraphConfig,
    kind: GraphNodeKind,
    device_id: &str,
) {
    let removed_ids: Vec<String> = graph
        .nodes
        .iter()
        .filter(|n| n.kind == kind && n.device_id.as_deref() == Some(device_id))
        .map(|n| n.id.clone())
        .collect();
    if removed_ids.is_empty() {
        return;
    }
    graph.nodes.retain(|n| !removed_ids.contains(&n.id));
    graph
        .edges
        .retain(|e| !removed_ids.contains(&e.from.node_id) && !removed_ids.contains(&e.to.node_id));
}

/// Returns a mutable-ready `AudioGraphConfig`, materializing from legacy `sends` if `None`.
fn materialize_graph(config: &VoxidConfig) -> AudioGraphConfig {
    config
        .graph
        .clone()
        .unwrap_or_else(|| AudioGraphConfig::from_legacy_sends(config))
}

/// Adds a node to `config.graph` (materializing from legacy `sends` if `None`) and validates.
pub fn add_graph_node(
    config: &VoxidConfig,
    node: GraphNodeConfig,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let mut graph = materialize_graph(&next);
    graph.nodes.push(node);
    next.graph = Some(graph);
    validated(next)
}

/// Removes a node and all incident edges from `config.graph`.
pub fn remove_graph_node(config: &VoxidConfig, node_id: &str) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let mut graph = materialize_graph(&next);
    let before = graph.nodes.len();
    graph.nodes.retain(|n| n.id != node_id);
    if graph.nodes.len() == before {
        return Err(EditError::GraphNodeNotFound {
            id: node_id.to_string(),
        });
    }
    graph
        .edges
        .retain(|e| e.from.node_id != node_id && e.to.node_id != node_id);
    for group in &mut graph.node_groups {
        group.node_ids.retain(|id| id != node_id);
    }
    next.graph = Some(graph);
    validated(next)
}

/// Adds a directed edge to `config.graph` (materializing from legacy `sends` if `None`) and validates.
pub fn add_graph_edge(
    config: &VoxidConfig,
    edge: GraphEdgeConfig,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let mut graph = materialize_graph(&next);
    graph.edges.push(edge);
    next.graph = Some(graph);
    validated(next)
}

/// Removes a directed edge from `config.graph`.
pub fn remove_graph_edge(
    config: &VoxidConfig,
    from: &GraphPortRef,
    to: &GraphPortRef,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let mut graph = materialize_graph(&next);
    let before = graph.edges.len();
    graph.edges.retain(|e| &e.from != from || &e.to != to);
    if graph.edges.len() == before {
        return Err(EditError::GraphEdgeNotFound {
            from: from.clone(),
            to: to.clone(),
        });
    }
    next.graph = Some(graph);
    validated(next)
}

/// Updates a node's 2D canvas position.
pub fn move_graph_node(
    config: &VoxidConfig,
    node_id: &str,
    position: NodePosition,
) -> Result<VoxidConfig, EditError> {
    update_graph_node(config, node_id, |n| n.position = position)
}

/// Updates a node's `enabled` state and synchronizes matching endpoint nodes and devices (ADR 0109).
pub fn set_graph_node_enabled(
    config: &VoxidConfig,
    node_id: &str,
    enabled: bool,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let mut graph = materialize_graph(&next);
    let target = graph
        .nodes
        .iter()
        .find(|n| n.id == node_id)
        .ok_or_else(|| EditError::GraphNodeNotFound {
            id: node_id.to_string(),
        })?;
    let target_kind = target.kind;
    let target_device_id = target.device_id.clone();

    match (target_kind, target_device_id.as_deref()) {
        (GraphNodeKind::Input, Some(dev_id)) => {
            for node in &mut graph.nodes {
                if node.kind == GraphNodeKind::Input && node.device_id.as_deref() == Some(dev_id) {
                    node.enabled = enabled;
                }
            }
            for input in &mut next.inputs {
                if input.id == dev_id {
                    input.enabled = enabled;
                }
            }
        }
        (GraphNodeKind::Output, Some(dev_id)) => {
            for node in &mut graph.nodes {
                if node.kind == GraphNodeKind::Output && node.device_id.as_deref() == Some(dev_id) {
                    node.enabled = enabled;
                }
            }
            for output in &mut next.outputs {
                if output.id == dev_id {
                    output.enabled = enabled;
                }
            }
        }
        _ => {
            if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == node_id) {
                node.enabled = enabled;
            }
        }
    }

    next.graph = Some(graph);
    validated(next)
}

/// Updates a node's `bypass` state.
pub fn set_graph_node_bypass(
    config: &VoxidConfig,
    node_id: &str,
    bypass: bool,
) -> Result<VoxidConfig, EditError> {
    update_graph_node(config, node_id, |n| n.bypass = bypass)
}

/// Updates or inserts a parameter in a node's `params` map and validates.
pub fn set_graph_node_param(
    config: &VoxidConfig,
    node_id: &str,
    key: &str,
    value: toml::Value,
) -> Result<VoxidConfig, EditError> {
    update_graph_node(config, node_id, |n| {
        n.params.insert(key.to_string(), value.clone());
    })
}

fn update_graph_node(
    config: &VoxidConfig,
    node_id: &str,
    on_node: impl Fn(&mut GraphNodeConfig),
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let mut graph = materialize_graph(&next);
    let node = graph
        .nodes
        .iter_mut()
        .find(|n| n.id == node_id)
        .ok_or_else(|| EditError::GraphNodeNotFound {
            id: node_id.to_string(),
        })?;
    on_node(node);
    next.graph = Some(graph);
    validated(next)
}

/// Registers or updates a manual audio asset entry in `VoxidConfig::assets` (ADR 0019).
pub fn register_manual_asset(
    config: &VoxidConfig,
    name: &str,
    path: &str,
    category: AudioAssetCategory,
) -> Result<VoxidConfig, EditError> {
    if path.trim().is_empty() {
        return Err(EditError::EmptyAssetPath);
    }
    let norm = normalize_asset_path(path);
    let resolved_name = if name.trim().is_empty() {
        std::path::Path::new(&norm)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Audio Asset")
            .to_string()
    } else {
        name.trim().to_string()
    };

    let mut next = config.clone();
    if let Some(existing) = next
        .assets
        .manual_assets
        .iter_mut()
        .find(|a| normalize_asset_path(&a.path) == norm)
    {
        existing.name = resolved_name;
        existing.path = norm;
        existing.category = category;
    } else {
        next.assets.manual_assets.push(ManualAudioAsset {
            name: resolved_name,
            path: norm,
            category,
        });
    }
    validated(next)
}

fn asset_dirs_for_category_mut(
    asset_dirs: &mut AudioAssetDirsConfig,
    category: AudioAssetCategory,
) -> &mut Vec<String> {
    match category {
        AudioAssetCategory::Bgm => &mut asset_dirs.bgm,
        AudioAssetCategory::Sfx => &mut asset_dirs.sfx,
        AudioAssetCategory::Recorded => &mut asset_dirs.recorded,
    }
}

/// Normalizes, validates, and appends `raw_dir` to `category`'s asset directory list
/// without duplicating already-present normalized paths (ADR 0128).
pub fn add_asset_dir(
    config: &VoxidConfig,
    category: AudioAssetCategory,
    raw_dir: &str,
) -> Result<VoxidConfig, EditError> {
    let norm = normalize_and_validate_asset_dir(raw_dir).map_err(|reason| {
        EditError::Invalid(ValidationError::InvalidAssetDir {
            category,
            reason: reason.to_string(),
        })
    })?;
    let mut next = config.clone();
    let dirs = asset_dirs_for_category_mut(&mut next.assets.asset_dirs, category);
    let already_present = dirs.iter().any(|existing| {
        normalize_and_validate_asset_dir(existing).map_or_else(|_| existing == &norm, |n| n == norm)
    });
    if !already_present {
        dirs.push(norm);
    }
    validated(next)
}

/// Removes `dir` from `category`'s asset directory list while preserving the order of
/// remaining entries and leaving other categories untouched (ADR 0128).
pub fn remove_asset_dir(
    config: &VoxidConfig,
    category: AudioAssetCategory,
    dir: &str,
) -> Result<VoxidConfig, EditError> {
    let target_norm = normalize_and_validate_asset_dir(dir).ok();
    let mut next = config.clone();
    let dirs = asset_dirs_for_category_mut(&mut next.assets.asset_dirs, category);
    dirs.retain(|existing| {
        if existing == dir {
            return false;
        }
        if let Some(ref norm) = target_norm
            && let Ok(existing_norm) = normalize_and_validate_asset_dir(existing)
        {
            return &existing_norm != norm;
        }
        true
    });
    validated(next)
}

/// Removes a manual audio asset entry matching `path` from `VoxidConfig::assets` (ADR 0019).
pub fn unregister_manual_asset(config: &VoxidConfig, path: &str) -> Result<VoxidConfig, EditError> {
    if path.trim().is_empty() {
        return Err(EditError::EmptyAssetPath);
    }
    let norm = normalize_asset_path(path);
    let mut next = config.clone();
    next.assets
        .manual_assets
        .retain(|a| normalize_asset_path(&a.path) != norm && a.path.trim() != path.trim());
    validated(next)
}

/// Purely updates `VoxidConfig::active_profile` and validates the result (ADR 0038).
pub fn set_active_profile(
    config: &VoxidConfig,
    profile_id: Option<&str>,
) -> Result<VoxidConfig, EditError> {
    if let Some(id) = profile_id
        && !is_valid_profile_id(id)
    {
        return Err(EditError::Invalid(ValidationError::InvalidProfileId {
            id: id.to_string(),
        }));
    }
    let mut next = config.clone();
    next.active_profile = profile_id.map(str::to_string);
    validated(next)
}

fn write_voice_profile_dsp_params(
    params: &mut BTreeMap<String, toml::Value>,
    profile: &VoiceProfileConfig,
) {
    params.insert(
        "voice_tuning_mode".to_string(),
        toml::Value::Float(profile.mode.to_param_f32() as f64),
    );
    params.insert(
        "latency_mode".to_string(),
        toml::Value::String(profile.params.latency_mode.as_str().to_string()),
    );
    params.insert(
        "pitch_semitones".to_string(),
        toml::Value::Float(f64::from(profile.params.pitch_semitones)),
    );
    params.insert(
        "formant_shift_st".to_string(),
        toml::Value::Float(f64::from(profile.params.formant_shift_st)),
    );
    params.insert(
        "stereo_width_pct".to_string(),
        toml::Value::Float(f64::from(profile.params.stereo_width_pct)),
    );
    params.insert(
        "mix_pct".to_string(),
        toml::Value::Float(f64::from(profile.params.mix_pct)),
    );
    params.insert(
        "breathiness_pct".to_string(),
        toml::Value::Float(f64::from(profile.params.breathiness_pct)),
    );
    params.insert(
        "spectral_tilt_db".to_string(),
        toml::Value::Float(f64::from(profile.params.spectral_tilt_db)),
    );
    if let Some(target_f0) = profile.target_f0_hz {
        params.insert(
            "target_f0_hz".to_string(),
            toml::Value::Float(f64::from(target_f0)),
        );
    }
    if let Some(baseline) = profile.baseline {
        params.insert(
            "baseline_f0_hz".to_string(),
            toml::Value::Float(f64::from(baseline.f0_median_hz)),
        );
    }
}

/// Populates a `VoiceProfile` node's `params` map with `profile_id`,
/// `profile_name`, and synchronized DSP parameters (ADR 0122).
pub fn populate_voice_profile_node_params(
    params: &mut BTreeMap<String, toml::Value>,
    profile: &VoiceProfileConfig,
) {
    params.insert(
        "profile_id".to_string(),
        toml::Value::String(profile.id.clone()),
    );
    params.insert(
        "profile_name".to_string(),
        toml::Value::String(profile.name.clone()),
    );
    if profile.target_f0_hz.is_none() {
        params.remove("target_f0_hz");
    }
    if profile.baseline.is_none() {
        params.remove("baseline_f0_hz");
    }
    write_voice_profile_dsp_params(params, profile);
}

/// Applies a validated [`VoiceProfileConfig`] to `VoxidConfig`, updating `active_profile`
/// and synchronizing any `VoiceConversion` nodes in `config.graph` (ADR 0038).
pub fn apply_voice_profile_to_config(
    config: &VoxidConfig,
    profile: &VoiceProfileConfig,
) -> Result<VoxidConfig, EditError> {
    profile.validate().map_err(EditError::Invalid)?;
    let mut next = config.clone();
    next.active_profile = Some(profile.id.clone());
    if let Some(ref mut graph) = next.graph {
        for node in &mut graph.nodes {
            if node.kind == GraphNodeKind::VoiceConversion {
                write_voice_profile_dsp_params(&mut node.params, profile);
            }
        }
    }
    validated(next)
}

/// Applies a validated [`VoiceProfileConfig`] to a single `VoiceProfile` node
/// without modifying `config.active_profile` or other nodes (ADR 0122).
pub fn apply_voice_profile_to_node(
    config: &VoxidConfig,
    node_id: &str,
    profile: &VoiceProfileConfig,
) -> Result<VoxidConfig, EditError> {
    profile.validate().map_err(EditError::Invalid)?;
    let mut next = config.clone();
    let Some(ref mut graph) = next.graph else {
        return Err(EditError::GraphNodeNotFound {
            id: node_id.to_string(),
        });
    };
    let node = graph
        .nodes
        .iter_mut()
        .find(|n| n.id == node_id)
        .ok_or_else(|| EditError::GraphNodeNotFound {
            id: node_id.to_string(),
        })?;
    if node.kind != GraphNodeKind::VoiceProfile {
        return Err(EditError::Invalid(ValidationError::InvalidGraph(
            crate::graph::GraphValidationError::InvalidParameter {
                node_id: node.id.clone(),
                key: "kind".to_string(),
                reason: "expected VoiceProfile node".to_string(),
            },
        )));
    }
    populate_voice_profile_node_params(&mut node.params, profile);
    validated(next)
}

/// Creates and validates a new [`VoiceProfileConfig`] (ADR 0038).
pub fn create_voice_profile(
    id: &str,
    name: Option<&str>,
    mode: VoiceTuningMode,
) -> Result<VoiceProfileConfig, EditError> {
    let resolved_name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(id)
        .to_string();
    let mut profile = VoiceProfileConfig::new(id, resolved_name);
    profile.mode = mode;
    profile.validate().map_err(EditError::Invalid)?;
    Ok(profile)
}

/// Creates a validated [`VoiceProfileConfig`] initialized from a built-in preset (ADR 0069).
pub fn create_voice_profile_from_preset(
    preset: BuiltInVoicePreset,
    id_override: Option<&str>,
    name_override: Option<&str>,
) -> Result<VoiceProfileConfig, EditError> {
    let mut profile = preset.to_profile_config();
    if let Some(id) = id_override {
        profile.id = id.to_string();
    }
    if let Some(name) = name_override.map(str::trim).filter(|s| !s.is_empty()) {
        profile.name = name.to_string();
    }
    profile.validate().map_err(EditError::Invalid)?;
    Ok(profile)
}

/// Returns an updated, validated [`VoiceProfileConfig`] without mutating the input (ADR 0038).
pub fn update_voice_profile_params(
    profile: &VoiceProfileConfig,
    mode: Option<VoiceTuningMode>,
    pitch_semitones: Option<f32>,
    formant_shift_st: Option<f32>,
    stereo_width_pct: Option<f32>,
    mix_pct: Option<f32>,
) -> Result<VoiceProfileConfig, EditError> {
    update_voice_profile_params_extended(
        profile,
        mode,
        pitch_semitones,
        formant_shift_st,
        stereo_width_pct,
        mix_pct,
        None,
        None,
    )
}

/// Returns an updated, validated [`VoiceProfileConfig`] including expression parameters without mutating the input (ADR 0085).
#[allow(clippy::too_many_arguments)]
pub fn update_voice_profile_params_extended(
    profile: &VoiceProfileConfig,
    mode: Option<VoiceTuningMode>,
    pitch_semitones: Option<f32>,
    formant_shift_st: Option<f32>,
    stereo_width_pct: Option<f32>,
    mix_pct: Option<f32>,
    breathiness_pct: Option<f32>,
    spectral_tilt_db: Option<f32>,
) -> Result<VoiceProfileConfig, EditError> {
    let mut next = profile.clone();
    if let Some(m) = mode {
        next.mode = m;
    }
    if let Some(p) = pitch_semitones {
        next.params.pitch_semitones = p;
    }
    if let Some(f) = formant_shift_st {
        next.params.formant_shift_st = f;
    }
    if let Some(w) = stereo_width_pct {
        next.params.stereo_width_pct = w;
    }
    if let Some(mx) = mix_pct {
        next.params.mix_pct = mx;
    }
    if let Some(b) = breathiness_pct {
        next.params.breathiness_pct = b;
    }
    if let Some(t) = spectral_tilt_db {
        next.params.spectral_tilt_db = t;
    }
    next.validate().map_err(EditError::Invalid)?;
    Ok(next)
}

/// Renames a [`VoiceProfileConfig`] and validates it (ADR 0038).
pub fn rename_voice_profile(
    profile: &VoiceProfileConfig,
    name: &str,
) -> Result<VoiceProfileConfig, EditError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(EditError::EmptyName);
    }
    let mut next = profile.clone();
    next.name = trimmed.to_string();
    next.validate().map_err(EditError::Invalid)?;
    Ok(next)
}

/// Attaches a validated [`SpeakerBaseline`] to a [`VoiceProfileConfig`] (ADR 0038).
pub fn set_voice_profile_baseline(
    profile: &VoiceProfileConfig,
    baseline: SpeakerBaseline,
    target_f0_hz: Option<f32>,
) -> Result<VoiceProfileConfig, EditError> {
    let mut next = profile.clone();
    next.baseline = Some(baseline);
    if let Some(t) = target_f0_hz {
        next.target_f0_hz = Some(t);
    }
    next.validate().map_err(EditError::Invalid)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_node(
        id: &str,
        kind: GraphNodeKind,
        device_id: Option<&str>,
        enabled: bool,
        x: f32,
        y: f32,
    ) -> GraphNodeConfig {
        GraphNodeConfig {
            id: id.to_string(),
            kind,
            label: None,
            device_id: device_id.map(str::to_string),
            enabled,
            bypass: false,
            position: NodePosition { x, y },
            params: BTreeMap::new(),
        }
    }

    fn test_edge(from: &str, to: &str) -> GraphEdgeConfig {
        GraphEdgeConfig {
            from: GraphPortRef {
                node_id: from.to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: to.to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        }
    }

    #[test]
    fn adr0109_i2_edit_set_graph_node_enabled_syncs_device_and_duplicate_endpoints() {
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
        cfg.outputs.push(OutputDevice::new("out-1", "Main"));
        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                test_node("n-in-a", GraphNodeKind::Input, Some("in-1"), true, 0.0, 0.0),
                test_node(
                    "n-in-b",
                    GraphNodeKind::Input,
                    Some("in-1"),
                    true,
                    0.0,
                    120.0,
                ),
                test_node("n-gain", GraphNodeKind::GainPan, None, true, 160.0, 0.0),
                test_node(
                    "n-out-a",
                    GraphNodeKind::Output,
                    Some("out-1"),
                    true,
                    320.0,
                    0.0,
                ),
                test_node(
                    "n-out-b",
                    GraphNodeKind::Output,
                    Some("out-1"),
                    true,
                    320.0,
                    120.0,
                ),
            ],
            edges: vec![
                test_edge("n-in-a", "n-gain"),
                test_edge("n-gain", "n-out-a"),
                test_edge("n-in-b", "n-out-b"),
            ],
            node_groups: Vec::new(),
        });

        let off_in = set_graph_node_enabled(&cfg, "n-in-a", false).unwrap();
        assert!(!off_in.inputs[0].enabled);
        let g = off_in.graph.as_ref().unwrap();
        assert!(!g.nodes.iter().find(|n| n.id == "n-in-a").unwrap().enabled);
        assert!(!g.nodes.iter().find(|n| n.id == "n-in-b").unwrap().enabled);
        assert!(g.nodes.iter().find(|n| n.id == "n-gain").unwrap().enabled);
        assert!(off_in.outputs[0].enabled);

        let off_out = set_graph_node_enabled(&off_in, "n-out-b", false).unwrap();
        assert!(!off_out.outputs[0].enabled);
        let g = off_out.graph.as_ref().unwrap();
        assert!(!g.nodes.iter().find(|n| n.id == "n-out-a").unwrap().enabled);
        assert!(!g.nodes.iter().find(|n| n.id == "n-out-b").unwrap().enabled);

        let off_gain = set_graph_node_enabled(&cfg, "n-gain", false).unwrap();
        assert!(off_gain.inputs[0].enabled);
        assert!(off_gain.outputs[0].enabled);
        let g = off_gain.graph.as_ref().unwrap();
        assert!(!g.nodes.iter().find(|n| n.id == "n-gain").unwrap().enabled);
        assert!(g.nodes.iter().find(|n| n.id == "n-in-a").unwrap().enabled);
        assert!(g.nodes.iter().find(|n| n.id == "n-out-a").unwrap().enabled);

        let on_in = set_graph_node_enabled(&off_out, "n-in-b", true).unwrap();
        assert!(on_in.inputs[0].enabled);
        let g = on_in.graph.as_ref().unwrap();
        assert!(g.nodes.iter().find(|n| n.id == "n-in-a").unwrap().enabled);
        assert!(g.nodes.iter().find(|n| n.id == "n-in-b").unwrap().enabled);
    }

    #[test]
    fn adr0128_i2_add_asset_dir_normalizes_and_rejects_invalid_paths() {
        let cfg = VoxidConfig::default();

        for bad in ["", "   ", "\t\n", "../escape", "foo/../bar", "a\0b"] {
            let err = add_asset_dir(&cfg, AudioAssetCategory::Bgm, bad).unwrap_err();
            assert!(
                matches!(
                    err,
                    EditError::Invalid(ValidationError::InvalidAssetDir {
                        category: AudioAssetCategory::Bgm,
                        ..
                    })
                ),
                "expected InvalidAssetDir for `{bad}`, got {err:?}"
            );
        }

        let added = add_asset_dir(&cfg, AudioAssetCategory::Bgm, r"  \tmp\bgm\  ").unwrap();
        assert_eq!(added.assets.asset_dirs.bgm, vec!["assets/bgm", "/tmp/bgm"]);

        let root_added = add_asset_dir(&cfg, AudioAssetCategory::Sfx, " / ").unwrap();
        assert_eq!(root_added.assets.asset_dirs.sfx, vec!["assets/sfx", "/"]);
    }

    #[test]
    fn adr0128_i3_add_asset_dir_deduplicates_normalized_paths() {
        let cfg = VoxidConfig::default();
        let first = add_asset_dir(&cfg, AudioAssetCategory::Bgm, "/tmp/bgm/").unwrap();
        let second = add_asset_dir(&first, AudioAssetCategory::Bgm, "/tmp/bgm").unwrap();
        let third = add_asset_dir(&second, AudioAssetCategory::Bgm, r"\tmp\bgm\").unwrap();
        assert_eq!(third.assets.asset_dirs.bgm, vec!["assets/bgm", "/tmp/bgm"]);
    }

    #[test]
    fn adr0128_i4_remove_asset_dir_preserves_other_categories_and_order() {
        let mut cfg = VoxidConfig::default();
        cfg = add_asset_dir(&cfg, AudioAssetCategory::Bgm, "/tmp/bgm-one").unwrap();
        cfg = add_asset_dir(&cfg, AudioAssetCategory::Bgm, "/tmp/bgm-two").unwrap();
        cfg = add_asset_dir(&cfg, AudioAssetCategory::Sfx, "/tmp/sfx-one").unwrap();

        let removed = remove_asset_dir(&cfg, AudioAssetCategory::Bgm, "/tmp/bgm-one").unwrap();
        assert_eq!(
            removed.assets.asset_dirs.bgm,
            vec!["assets/bgm", "/tmp/bgm-two"]
        );
        assert_eq!(
            removed.assets.asset_dirs.sfx,
            vec!["assets/sfx", "/tmp/sfx-one"]
        );
        assert_eq!(removed.assets.asset_dirs.recorded, vec!["recordings"]);
    }
}
