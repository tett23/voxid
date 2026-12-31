//! Audio engine runtime, config-to-snapshot mapping, and validated hot reload.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
mod input_topology;

use super::virtual_slots::{VirtualSlotMap, VirtualSlotTable};
use crate::backend::{
    AudioBackend, AudioBackendError, AudioFormat, DeviceDirection, DeviceId, VirtualDeviceSpec,
};
use crate::clip_lock::{ClipLockCandidate, ClipLockReport, ClipLocks};
use crate::config::{
    AudioTrackConfig, BgmDeckConfig, BgmTransitionMode, GraphNodeKind, GroupKind, InputSoloMode,
    InputSourceKind, OutputTargetKind, RecordingTarget, SendTap as ConfigSendTap, VoxidConfig,
    is_recording_target_active,
};
use crate::edit::TrackDeck;
use crate::file_source::{
    AudioFileDecoder, DEFAULT_FILE_RETURN_CAPACITY, DecodedAudioClip, FileClipReturnConsumer,
    FileClipReturnQueue,
};
use crate::mixer::{
    BusId, BusSendConfig, DcaGroupConfig, GroupId, InputChannelConfig, InputId, MixerSnapshot,
    OutputBusConfig, SendTap, SoloMode, StereoFrame,
};
use crate::profile_scope;
use crate::profiler::span::SPAN_ENGINE_PROCESS_BLOCK;
use crate::profiler::{
    ProfilerAggregator, ProfilerReport, reset_global_profiler, set_enabled as set_profiler_flag,
};
use crate::recording::{
    DEFAULT_RECORDING_RING_FRAMES, RecordingConsumer, RecordingRing, RecordingTap,
    RecordingTelemetry,
};
#[cfg(feature = "fs")]
use crate::recording::{RECORDING_WAVEFORM_RING_BUCKETS, RecordingSummary, RecordingWriter};
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
use crate::stream_shm::{DeckTable, INPUT_ID_BYTES, StreamKind, StreamRegion};
use crate::telemetry::{AudioEngineStatus, WaveformBucket, WaveformConsumer, WaveformRing};

use super::compiled_graph::{
    CompiledAudioGraph, DEFAULT_GRAPH_RETURN_CAPACITY, GraphReturnConsumer, GraphReturnQueue,
};
#[cfg(not(target_arch = "wasm32"))]
use super::graph::input_swap::InputTopologyTx;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
use super::graph::stream_input::{StreamBindings, StreamSlots};
use super::graph::{AudioGraph, DeckPlaybackTelemetry, SeQueueTelemetry, TrackListState};
use super::howling_guard::HowlingGuardTelemetry;
#[cfg(not(target_arch = "wasm32"))]
use super::queue::DEFAULT_COMMAND_QUEUE_CAPACITY;
#[cfg(not(target_arch = "wasm32"))]
use super::reconciler::InputTopologyPlan;
use super::reconciler::{only_track_lists_differ, track_lists_differ};
use super::stops::{CommandSender, StopTarget};
use super::{
    AudioGraphStats, EngineCommand, EngineError, IpcRequest, IpcResponse, PlaybackSnapshot,
    RuntimeMode, SeQueueStatusEntry,
};

/// Converts a validated [`VoxidConfig`] into a [`MixerSnapshot`] and index mappings.
pub fn config_to_snapshot(config: &VoxidConfig) -> Result<MixerSnapshot, EngineError> {
    config
        .validate()
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

    let norm = config.normalized();
    let input_ids: BTreeMap<String, InputId> = norm
        .inputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.clone(), InputId(i as u32)))
        .collect();
    let bus_ids: BTreeMap<String, BusId> = norm
        .outputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.clone(), BusId(i as u32)))
        .collect();
    let group_ids: BTreeMap<String, GroupId> = norm
        .groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.clone(), GroupId(i as u32)))
        .collect();

    let groups: Vec<DcaGroupConfig> = norm
        .groups
        .iter()
        .filter(|g| matches!(g.kind, GroupKind::Dca | GroupKind::Output))
        .map(|g| DcaGroupConfig {
            id: group_ids[&g.id],
            name: g.name.clone(),
            collapsed: false,
            enabled: g.enabled,
            muted: g.mute,
            solo: g.solo,
            master_gain_db: g.gain_db,
            monitor: g.monitor,
        })
        .collect();

    let buses: Vec<OutputBusConfig> = norm
        .outputs
        .iter()
        .map(|o| {
            let group_id = norm
                .groups
                .iter()
                .find(|g| g.kind == GroupKind::Output && g.member_ids.contains(&o.id))
                .and_then(|g| group_ids.get(&g.id).copied());
            OutputBusConfig {
                id: bus_ids[&o.id],
                name: o.name.clone(),
                master_gain_db: o.gain_db,
                muted: o.mute || !o.enabled,
                monitor: o.monitor,
                group_id,
            }
        })
        .collect();

    let inputs: Vec<InputChannelConfig> = norm
        .inputs
        .iter()
        .map(|d| {
            let group_id = norm
                .groups
                .iter()
                .find(|g| g.kind == GroupKind::Dca && g.member_ids.contains(&d.id))
                .and_then(|g| group_ids.get(&g.id).copied());

            let mut sends = BTreeMap::new();
            for s in norm
                .sends
                .iter()
                .filter(|s| s.enabled && s.input_id == d.id)
            {
                if let Some(&bus_id) = bus_ids.get(&s.output_id) {
                    let tap = match s.tap {
                        ConfigSendTap::PreFader => SendTap::PreFader,
                        ConfigSendTap::PostFader => SendTap::PostFader,
                    };
                    sends.insert(
                        bus_id,
                        BusSendConfig {
                            bus_id,
                            level_db: s.level_db,
                            tap,
                        },
                    );
                }
            }

            InputChannelConfig {
                id: input_ids[&d.id],
                name: d.name.clone(),
                gain_db: d.gain_db,
                enabled: d.enabled,
                muted: d.mute,
                solo: match d.solo {
                    InputSoloMode::Off => SoloMode::Off,
                    InputSoloMode::Pfl => SoloMode::Pfl,
                    InputSoloMode::Afl => SoloMode::Afl,
                },
                phase_invert: d.phase_invert,
                delay_ms: d.delay_ms,
                conversion_bypass: d.bypass,
                channel_mode: d.channel_mode,
                pan: d.pan * 100.0,
                group_id,
                sends,
            }
        })
        .collect();

    let mut snap = MixerSnapshot::new(
        norm.active_snapshot
            .clone()
            .unwrap_or_else(|| "default".to_string()),
    );
    snap.monitor_device = norm.monitor_device;
    snap.inputs = inputs;
    snap.groups = groups;
    snap.buses = buses;
    snap.validate()?;
    Ok(snap)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ChannelKind {
    Input,
    Output,
    Group,
}

/// What an [`EngineCommand`] does to the OFF or the mute of one channel.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StopChange {
    pub(crate) kind: ChannelKind,
    pub(crate) index: u32,
    pub(crate) value: StopValue,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum StopValue {
    Off(bool),
    Muted(bool),
}

impl StopChange {
    /// The command for this change alone, or `None` when it turns the channel on.
    const fn stop_command(&self) -> Option<EngineCommand> {
        Some(match (self.kind, self.value) {
            (ChannelKind::Input, StopValue::Off(true)) => EngineCommand::SetInputEnabled {
                id: InputId(self.index),
                enabled: false,
            },
            (ChannelKind::Input, StopValue::Muted(true)) => EngineCommand::SetInputMute {
                id: InputId(self.index),
                muted: true,
            },
            (ChannelKind::Output, StopValue::Muted(true)) => EngineCommand::SetBusMute {
                id: BusId(self.index),
                muted: true,
            },
            (ChannelKind::Group, StopValue::Off(true)) => EngineCommand::SetGroupEnabled {
                id: GroupId(self.index),
                enabled: false,
            },
            (ChannelKind::Group, StopValue::Muted(true)) => EngineCommand::SetGroupMute {
                id: GroupId(self.index),
                muted: true,
            },
            _ => return None,
        })
    }
}

/// What `cmd` turns off, mutes, or undoes of that.
pub(crate) fn stop_changes(cmd: &EngineCommand) -> Vec<StopChange> {
    let change = |kind, index, value| StopChange { kind, index, value };
    match cmd {
        EngineCommand::SetInputEnabled { id, enabled } => {
            vec![change(ChannelKind::Input, id.0, StopValue::Off(!enabled))]
        }
        EngineCommand::SetInputMute { id, muted } => {
            vec![change(ChannelKind::Input, id.0, StopValue::Muted(*muted))]
        }
        EngineCommand::SetBusMute { id, muted } => {
            vec![change(ChannelKind::Output, id.0, StopValue::Muted(*muted))]
        }
        EngineCommand::SetGroupMute { id, muted } => {
            vec![change(ChannelKind::Group, id.0, StopValue::Muted(*muted))]
        }
        EngineCommand::SetGroupEnabled { id, enabled } => {
            vec![change(ChannelKind::Group, id.0, StopValue::Off(!enabled))]
        }
        EngineCommand::ApplySnapshot(snapshot) => {
            let inputs = snapshot.inputs.iter().flat_map(|input| {
                [
                    StopValue::Off(!input.enabled),
                    StopValue::Muted(input.muted),
                ]
                .map(|value| change(ChannelKind::Input, input.id.0, value))
            });
            let outputs = snapshot
                .buses
                .iter()
                .map(|bus| change(ChannelKind::Output, bus.id.0, StopValue::Muted(bus.muted)));
            let groups = snapshot.groups.iter().flat_map(|group| {
                [
                    StopValue::Off(!group.enabled),
                    StopValue::Muted(group.muted),
                ]
                .map(|value| change(ChannelKind::Group, group.id.0, value))
            });
            inputs.chain(outputs).chain(groups).collect()
        }
        _ => Vec::new(),
    }
}

/// OFF and mute values that a client sent as a command and that the configuration does not have
/// (root ADR 0289). A graph or a snapshot made from the configuration alone would be heard again.
#[derive(Debug, Clone, Default)]
struct CommandOnlyStops {
    off: BTreeSet<(ChannelKind, String)>,
    muted: BTreeSet<(ChannelKind, String)>,
}

impl CommandOnlyStops {
    /// Takes over the values of a command that the queue accepted.
    fn receive(&mut self, changes: &[StopChange], config: &VoxidConfig) {
        for change in changes {
            let index = change.index as usize;
            let id = match change.kind {
                ChannelKind::Input => config.inputs.get(index).map(|input| &input.id),
                ChannelKind::Output => config.outputs.get(index).map(|output| &output.id),
                ChannelKind::Group => config.groups.get(index).map(|group| &group.id),
            };
            let Some(id) = id else { continue };
            let key = (change.kind, id.clone());
            let (stops, is_stopped) = match change.value {
                StopValue::Off(is_off) => (&mut self.off, is_off),
                StopValue::Muted(is_muted) => (&mut self.muted, is_muted),
            };
            if is_stopped {
                stops.insert(key);
            } else {
                stops.remove(&key);
            }
        }
        self.retain_for(config);
    }

    /// Drops the stops of channels that `config` does not have or stops by itself.
    ///
    /// A stop is kept only while the configuration has the channel on. So the first change of the
    /// item in the configuration is one to OFF or mute, and it ends the stop here.
    fn retain_for(&mut self, config: &VoxidConfig) {
        if self.off.is_empty() && self.muted.is_empty() {
            return;
        }
        self.off.retain(|(kind, id)| match kind {
            ChannelKind::Input => config.inputs.iter().any(|d| d.id == *id && d.enabled),
            ChannelKind::Output => config.outputs.iter().any(|d| d.id == *id && d.enabled),
            ChannelKind::Group => config.groups.iter().any(|g| g.id == *id && g.enabled),
        });
        self.muted.retain(|(kind, id)| match kind {
            ChannelKind::Input => config.inputs.iter().any(|d| d.id == *id && !d.mute),
            // The graph has one value for both: an output that is OFF is muted there.
            ChannelKind::Output => config
                .outputs
                .iter()
                .any(|d| d.id == *id && !d.mute && d.enabled),
            ChannelKind::Group => config.groups.iter().any(|g| g.id == *id && !g.mute),
        });
    }

    /// Returns `config` with the stops laid over it. Every graph and every snapshot that is made
    /// from the configuration of a running runtime goes through here.
    fn laid_over(&self, config: &VoxidConfig) -> VoxidConfig {
        let mut laid = config.clone();
        let has = |stops: &BTreeSet<(ChannelKind, String)>, kind, id: &str| {
            stops.iter().any(|(k, i)| *k == kind && i == id)
        };
        for input in &mut laid.inputs {
            input.enabled &= !has(&self.off, ChannelKind::Input, &input.id);
            input.mute |= has(&self.muted, ChannelKind::Input, &input.id);
        }
        for output in &mut laid.outputs {
            output.enabled &= !has(&self.off, ChannelKind::Output, &output.id);
            output.mute |= has(&self.muted, ChannelKind::Output, &output.id);
        }
        for group in &mut laid.groups {
            group.enabled &= !has(&self.off, ChannelKind::Group, &group.id);
            group.mute |= has(&self.muted, ChannelKind::Group, &group.id);
        }
        laid
    }
}

/// Room in the command queue at one time.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CommandRoom {
    free: usize,
    /// There will never be more, so what does not fit now never does.
    pub(crate) is_whole: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl CommandRoom {
    /// Whether a change that was refused at `earlier` may fit now.
    pub(crate) fn is_worth_a_try_after(self, earlier: Option<Self>) -> bool {
        earlier.is_none_or(|earlier| self.is_whole || self.free > earlier.free)
    }
}

const SE_FIXED_SLOT_CAPACITY: usize = 256;

/// Track list swaps that may be on the way to the audio thread and back (root ADR 0252).
const TRACK_LIST_RETURN_CAPACITY: usize = 32;

/// Stream binding swaps that may be on the way to the audio thread and back (root ADR 0262).
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
const STREAM_RETURN_CAPACITY: usize = 4;

/// Streams of the player, and what the graph and the table know about them (root ADR 0262).
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
struct StreamInputs {
    region: Arc<StreamRegion>,
    slots: StreamSlots,
    /// Slots and graph generation of the last bindings queued for the graph.
    bound: Option<(StreamSlots, u64)>,
    published: Option<DeckTable>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileSourceCacheKey {
    canonical_path: PathBuf,
    file_size: u64,
    modified_time_ns: u128,
}

#[derive(Debug, Clone)]
struct CachedFileSource {
    key: FileSourceCacheKey,
    clip: DecodedAudioClip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedTrackSlotState {
    graph_generation: u64,
    track_idx: usize,
    key: FileSourceCacheKey,
}

/// Identifies a track across decks; ids are unique only within one deck.
type TrackKey = (TrackDeck, String);

const fn track_fault_kind(deck: TrackDeck) -> super::FaultedSourceKind {
    match deck {
        TrackDeck::Bgm => super::FaultedSourceKind::BgmTrack,
        TrackDeck::Foley => super::FaultedSourceKind::FoleyTrack,
    }
}

#[cfg(any(feature = "ipc", not(target_arch = "wasm32")))]
const fn track_deck_of(source_kind: InputSourceKind) -> Option<TrackDeck> {
    match source_kind {
        InputSourceKind::BgmDeck => Some(TrackDeck::Bgm),
        InputSourceKind::FoleyLoops => Some(TrackDeck::Foley),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedSeSlotState {
    graph_generation: u64,
    button_id: String,
    key: FileSourceCacheKey,
}

/// Execution counters recorded during the latest `load_file_sources` call (ADR 0210).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileSourceLoadStats {
    /// BGM deck tracks and foley loops decoded from disk.
    pub decoded_tracks: usize,
    pub decoded_se_buttons: usize,
    pub reused_cached_clips: usize,
    pub reused_predecoded_clips: usize,
}

fn canonicalize_file_source_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn file_source_cache_key(path: &Path) -> Option<FileSourceCacheKey> {
    let canonical_path = canonicalize_file_source_path(path);
    let metadata = std::fs::metadata(&canonical_path).ok()?;
    let modified = metadata.modified().ok()?;
    let modified_time_ns = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(FileSourceCacheKey {
        canonical_path,
        file_size: metadata.len(),
        modified_time_ns,
    })
}

fn only_se_buttons_changed(prev: &VoxidConfig, next: &VoxidConfig) -> bool {
    let mut prev_without = prev.clone();
    prev_without.se_buttons.clear();
    let mut next_without = next.clone();
    next_without.se_buttons.clear();
    prev_without == next_without && prev.se_buttons != next.se_buttons
}

fn initial_se_slot_assignments(config: &VoxidConfig) -> Vec<Option<String>> {
    let mut slots = vec![None; config.se_buttons.len().max(SE_FIXED_SLOT_CAPACITY)];
    for (idx, btn) in config.se_buttons.iter().enumerate() {
        slots[idx] = Some(btn.id.clone());
    }
    slots
}

/// A new audio graph, and what the control thread keeps to talk to it.
struct GraphEnds {
    graph: AudioGraph,
    cmd_tx: CommandSender,
    graph_return_rx: GraphReturnConsumer,
    track_list_return_rx: GraphReturnConsumer<Box<TrackListState>>,
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    stream_return_rx: GraphReturnConsumer<Box<StreamBindings>>,
    #[cfg(not(target_arch = "wasm32"))]
    input_topology: InputTopologyTx,
    file_return_rx: FileClipReturnConsumer,
    wf_rx: WaveformConsumer,
    recording_consumer: RecordingConsumer,
    recording_telemetry: Arc<RecordingTelemetry>,
    howling_telemetry: Arc<HowlingGuardTelemetry>,
    se_queue_telemetry: Vec<Arc<SeQueueTelemetry>>,
    deck_playback: Arc<DeckPlaybackTelemetry>,
    preview_cursor_frames: Arc<AtomicU64>,
    preview_playing: Arc<AtomicBool>,
    preview_load_seq: Arc<AtomicU64>,
}

impl GraphEnds {
    fn new(config: &VoxidConfig) -> Result<Self, EngineError> {
        let (cmd_tx, cmd_rx) = CommandSender::with_queue();
        let (return_tx, graph_return_rx) = GraphReturnQueue::new(DEFAULT_GRAPH_RETURN_CAPACITY);
        let (track_list_return_tx, track_list_return_rx) =
            GraphReturnQueue::new(TRACK_LIST_RETURN_CAPACITY);
        let (file_return_tx, file_return_rx) =
            FileClipReturnQueue::new(DEFAULT_FILE_RETURN_CAPACITY);
        let (wf_tx, wf_rx) = WaveformRing::new(crate::telemetry::WAVEFORM_RING_CAPACITY);
        let (rec_tx, recording_consumer, recording_telemetry) =
            RecordingRing::new(DEFAULT_RECORDING_RING_FRAMES);
        let mut graph = AudioGraph::from_config(config, cmd_rx, wf_tx)?;
        graph.set_graph_return_producer(return_tx);
        graph.set_track_list_return_producer(track_list_return_tx);
        #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
        let stream_return_rx = {
            let (tx, rx) = GraphReturnQueue::new(STREAM_RETURN_CAPACITY);
            graph.set_stream_return_producer(tx);
            rx
        };
        #[cfg(not(target_arch = "wasm32"))]
        let input_topology = {
            let (tx, rx) = InputTopologyTx::new();
            graph.set_input_topology_rx(rx);
            tx
        };
        graph.set_file_return_producer(file_return_tx);
        graph.set_recording_producer(rec_tx);
        Ok(Self {
            cmd_tx,
            graph_return_rx,
            track_list_return_rx,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_return_rx,
            #[cfg(not(target_arch = "wasm32"))]
            input_topology,
            file_return_rx,
            wf_rx,
            recording_consumer,
            recording_telemetry,
            howling_telemetry: graph.howling_telemetry(),
            se_queue_telemetry: graph.se_queue_telemetry().to_vec(),
            deck_playback: graph.deck_playback(),
            preview_cursor_frames: graph.preview_cursor_frames(),
            preview_playing: graph.preview_playing(),
            preview_load_seq: graph.preview_load_seq(),
            graph,
        })
    }
}

/// Platform-independent audio engine runtime coordinating the control plane and [`AudioGraph`].
pub struct AudioEngineRuntime {
    mode: RuntimeMode,
    running: bool,
    config: VoxidConfig,
    config_revision: u64,
    command_only_stops: CommandOnlyStops,
    #[cfg(not(target_arch = "wasm32"))]
    is_io_stalled: bool,
    graph_generation: u64,
    input_id_map: BTreeMap<String, InputId>,
    bus_id_map: BTreeMap<String, BusId>,
    group_id_map: BTreeMap<String, GroupId>,
    graph_node_index_map: BTreeMap<String, usize>,
    graph_node_group_index_map: BTreeMap<String, usize>,
    bgm_track_index_map: BTreeMap<String, usize>,
    se_queue_index_map: BTreeMap<String, usize>,
    se_slot_assignments: Vec<Option<String>>,
    se_button_clip_map: BTreeMap<String, usize>,
    foley_track_index_map: BTreeMap<String, usize>,
    track_file_cache: BTreeMap<TrackKey, CachedFileSource>,
    se_button_cache: BTreeMap<String, CachedFileSource>,
    predecoded_clips: BTreeMap<PathBuf, CachedFileSource>,
    loaded_track_slots: BTreeMap<TrackKey, LoadedTrackSlotState>,
    loaded_se_slots: BTreeMap<usize, LoadedSeSlotState>,
    last_file_source_load_stats: FileSourceLoadStats,
    se_queue_telemetry: Vec<Arc<SeQueueTelemetry>>,
    deck_playback: Arc<DeckPlaybackTelemetry>,
    /// Deck playback commands queued so far (root ADR 0238).
    sent_deck_commands: u64,
    cmd_tx: CommandSender,
    graph_return_rx: GraphReturnConsumer,
    track_list_return_rx: GraphReturnConsumer<Box<TrackListState>>,
    /// Serial number of the last track list swap queued (root ADR 0252).
    track_list_seq: u64,
    /// Swaps queued and not yet returned.
    track_lists_in_flight: usize,
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    stream_inputs: Option<StreamInputs>,
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    stream_return_rx: GraphReturnConsumer<Box<StreamBindings>>,
    /// Binding swaps queued and not yet returned.
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    stream_swaps_in_flight: usize,
    #[cfg(not(target_arch = "wasm32"))]
    input_topology: InputTopologyTx,
    file_return_rx: FileClipReturnConsumer,
    wf_rx: WaveformConsumer,
    /// Buckets of the running or last recording (root ADR 0237).
    recording_wf_rx: Option<WaveformConsumer>,
    graph: Option<AudioGraph>,
    howling_telemetry: Arc<HowlingGuardTelemetry>,
    recording_telemetry: Arc<RecordingTelemetry>,
    preview_cursor_frames: Arc<AtomicU64>,
    preview_playing: Arc<AtomicBool>,
    preview_load_seq: Arc<AtomicU64>,
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    recording_consumer: Option<RecordingConsumer>,
    #[cfg(feature = "fs")]
    recording_writer: Option<RecordingWriter>,
    recording_output_path: Option<String>,
    #[cfg(feature = "fs")]
    recording_error: Option<EngineError>,
    #[cfg(feature = "fs")]
    pending_recording_stop: bool,
    /// The loss of the audio has closed a recording, and none was started since (root ADR 0289).
    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    recording_closed_by_loss: bool,
    /// 録音開始前に保持していた直近の有効録音パス（0 フレーム停止時の復元用、ADR 0207）。
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    prev_recording_output_path: Option<String>,
    profiler_aggregator: ProfilerAggregator,
    virtual_backend: Option<Box<dyn AudioBackend>>,
    virtual_backend_devices: BTreeMap<(DeviceDirection, String), DeviceId>,
    /// Set when the backend takes the `DeviceId` as the slot number (root ADR 0288).
    virtual_slots: Option<VirtualSlotTable>,
    virtual_toggles: super::virtual_toggles::VirtualToggles,
    backend_warnings: Vec<String>,
    file_source_faults: Vec<super::FaultedDeviceEntry>,
    /// Set only in the macOS daemon (root ADR 0250).
    clip_locks: Option<ClipLocks>,
    clip_lock_report: ClipLockReport,
}

impl AudioEngineRuntime {
    /// Creates an in-process [`AudioEngineRuntime`] from a validated [`VoxidConfig`].
    pub fn new_in_process(config: VoxidConfig, mode: RuntimeMode) -> Result<Self, EngineError> {
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = config.normalized();
        let GraphEnds {
            graph,
            cmd_tx,
            graph_return_rx,
            track_list_return_rx,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_return_rx,
            #[cfg(not(target_arch = "wasm32"))]
            input_topology,
            file_return_rx,
            wf_rx,
            recording_consumer,
            recording_telemetry,
            howling_telemetry,
            se_queue_telemetry,
            deck_playback,
            preview_cursor_frames,
            preview_playing,
            preview_load_seq,
        } = GraphEnds::new(&norm)?;
        let (input_id_map, bus_id_map, group_id_map) = build_id_maps(&norm);
        let se_slot_assignments = initial_se_slot_assignments(&norm);
        let (bgm_track_index_map, se_queue_index_map, se_button_clip_map) =
            build_bgm_se_maps(&norm, &se_slot_assignments);
        let foley_track_index_map = build_track_index_map(&norm.foley_loops.tracks);
        let graph_node_index_map = build_graph_node_index_map(&norm);
        let graph_node_group_index_map = build_graph_node_group_index_map(&norm);
        let profiler_aggregator = ProfilerAggregator::for_audio(
            norm.audio.sample_rate.max(1),
            norm.audio.buffer_frames.max(1) as usize,
        );

        Ok(Self {
            mode,
            running: true,
            config: norm,
            config_revision: 0,
            command_only_stops: CommandOnlyStops::default(),
            #[cfg(not(target_arch = "wasm32"))]
            is_io_stalled: false,
            graph_generation: 0,
            input_id_map,
            bus_id_map,
            group_id_map,
            graph_node_index_map,
            graph_node_group_index_map,
            bgm_track_index_map,
            se_queue_index_map,
            se_slot_assignments,
            se_button_clip_map,
            foley_track_index_map,
            track_file_cache: BTreeMap::new(),
            se_button_cache: BTreeMap::new(),
            predecoded_clips: BTreeMap::new(),
            loaded_track_slots: BTreeMap::new(),
            loaded_se_slots: BTreeMap::new(),
            last_file_source_load_stats: FileSourceLoadStats::default(),
            se_queue_telemetry,
            deck_playback,
            sent_deck_commands: 0,
            cmd_tx,
            graph_return_rx,
            track_list_return_rx,
            track_list_seq: 0,
            track_lists_in_flight: 0,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_inputs: None,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_return_rx,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_swaps_in_flight: 0,
            #[cfg(not(target_arch = "wasm32"))]
            input_topology,
            file_return_rx,
            wf_rx,
            recording_wf_rx: None,
            graph: Some(graph),
            howling_telemetry,
            recording_telemetry,
            preview_cursor_frames,
            preview_playing,
            preview_load_seq,
            recording_consumer: Some(recording_consumer),
            #[cfg(feature = "fs")]
            recording_writer: None,
            recording_output_path: None,
            #[cfg(feature = "fs")]
            recording_error: None,
            #[cfg(feature = "fs")]
            pending_recording_stop: false,
            #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
            recording_closed_by_loss: false,
            prev_recording_output_path: None,
            profiler_aggregator,
            virtual_backend: None,
            virtual_backend_devices: BTreeMap::new(),
            virtual_slots: None,
            virtual_toggles: super::virtual_toggles::VirtualToggles::default(),
            backend_warnings: Vec::new(),
            file_source_faults: Vec::new(),
            clip_locks: None,
            clip_lock_report: ClipLockReport::default(),
        })
    }

    /// Returns the runtime placement mode.
    #[must_use]
    pub const fn mode(&self) -> RuntimeMode {
        self.mode
    }

    /// Returns the current validated [`VoxidConfig`].
    #[must_use]
    pub const fn config(&self) -> &VoxidConfig {
        &self.config
    }

    /// Returns the monotonic configuration revision counter (ADR 0162).
    #[must_use]
    pub const fn config_revision(&self) -> u64 {
        self.config_revision
    }

    /// Replaces the control-thread snapshot of `config` without rebuilding the audio graph.
    pub fn sync_config(&mut self, config: VoxidConfig) {
        if self.config != config {
            self.config_revision = self.config_revision.wrapping_add(1);
        }
        self.command_only_stops.retain_for(&config);
        self.config = config;
        self.sync_virtual_toggles_now();
    }

    /// Commits a non-empty validated live diff snapshot and unconditionally advances `config_revision`.
    #[cfg(feature = "ipc")]
    pub fn commit_live_config(&mut self, config: VoxidConfig) -> u64 {
        self.command_only_stops.retain_for(&config);
        self.config = config;
        self.config_revision = self.config_revision.wrapping_add(1);
        self.sync_virtual_toggles_now();
        self.config_revision
    }

    /// Updates `config.audio.buffer_frames` after validating the configuration (ADR 0023).
    pub fn update_buffer_frames(&mut self, buffer_frames: u32) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.audio.buffer_frames = buffer_frames;
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if self.config.audio.buffer_frames != buffer_frames {
            self.config_revision = self.config_revision.wrapping_add(1);
        }
        self.config.audio.buffer_frames = buffer_frames;
        if let Some(ref mut graph) = self.graph {
            graph.set_max_block_frames(buffer_frames as usize);
        }
        Ok(())
    }

    /// Returns the current [`AudioEngineStatus`].
    #[must_use]
    pub fn status(&self) -> AudioEngineStatus {
        let sr = self.config.audio.sample_rate.max(1);
        let frames = self.config.audio.buffer_frames;
        let graph_latency_frames = self.graph.as_ref().map_or(0, AudioGraph::latency_frames);
        let latency_metrics = crate::telemetry::DeviceLatencyMetrics {
            actual_buffer_frames: frames,
            graph_latency_frames,
            ..Default::default()
        };
        #[cfg(feature = "fs")]
        let writer_active = self.recording_writer.is_some();
        #[cfg(not(feature = "fs"))]
        let writer_active = false;
        #[cfg(feature = "fs")]
        let recording_error = self.recording_error.as_ref().map(ToString::to_string);
        #[cfg(not(feature = "fs"))]
        let recording_error = None;
        let recording_active =
            recording_error.is_none() && (self.recording_telemetry.is_active() || writer_active);
        let recording_elapsed_ms = self
            .recording_telemetry
            .recorded_frames()
            .saturating_mul(1000)
            / u64::from(sr);
        let status = AudioEngineStatus {
            running: self.running,
            sample_rate_hz: sr,
            block_size_frames: frames,
            estimated_latency_ms: latency_metrics.total_latency_ms(sr),
            latency_metrics,
            clock_mode: crate::telemetry::IoClockMode::default(),
            howling_mode: self.howling_telemetry.mode(),
            howling_tripped: self.howling_telemetry.tripped(),
            current_attenuation_db: self.howling_telemetry.current_attenuation_db(),
            recording_active,
            recording_elapsed_ms,
            recording_dropped_frames: self.recording_telemetry.dropped_frames(),
            recording_output_path: self.recording_output_path.clone(),
            recording_start_path: None,
            recording_error,
            config_revision: self.config_revision,
        };
        #[cfg(feature = "fs")]
        if let Some(writer) = &self.recording_writer {
            return AudioEngineStatus {
                recording_output_path: Some(writer.current_path().display().to_string()),
                recording_start_path: Some(writer.path().display().to_string()),
                ..status
            };
        }
        status
    }

    /// Returns graph execution statistics.
    #[must_use]
    pub fn stats(&self) -> AudioGraphStats {
        self.graph
            .as_ref()
            .map_or_else(AudioGraphStats::default, AudioGraph::stats)
    }

    /// Returns the lock-free foley preview playhead position in frames (ADR 0063).
    #[must_use]
    pub fn preview_cursor_frames(&self) -> u64 {
        self.preview_cursor_frames.load(Ordering::Acquire)
    }

    /// Returns `true` when the foley preview slot is actively playing (ADR 0063).
    #[must_use]
    pub fn is_preview_playing(&self) -> bool {
        self.preview_playing.load(Ordering::Acquire)
    }

    /// Returns how many `LoadPreviewClip` commands the audio thread has consumed (root ADR 0230).
    #[must_use]
    pub fn preview_load_seq(&self) -> u64 {
        self.preview_load_seq.load(Ordering::Acquire)
    }

    /// Returns a shared handle to the foley preview cursor counter (ADR 0063).
    #[must_use]
    pub fn preview_cursor_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.preview_cursor_frames)
    }

    /// Returns a shared handle to the foley preview playing flag (ADR 0063).
    #[must_use]
    pub fn preview_playing_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.preview_playing)
    }

    /// Takes ownership of the [`AudioGraph`] to move it onto an [`AudioIoDriver`] audio thread.
    pub fn take_graph(&mut self) -> Option<AudioGraph> {
        self.graph.take()
    }

    /// Consumes the runtime control handle to extract its [`AudioGraph`] (useful in tests).
    #[must_use]
    pub fn into_graph(mut self) -> AudioGraph {
        self.graph
            .take()
            .expect("AudioGraph already moved out of AudioEngineRuntime")
    }

    /// Restores the [`AudioGraph`] after [`AudioIoDriver::stop`] returns it.
    pub fn restore_graph(&mut self, graph: AudioGraph) {
        self.graph = Some(graph);
    }

    /// Makes a new graph from the configuration, with new queues to it, in place of one that is lost
    /// or runs no more. The configuration, its revision, and the decoded files stay. The caller loads
    /// the files into the new graph (root ADR 0289).
    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    pub(crate) fn make_new_graph(&mut self) -> Result<(), EngineError> {
        // Every end is new, as one that stays would have nobody on the other side.
        let GraphEnds {
            graph,
            cmd_tx,
            graph_return_rx,
            track_list_return_rx,
            stream_return_rx,
            #[cfg(not(target_arch = "wasm32"))]
            input_topology,
            file_return_rx,
            wf_rx,
            recording_consumer,
            recording_telemetry,
            howling_telemetry,
            se_queue_telemetry,
            deck_playback,
            preview_cursor_frames,
            preview_playing,
            preview_load_seq,
        } = GraphEnds::new(&self.command_only_stops.laid_over(&self.config))?;
        self.graph = Some(graph);
        self.cmd_tx = cmd_tx;
        self.graph_return_rx = graph_return_rx;
        self.track_list_return_rx = track_list_return_rx;
        self.track_list_seq = 0;
        self.track_lists_in_flight = 0;
        self.stream_return_rx = stream_return_rx;
        self.stream_swaps_in_flight = 0;
        self.input_topology = input_topology;
        self.file_return_rx = file_return_rx;
        self.wf_rx = wf_rx;
        self.recording_consumer = Some(recording_consumer);
        self.recording_telemetry = recording_telemetry;
        self.pending_recording_stop = false;
        self.howling_telemetry = howling_telemetry;
        self.se_queue_telemetry = se_queue_telemetry;
        self.deck_playback = deck_playback;
        self.sent_deck_commands = 0;
        self.preview_cursor_frames = preview_cursor_frames;
        self.preview_playing = preview_playing;
        self.preview_load_seq = preview_load_seq;
        // The streams and the files belong to a graph of this number.
        self.graph_generation = self.graph_generation.wrapping_add(1);
        self.loaded_track_slots.clear();
        self.loaded_se_slots.clear();
        self.se_slot_assignments = initial_se_slot_assignments(&self.config);
        self.se_button_clip_map = build_se_button_clip_map(&self.config, &self.se_slot_assignments);
        Ok(())
    }

    /// Gives the graph up after its audio was lost. Until [`Self::make_new_graph`], a change reaches
    /// only the configuration, and nothing plays (root ADR 0289).
    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    pub(crate) fn drop_graph(&mut self) -> Result<(), EngineError> {
        self.graph = None;
        let ends = self.make_new_graph();
        // What the lost graph reported last is gone as well, such as a deck that plays.
        self.graph = None;
        ends
    }

    /// Refuses the changes that open all devices again, while the thread that has the devices does
    /// not come back (root ADR 0289).
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub(crate) const fn set_io_stalled(&mut self, is_stalled: bool) {
        self.is_io_stalled = is_stalled;
    }

    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub(crate) const fn is_io_stalled(&self) -> bool {
        self.is_io_stalled
    }

    /// Looks up the numeric [`InputId`] for a string device id.
    #[must_use]
    pub fn input_id(&self, id: &str) -> Option<InputId> {
        self.input_id_map.get(id).copied()
    }

    /// Looks up the numeric [`BusId`] for a string output bus id.
    #[must_use]
    pub fn bus_id(&self, id: &str) -> Option<BusId> {
        self.bus_id_map.get(id).copied()
    }

    /// Looks up the numeric [`GroupId`] for a string channel group id.
    #[must_use]
    pub fn group_id(&self, id: &str) -> Option<GroupId> {
        self.group_id_map.get(id).copied()
    }

    /// Looks up the topological node index for a graph node id.
    #[must_use]
    pub fn graph_node_index(&self, node_id: &str) -> Option<usize> {
        self.graph_node_index_map.get(node_id).copied()
    }

    /// Looks up the compiled node group index for a graph node group id.
    #[must_use]
    pub fn graph_node_group_index(&self, group_id: &str) -> Option<usize> {
        self.graph_node_group_index_map.get(group_id).copied()
    }

    /// Looks up the compiled ducking rule index for a ducking rule id.
    #[must_use]
    pub fn ducking_rule_index(&self, id: &str) -> Option<usize> {
        self.config
            .ducking
            .iter()
            .take(super::compiled_graph::MAX_DUCKING_RULES)
            .position(|r| r.id == id)
    }

    /// Reclaims and drops any old [`CompiledAudioGraph`]s returned by the audio thread.
    pub fn drain_returned_graphs(&mut self) -> usize {
        self.graph_return_rx.drain_drop()
    }

    /// Reclaims and drops any old [`DecodedAudioClip`]s returned by the audio thread, including
    /// those in replaced track lists. Returns how many came back outside of a list.
    pub fn drain_returned_clips(&mut self) -> usize {
        self.track_lists_in_flight -= self.track_list_return_rx.drain_drop();
        if self.cmd_tx.has_lost_graph() {
            // None of them comes back.
            self.track_lists_in_flight = 0;
        }
        let drained = self.file_return_rx.drain_drop();
        if let Some(locks) = self.clip_locks.as_mut() {
            locks.release_unused();
        }
        drained
    }

    /// Keeps the decoded clips in physical memory from the next `load_file_sources` on
    /// (root ADR 0250).
    pub fn enable_clip_locks(&mut self, locks: ClipLocks) {
        self.clip_locks = Some(locks);
    }

    /// Returns which clips the latest `load_file_sources` left unlocked, or `None` while clip locks
    /// are not enabled (root ADR 0250).
    #[must_use]
    pub fn clip_lock_report(&self) -> Option<&ClipLockReport> {
        self.clip_locks.as_ref().map(|_| &self.clip_lock_report)
    }

    /// Returns structured faults recorded during the most recent `load_file_sources` run (ADR 0197).
    #[must_use]
    pub fn file_source_faults(&self) -> &[super::FaultedDeviceEntry] {
        &self.file_source_faults
    }

    /// Stops `deck` and removes the faults of its tracks, for when its mixer input is turned off
    /// (ADR 0197, ADR 0223). Playback must not resume by itself when the input comes back.
    #[cfg(any(feature = "ipc", not(target_arch = "wasm32")))]
    fn stop_disabled_deck(&mut self, deck: TrackDeck) -> Result<(), EngineError> {
        let kind = track_fault_kind(deck);
        self.file_source_faults.retain(|f| f.source_kind != kind);
        match deck {
            TrackDeck::Bgm => self.send_command(EngineCommand::BgmStop {
                mode: BgmTransitionMode::Instant,
                fade_seconds: self.config.bgm_deck.fade_seconds,
            }),
            TrackDeck::Foley => {
                (0..self.config.foley_loops.tracks.len()).try_for_each(|track_idx| {
                    self.send_command(EngineCommand::FoleyLoopPlay {
                        track_idx,
                        playing: false,
                    })
                })
            }
        }
    }

    /// Stages a pre-decoded clip for reuse by the next `load_file_sources` call (ADR 0210).
    ///
    /// Silently skips caching when file metadata or modification time cannot be read.
    pub fn stage_predecoded_clip(&mut self, path: &Path, clip: DecodedAudioClip) {
        let Some(key) = file_source_cache_key(path) else {
            return;
        };
        let canonical_path = key.canonical_path.clone();
        self.predecoded_clips
            .insert(canonical_path, CachedFileSource { key, clip });
    }

    /// Invalidates cached file source clips and slot-send states (ADR 0210).
    ///
    /// Pass `Some(path)` to invalidate entries matching that canonical path, or `None` to clear all.
    pub fn invalidate_file_source_cache(&mut self, path: Option<&Path>) {
        match path {
            None => {
                self.track_file_cache.clear();
                self.se_button_cache.clear();
                self.predecoded_clips.clear();
                self.loaded_track_slots.clear();
                self.loaded_se_slots.clear();
            }
            Some(raw_path) => {
                let canonical = canonicalize_file_source_path(raw_path);
                self.track_file_cache
                    .retain(|_, entry| entry.key.canonical_path != canonical);
                self.se_button_cache
                    .retain(|_, entry| entry.key.canonical_path != canonical);
                self.predecoded_clips.remove(&canonical);
                self.loaded_track_slots
                    .retain(|_, entry| entry.key.canonical_path != canonical);
                self.loaded_se_slots
                    .retain(|_, entry| entry.key.canonical_path != canonical);
            }
        }
    }

    /// Returns decode/cache statistics from the most recent `load_file_sources` call (ADR 0210).
    #[must_use]
    pub const fn last_file_source_load_stats(&self) -> FileSourceLoadStats {
        self.last_file_source_load_stats
    }

    /// Returns the graph rebuild generation counter (incremented on `AudioGraph::rebuild_from_config`).
    #[must_use]
    pub const fn graph_generation(&self) -> u64 {
        self.graph_generation
    }

    /// Decodes the BGM deck tracks, foley loops, and SE pads on the control thread and hands the
    /// clips to the audio thread (ADR 0223).
    ///
    /// Uses incremental caching keyed by `(canonical_path, file_size, modified_time_ns)` (ADR 0210).
    /// Returns a list of `(track or button id, error)` pairs for any sources that failed to load;
    /// failed sources degrade to silence without stopping the engine.
    pub fn load_file_sources(
        &mut self,
        decoder: &dyn AudioFileDecoder,
    ) -> Vec<(String, EngineError)> {
        self.load_file_sources_with_options(decoder, false)
    }

    /// Incremental or forced variant of [`Self::load_file_sources`] (ADR 0210).
    pub fn load_file_sources_with_options(
        &mut self,
        decoder: &dyn AudioFileDecoder,
        force_reload: bool,
    ) -> Vec<(String, EngineError)> {
        self.file_source_faults.clear();
        self.last_file_source_load_stats = FileSourceLoadStats::default();
        let mut stats = FileSourceLoadStats::default();
        let mut failures = Vec::new();

        // A deck without an enabled mixer input makes no sound, so its files are not decoded.
        let tracks: Vec<(TrackDeck, usize, AudioTrackConfig)> = [
            (TrackDeck::Bgm, self.config.has_enabled_bgm_deck_input()),
            (
                TrackDeck::Foley,
                self.config.has_enabled_foley_loops_input(),
            ),
        ]
        .into_iter()
        .filter(|(_, enabled)| *enabled)
        .flat_map(|(deck, _)| {
            deck.tracks(&self.config)
                .iter()
                .enumerate()
                .map(move |(idx, track)| (deck, idx, track.clone()))
        })
        .collect();
        let active_tracks: BTreeSet<TrackKey> = tracks
            .iter()
            .map(|(deck, _, track)| (*deck, track.id.clone()))
            .collect();
        let buttons = self.config.se_buttons.clone();
        let active_se_ids: BTreeSet<String> = buttons.iter().map(|b| b.id.clone()).collect();
        let active_se_slots: BTreeSet<usize> = buttons
            .iter()
            .filter_map(|b| self.se_button_clip_map.get(&b.id).copied())
            .collect();

        self.track_file_cache
            .retain(|key, _| active_tracks.contains(key));
        self.se_button_cache
            .retain(|id, _| active_se_ids.contains(id));
        self.loaded_track_slots
            .retain(|key, _| active_tracks.contains(key));
        self.loaded_se_slots.retain(|slot_idx, state| {
            active_se_ids.contains(&state.button_id) && active_se_slots.contains(slot_idx)
        });

        for (deck, track_idx, track) in tracks {
            let track_key: TrackKey = (deck, track.id.clone());
            let path = Path::new(&track.path);
            let key_opt = file_source_cache_key(path);
            let clip_res = if !force_reload
                && let Some(ref key) = key_opt
                && let Some(cached) = self.track_file_cache.get(&track_key)
                && cached.key == *key
            {
                stats.reused_cached_clips += 1;
                Ok(cached.clip.clone())
            } else {
                let decoded = if !force_reload
                    && let Some(ref key) = key_opt
                    && let Some(predecoded) = self.predecoded_clips.remove(&key.canonical_path)
                    && predecoded.key == *key
                {
                    stats.reused_predecoded_clips += 1;
                    Ok(predecoded.clip)
                } else {
                    self.track_file_cache.remove(&track_key);
                    self.loaded_track_slots.remove(&track_key);
                    stats.decoded_tracks += 1;
                    decoder.decode_stereo_48khz(path)
                };
                if let (Ok(clip), Some(key)) = (&decoded, &key_opt) {
                    self.track_file_cache.insert(
                        track_key.clone(),
                        CachedFileSource {
                            key: key.clone(),
                            clip: clip.clone(),
                        },
                    );
                }
                decoded
            };

            let sent = clip_res.and_then(|clip| {
                let already_loaded = !force_reload
                    && matches!(
                        (&key_opt, self.loaded_track_slots.get(&track_key)),
                        (Some(key), Some(prev))
                            if prev.graph_generation == self.graph_generation
                                && prev.track_idx == track_idx
                                && prev.key == *key
                    );
                if already_loaded {
                    return Ok(());
                }
                self.send_command(match deck {
                    TrackDeck::Bgm => EngineCommand::BgmLoadClip { track_idx, clip },
                    TrackDeck::Foley => EngineCommand::FoleyLoadClip { track_idx, clip },
                })
            });
            match sent {
                Ok(()) => {
                    if let Some(key) = key_opt {
                        self.loaded_track_slots.insert(
                            track_key,
                            LoadedTrackSlotState {
                                graph_generation: self.graph_generation,
                                track_idx,
                                key,
                            },
                        );
                    }
                }
                Err(err) => {
                    self.loaded_track_slots.remove(&track_key);
                    self.file_source_faults.push(super::FaultedDeviceEntry {
                        device_id: track.id.clone(),
                        display_name: track.name,
                        source_kind: track_fault_kind(deck),
                        direction: None,
                        driver_device: Some(track.path),
                        reason_kind: super::FaultReasonKind::FileMissing,
                        raw_error: err.to_string(),
                    });
                    failures.push((track.id, err));
                }
            }
        }

        for (fallback_idx, btn) in buttons.into_iter().enumerate() {
            let clip_idx = self
                .se_button_clip_map
                .get(&btn.id)
                .copied()
                .unwrap_or(fallback_idx);
            let key_opt = file_source_cache_key(Path::new(&btn.asset_path));
            let clip_res = if !force_reload
                && let Some(ref key) = key_opt
                && let Some(cached) = self.se_button_cache.get(&btn.id)
                && cached.key == *key
            {
                stats.reused_cached_clips += 1;
                Ok(cached.clip.clone())
            } else if !force_reload
                && let Some(ref key) = key_opt
                && let Some(predecoded) = self.predecoded_clips.remove(&key.canonical_path)
                && predecoded.key == *key
            {
                stats.reused_predecoded_clips += 1;
                let clip = predecoded.clip;
                self.se_button_cache.insert(
                    btn.id.clone(),
                    CachedFileSource {
                        key: key.clone(),
                        clip: clip.clone(),
                    },
                );
                Ok(clip)
            } else {
                self.se_button_cache.remove(&btn.id);
                self.loaded_se_slots.remove(&clip_idx);
                stats.decoded_se_buttons += 1;
                match decoder.decode_stereo_48khz(Path::new(&btn.asset_path)) {
                    Ok(clip) => {
                        if let Some(ref key) = key_opt {
                            self.se_button_cache.insert(
                                btn.id.clone(),
                                CachedFileSource {
                                    key: key.clone(),
                                    clip: clip.clone(),
                                },
                            );
                        }
                        Ok(clip)
                    }
                    Err(err) => Err(err),
                }
            };

            match clip_res {
                Ok(clip) => {
                    let needs_send = force_reload
                        || !matches!(
                            (&key_opt, self.loaded_se_slots.get(&clip_idx)),
                            (Some(key), Some(prev))
                                if prev.graph_generation == self.graph_generation
                                    && prev.button_id == btn.id
                                    && prev.key == *key
                        );
                    if !needs_send {
                        continue;
                    }
                    match self.send_command(EngineCommand::SeLoadClip { clip_idx, clip }) {
                        Ok(()) => {
                            if let Some(key) = key_opt {
                                self.loaded_se_slots.insert(
                                    clip_idx,
                                    LoadedSeSlotState {
                                        graph_generation: self.graph_generation,
                                        button_id: btn.id,
                                        key,
                                    },
                                );
                            }
                        }
                        Err(err) => {
                            self.loaded_se_slots.remove(&clip_idx);
                            self.file_source_faults.push(super::FaultedDeviceEntry {
                                device_id: btn.id.clone(),
                                display_name: btn.label.clone(),
                                source_kind: super::FaultedSourceKind::SeButton,
                                direction: None,
                                driver_device: Some(btn.asset_path.clone()),
                                reason_kind: super::FaultReasonKind::FileMissing,
                                raw_error: err.to_string(),
                            });
                            failures.push((btn.id, err));
                        }
                    }
                }
                Err(err) => {
                    self.se_button_cache.remove(&btn.id);
                    self.loaded_se_slots.remove(&clip_idx);
                    let _ = self.send_command(EngineCommand::SeClearClip { clip_idx });
                    self.file_source_faults.push(super::FaultedDeviceEntry {
                        device_id: btn.id.clone(),
                        display_name: btn.label.clone(),
                        source_kind: super::FaultedSourceKind::SeButton,
                        direction: None,
                        driver_device: Some(btn.asset_path.clone()),
                        reason_kind: super::FaultReasonKind::FileMissing,
                        raw_error: err.to_string(),
                    });
                    failures.push((btn.id, err));
                }
            }
        }
        self.last_file_source_load_stats = stats;
        self.sync_clip_locks();
        failures
    }

    /// Locks the cached clips in order of preference: SE, which are short and start without
    /// notice, then foley loops, then BGM, each in the order of the configuration (root ADR 0250).
    fn sync_clip_locks(&mut self) {
        if self.clip_locks.is_none() {
            return;
        }
        // Returned clips would count as clips in use.
        self.drain_returned_clips();
        let candidates = self.clip_lock_candidates();
        if let Some(locks) = self.clip_locks.as_mut() {
            self.clip_lock_report = locks.sync(&candidates);
        }
    }

    fn clip_lock_candidates(&self) -> Vec<ClipLockCandidate> {
        let candidate = |kind, id: &str, cached: &CachedFileSource| ClipLockCandidate {
            kind,
            id: id.to_string(),
            frames: Arc::clone(&cached.clip.frames),
        };
        let se = self.config.se_buttons.iter().filter_map(|button| {
            let cached = self.se_button_cache.get(&button.id)?;
            Some(candidate(
                super::FaultedSourceKind::SeButton,
                &button.id,
                cached,
            ))
        });
        let tracks = [TrackDeck::Foley, TrackDeck::Bgm]
            .into_iter()
            .flat_map(|deck| {
                deck.tracks(&self.config)
                    .iter()
                    .map(move |track| (deck, track))
            })
            .filter_map(|(deck, track)| {
                let cached = self.track_file_cache.get(&(deck, track.id.clone()))?;
                Some(candidate(track_fault_kind(deck), &track.id, cached))
            });
        se.chain(tracks).collect()
    }

    fn is_endpoint_node(&self, node_index: usize) -> bool {
        let mut nodes = self.graph_node_index_map.iter();
        let Some((id, _)) = nodes.find(|(_, index)| **index == node_index) else {
            return false;
        };
        let graph = self.config.graph.as_ref();
        graph
            .and_then(|graph| graph.nodes.iter().find(|node| node.id == *id))
            .is_some_and(|node| matches!(node.kind, GraphNodeKind::Input | GraphNodeKind::Output))
    }

    /// Enqueues a lock-free [`EngineCommand`] for the audio thread. While the queue has only the
    /// places for stops left, any other command returns [`EngineError::CommandQueueFull`]
    /// (root ADR 0287).
    pub fn send_command(&mut self, cmd: EngineCommand) -> Result<(), EngineError> {
        self.drain_returned_graphs();
        self.drain_returned_clips();
        let is_deck_playback = cmd.is_deck_playback();
        let stop = StopTarget::of(&cmd, |node_index| self.is_endpoint_node(node_index));
        let is_queued = self.cmd_tx.push(cmd, stop)?;
        if is_queued && is_deck_playback {
            self.sent_deck_commands = self.sent_deck_commands.wrapping_add(1);
        }
        Ok(())
    }

    /// Returns what the BGM deck and the foley loops are playing in the audio graph
    /// (root ADR 0238).
    #[must_use]
    pub fn playback_snapshot(&self) -> PlaybackSnapshot {
        self.deck_playback.snapshot(self.sent_deck_commands)
    }

    /// Processes one audio block in-process (delegating to [`AudioGraph::process_block`]).
    pub fn process_block(
        &mut self,
        inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        profile_scope!(SPAN_ENGINE_PROCESS_BLOCK);
        self.graph
            .as_mut()
            .map_or(0, |g| g.process_block(inputs, outputs, monitor, frames))
    }

    /// Drains pending profiler samples into the runtime aggregator.
    pub fn drain_profiler_samples(&mut self) {
        crate::profiler::drain_global_samples(&mut self.profiler_aggregator);
    }

    /// Enables or disables runtime profiler sampling.
    pub fn set_profiler_enabled(&mut self, enabled: bool) {
        set_profiler_flag(enabled);
    }

    /// Resets accumulated profiler statistics and clears pending global samples.
    pub fn reset_profiler(&mut self) {
        reset_global_profiler();
        self.profiler_aggregator.reset();
    }

    /// Drains pending profiler samples and returns a [`ProfilerReport`].
    pub fn profiler_report(&mut self, top_n: usize) -> ProfilerReport {
        self.drain_profiler_samples();
        self.profiler_aggregator.report(top_n)
    }

    /// Drains pending profiler samples and returns a Chrome Trace JSON string.
    pub fn profiler_trace_json(&mut self) -> String {
        self.drain_profiler_samples();
        self.profiler_aggregator.to_chrome_trace_json()
    }

    /// Drains all available [`WaveformBucket`]s from the SPSC telemetry ring, then those of
    /// the running or last recording (root ADR 0237).
    pub fn drain_waveform_buckets(&mut self, mut f: impl FnMut(WaveformBucket)) {
        self.wf_rx.drain_into(&mut f);
        if let Some(rx) = &mut self.recording_wf_rx {
            rx.drain_into(f);
        }
    }

    /// Validates a new TOML configuration string and hot-reloads it if valid.
    ///
    /// On any parse or validation error, the previous valid state is preserved untouched.
    pub fn reload_config_str(&mut self, toml_str: &str) -> Result<(), EngineError> {
        let next = VoxidConfig::from_toml_str(toml_str)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.reload_config(next)
    }

    fn apply_se_slot_diff(&mut self, norm: &VoxidConfig) -> Result<(), EngineError> {
        if self.se_slot_assignments.len() < SE_FIXED_SLOT_CAPACITY {
            self.se_slot_assignments
                .resize(SE_FIXED_SLOT_CAPACITY, None);
        }
        let next_ids: BTreeSet<&str> = norm.se_buttons.iter().map(|b| b.id.as_str()).collect();
        let mut freed_slots = Vec::new();
        for idx in 0..self.se_slot_assignments.len() {
            let should_free = self.se_slot_assignments[idx]
                .as_deref()
                .is_some_and(|id| !next_ids.contains(id));
            if should_free {
                self.se_slot_assignments[idx] = None;
                self.loaded_se_slots.remove(&idx);
                freed_slots.push(idx);
            }
        }
        for clip_idx in &freed_slots {
            self.send_command(EngineCommand::SeClearClip {
                clip_idx: *clip_idx,
            })?;
        }

        let freed_set: BTreeSet<usize> = freed_slots.iter().copied().collect();
        let existing_ids: BTreeSet<String> = self
            .se_slot_assignments
            .iter()
            .filter_map(Clone::clone)
            .collect();
        for btn in &norm.se_buttons {
            if existing_ids.contains(&btn.id) {
                continue;
            }
            // Prefer unused slots over slots freed in this exact update (ADR 0210).
            let target_slot = self
                .se_slot_assignments
                .iter()
                .enumerate()
                .position(|(idx, slot)| slot.is_none() && !freed_set.contains(&idx))
                .or_else(|| self.se_slot_assignments.iter().position(Option::is_none));
            if let Some(slot_idx) = target_slot {
                self.se_slot_assignments[slot_idx] = Some(btn.id.clone());
            } else {
                self.se_slot_assignments.push(Some(btn.id.clone()));
            }
        }
        self.se_button_clip_map = build_se_button_clip_map(norm, &self.se_slot_assignments);
        Ok(())
    }

    /// Uses the streams of `region` from the next [`Self::sync_stream_inputs`] on.
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub fn attach_stream_region(&mut self, region: Arc<StreamRegion>) {
        self.stream_inputs = Some(StreamInputs {
            region,
            slots: StreamSlots::default(),
            bound: None,
            published: None,
        });
    }

    /// Connects the enabled deck inputs of the current configuration to their streams, and lists
    /// them for the player. Does nothing when nothing changed. After an error, the next call tries
    /// again (root ADR 0262).
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub fn sync_stream_inputs(&mut self) -> Result<(), EngineError> {
        self.stream_swaps_in_flight -= self.stream_return_rx.drain_drop();
        if self.cmd_tx.has_lost_graph() {
            // None of them comes back.
            self.stream_swaps_in_flight = 0;
        }
        let Some(streams) = &mut self.stream_inputs else {
            return Ok(());
        };
        let decks = self.config.inputs.iter().filter(|input| {
            input.enabled && input.source_kind.is_deck() && input.id.len() <= INPUT_ID_BYTES
        });
        streams.slots = streams
            .slots
            .relist(decks.map(|input| input.id.as_str()), |index| {
                let stream = streams.region.stream(index);
                stream.is_some_and(|stream| stream.header.idle.load(Ordering::Acquire))
            });
        let wanted = (streams.slots.clone(), self.graph_generation);
        if streams.bound.as_ref() != Some(&wanted) {
            if self.stream_swaps_in_flight >= STREAM_RETURN_CAPACITY {
                return Err(EngineError::CommandQueueFull);
            }
            let bindings = StreamBindings::new(Arc::clone(&streams.region), streams.slots.listed());
            self.cmd_tx
                .push_other(EngineCommand::SwapStreamInputs(Box::new(bindings)))?;
            self.stream_swaps_in_flight += 1;
            streams.bound = Some(wanted);
        }
        let kind_of = |id: &str| {
            let input = self.config.inputs.iter().find(|input| input.id == id)?;
            match input.source_kind {
                InputSourceKind::BgmDeck => Some(StreamKind::BgmDeck),
                InputSourceKind::FoleyLoops => Some(StreamKind::FoleyLoops),
                InputSourceKind::SeQueue => Some(StreamKind::SeQueue),
                _ => None,
            }
        };
        let table = DeckTable {
            streams: streams
                .slots
                .table()
                .map(|id| id.and_then(|id| Some((id.to_string(), kind_of(id)?)))),
            active_profile: self.config.active_config_profile.clone(),
            block_frames: self.config.audio.buffer_frames,
            sample_rate_hz: self.config.audio.sample_rate,
        };
        if streams.published.as_ref() != Some(&table) {
            streams
                .region
                .replace_table(&table)
                .map_err(|err| EngineError::Ipc(format!("stream input table: {err}")))?;
            streams.published = Some(table);
        }
        Ok(())
    }

    /// Queues the track lists of `next` for the audio thread; `load_file_sources` must follow, as
    /// the new lists have no clips except those that are playing (root ADR 0252). Changes nothing
    /// when a queue is full.
    fn swap_track_lists(&mut self, next: &VoxidConfig) -> Result<(), EngineError> {
        if self.track_lists_in_flight >= TRACK_LIST_RETURN_CAPACITY {
            return Err(EngineError::CommandQueueFull);
        }
        let seq = self.track_list_seq + 1;
        let lists = TrackListState::new(seq, &self.config, next, &self.deck_playback);
        let deck_playback = lists.deck_playback();
        self.cmd_tx
            .push_other(EngineCommand::SwapTrackLists(Box::new(lists)))?;
        self.track_list_seq = seq;
        self.track_lists_in_flight += 1;
        self.deck_playback = deck_playback;
        self.loaded_track_slots.clear();
        Ok(())
    }

    /// What room the command queue has now. The audio thread can only make it more.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn command_room(&mut self) -> CommandRoom {
        self.drain_returned_clips();
        CommandRoom {
            free: self.cmd_tx.free(),
            is_whole: self.cmd_tx.is_empty() && self.track_lists_in_flight == 0,
        }
    }

    /// Whether the queue has room for all commands of a change that sends `commands` and switches
    /// `inputs` to the ON or OFF in `next`. Stops alone always have room (root ADR 0287).
    #[cfg(not(target_arch = "wasm32"))]
    fn has_room_for_commands(
        &self,
        commands: &[EngineCommand],
        inputs: &[(usize, bool)],
        next: &VoxidConfig,
    ) -> bool {
        let (count, are_stops) = self.count_commands(commands, inputs, next);
        are_stops || self.cmd_tx.has_room_for(count)
    }

    /// Whether the queue has room for the swap of the inputs in `plan` and for its rest, which leads
    /// to `next`. Counts all before the first is sent, as the swap is not undone (root ADR 0279).
    #[cfg(not(target_arch = "wasm32"))]
    fn has_room_for_topology(&mut self, plan: &InputTopologyPlan, next: &VoxidConfig) -> bool {
        let rest = match plan.rest() {
            super::ReconcilePlan::LiveCommands {
                commands,
                input_driver_toggles,
                ..
            } => Some(self.count_commands(commands, input_driver_toggles, next).0),
            super::ReconcilePlan::Structural { .. } => {
                self.count_structure(plan.intermediate(), next, false)
            }
            super::ReconcilePlan::NoOp | super::ReconcilePlan::InputTopology(_) => Some(0),
        };
        let swap = input_topology::swap_command_count(plan);
        rest.is_some_and(|rest| {
            let count = (swap + rest).min(DEFAULT_COMMAND_QUEUE_CAPACITY);
            self.cmd_tx.has_room_for(count)
        })
    }

    /// Counts the commands of [`Self::has_room_for_commands`], and tells whether all are stops.
    #[cfg(not(target_arch = "wasm32"))]
    fn count_commands(
        &self,
        commands: &[EngineCommand],
        inputs: &[(usize, bool)],
        next: &VoxidConfig,
    ) -> (usize, bool) {
        let is_stop = |cmd: &&EngineCommand| {
            StopTarget::of(cmd, |node_index| self.is_endpoint_node(node_index)).is_some()
        };
        let stops = commands.iter().filter(is_stop).count();
        let others = commands.len() - stops;
        // Turning a deck off stops it, and turning it on loads its files.
        let (mut deck_stops, mut loads) = (0, 0);
        for &(index, enabled) in inputs {
            let input = next.inputs.get(index);
            let Some(deck) = input.and_then(|input| track_deck_of(input.source_kind)) else {
                continue;
            };
            if enabled {
                loads += deck.tracks(next).len();
            } else {
                deck_stops += match deck {
                    TrackDeck::Bgm => 1,
                    TrackDeck::Foley => self.config.foley_loops.tracks.len(),
                };
            }
        }
        // As in `has_room_for_structure`, too many files are no reason to refuse the change.
        let count = commands.len() + deck_stops;
        let fitting = loads.min(DEFAULT_COMMAND_QUEUE_CAPACITY.saturating_sub(count));
        (count + fitting, others + loads == 0)
    }

    /// Whether the queue has room for what [`Self::reload_config`] and the loading of the files
    /// after it send. `rebuilds` tells that the graph itself is at hand by then.
    #[cfg(not(target_arch = "wasm32"))]
    fn has_room_for_structure(&mut self, next: &VoxidConfig, rebuilds: bool) -> bool {
        self.drain_returned_clips();
        self.count_structure(&self.config, next, rebuilds)
            .is_some_and(|count| count == 0 || self.cmd_tx.has_room_for(count))
    }

    /// Counts the commands that lead from `from` to `next`. `None` when too many track lists are on
    /// their way.
    #[cfg(not(target_arch = "wasm32"))]
    fn count_structure(
        &self,
        from: &VoxidConfig,
        next: &VoxidConfig,
        rebuilds: bool,
    ) -> Option<usize> {
        let swaps_lists = track_lists_differ(from, next);
        let was_on = [
            (TrackDeck::Bgm, from.has_enabled_bgm_deck_input()),
            (TrackDeck::Foley, from.has_enabled_foley_loops_input()),
        ];
        let is_on = [
            next.has_enabled_bgm_deck_input(),
            next.has_enabled_foley_loops_input(),
        ];
        let tracks: usize = was_on
            .into_iter()
            .zip(is_on)
            .filter(|((_, was_on), is_on)| *is_on && (rebuilds || swaps_lists || !was_on))
            .map(|((deck, _), _)| deck.tracks(next).len())
            .sum();
        let count = if rebuilds {
            tracks + next.se_buttons.len()
        } else {
            if swaps_lists && self.track_lists_in_flight >= TRACK_LIST_RETURN_CAPACITY {
                return None;
            }
            let has = |buttons: &[crate::config::SeButtonConfig], id: &str, path: &str| {
                buttons.iter().any(|b| b.id == id && b.asset_path == path)
            };
            let changed = |from: &VoxidConfig, to: &VoxidConfig| {
                let buttons = from.se_buttons.iter();
                buttons
                    .filter(|b| !has(&to.se_buttons, &b.id, &b.asset_path))
                    .count()
            };
            // Graph, snapshot, clearing and setting the ducking rules, and the track lists.
            let swaps = 4 + next.ducking.len().min(super::MAX_DUCKING_RULES);
            swaps + tracks + changed(from, next) + changed(next, from)
        };
        // More files than the queue holds are reported as faults of the files, not refused: such a
        // change would never fit.
        Some(count.min(DEFAULT_COMMAND_QUEUE_CAPACITY))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_file_sources_with_warnings(&mut self) {
        for (id, err) in self.load_file_sources(&crate::file_source::SymphoniaAudioDecoder) {
            self.push_backend_warning(format!("failed to load audio file for `{id}`: {err}"));
        }
    }

    /// Validates `next` and applies it to the running graph without dropping previous state on error.
    pub fn reload_config(&mut self, next: VoxidConfig) -> Result<(), EngineError> {
        self.drain_returned_graphs();
        self.drain_returned_clips();
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = next.normalized();

        if only_se_buttons_changed(&self.config, &norm)
            && self.config.se_buttons.len() <= SE_FIXED_SLOT_CAPACITY
            && norm.se_buttons.len() <= SE_FIXED_SLOT_CAPACITY
        {
            self.apply_se_slot_diff(&norm)?;
            self.config_revision = self.config_revision.wrapping_add(1);
            self.config = norm;
            return Ok(());
        }

        let mut command_only_stops = self.command_only_stops.clone();
        command_only_stops.retain_for(&norm);
        let audible = command_only_stops.laid_over(&norm);
        let snapshot = config_to_snapshot(&audible)?;
        let next_node_map = build_graph_node_index_map(&norm);
        let next_node_group_map = build_graph_node_group_index_map(&norm);
        let rebuilt_graph = if let Some(ref mut g) = self.graph {
            g.rebuild_from_config(&audible)?;
            g.discard_track_lists_through(self.track_list_seq);
            self.cmd_tx.renumber();
            self.se_queue_telemetry = g.se_queue_telemetry().to_vec();
            self.deck_playback = g.deck_playback();
            self.graph_generation = self.graph_generation.wrapping_add(1);
            true
        } else if only_track_lists_differ(&self.config, &norm) {
            self.swap_track_lists(&norm)?;
            false
        } else {
            if norm.graph.is_some() {
                let compiled = CompiledAudioGraph::compile(
                    &audible,
                    norm.audio.buffer_frames.max(1) as usize,
                )?;
                self.cmd_tx
                    .push_other(EngineCommand::SwapCompiledGraph(compiled))?;
            } else {
                self.cmd_tx.push_other(EngineCommand::ClearCompiledGraph)?;
            }
            self.cmd_tx
                .push_other(EngineCommand::ApplySnapshot(snapshot))?;
            self.cmd_tx.push_other(EngineCommand::ClearDuckingRules)?;
            for (index, rule) in super::compile_ducking_rules(&norm).into_iter().enumerate() {
                self.cmd_tx
                    .push_other(EngineCommand::SetDuckingRule { index, rule })?;
            }
            // The driver kept the graph, as while it restarts. The next swap maps the tracks from
            // the lists of `self.config`, so the graph must have the same lists.
            if track_lists_differ(&self.config, &norm) {
                self.swap_track_lists(&norm)?;
            }
            false
        };
        let (input_id_map, bus_id_map, group_id_map) = build_id_maps(&norm);
        if rebuilt_graph || norm.se_buttons.len() > SE_FIXED_SLOT_CAPACITY {
            self.se_slot_assignments = initial_se_slot_assignments(&norm);
        } else {
            self.apply_se_slot_diff(&norm)?;
        }
        let (bgm_track_index_map, se_queue_index_map, se_button_clip_map) =
            build_bgm_se_maps(&norm, &self.se_slot_assignments);
        self.input_id_map = input_id_map;
        self.bus_id_map = bus_id_map;
        self.group_id_map = group_id_map;
        self.bgm_track_index_map = bgm_track_index_map;
        self.foley_track_index_map = build_track_index_map(&norm.foley_loops.tracks);
        self.se_queue_index_map = se_queue_index_map;
        self.se_button_clip_map = se_button_clip_map;
        self.graph_node_index_map = next_node_map;
        self.graph_node_group_index_map = next_node_group_map;
        self.sync_virtual_device_names_to_backend(&norm);
        if self.config != norm {
            self.config_revision = self.config_revision.wrapping_add(1);
        }
        self.command_only_stops = command_only_stops;
        self.config = norm;
        self.sync_virtual_toggles_now();
        Ok(())
    }

    /// Attaches an OS virtual device backend on a non-audio control thread and syncs
    /// configured `Virtual` devices to it. Failures are recorded as non-fatal warnings.
    pub fn attach_virtual_backend(&mut self, backend: Box<dyn AudioBackend>) {
        self.attach_backend(backend, None);
    }

    /// Like [`Self::attach_virtual_backend`], for a backend that takes the `DeviceId` as the slot
    /// number. The devices get their slots from `slots` (root ADR 0288).
    pub fn attach_virtual_backend_with_slots(
        &mut self,
        backend: Box<dyn AudioBackend>,
        slots: VirtualSlotTable,
    ) {
        self.attach_backend(backend, Some(slots));
    }

    fn attach_backend(&mut self, backend: Box<dyn AudioBackend>, slots: Option<VirtualSlotTable>) {
        self.virtual_backend = Some(backend);
        self.virtual_backend_devices.clear();
        self.virtual_toggles.clear();
        self.virtual_slots = slots;
        let cfg = self.config.clone();
        self.sync_virtual_device_names_to_backend(&cfg);
    }

    /// The slots given out so far, if the backend takes them from a table (root ADR 0288).
    #[must_use]
    pub const fn virtual_slots(&self) -> Option<&VirtualSlotTable> {
        self.virtual_slots.as_ref()
    }

    /// Slots of the devices that the backend has published. The I/O driver moves their sound
    /// through the same slots (root ADR 0288).
    #[must_use]
    pub fn virtual_slot_map(&self) -> VirtualSlotMap {
        if self.virtual_slots.is_none() {
            return VirtualSlotMap::new();
        }
        self.virtual_backend_devices
            .iter()
            .map(|(device, id)| (device.clone(), id.0 as usize))
            .collect()
    }

    /// Records an external non-fatal OS virtual device backend warning.
    pub fn push_backend_warning(&mut self, warning: impl Into<String>) {
        self.backend_warnings.push(warning.into());
    }

    /// Drains non-fatal OS virtual device synchronization warnings.
    pub fn take_backend_warnings(&mut self) -> Vec<String> {
        if let Some(backend) = self.virtual_backend.as_mut() {
            self.backend_warnings.extend(backend.take_warnings());
        }
        core::mem::take(&mut self.backend_warnings)
    }

    /// Returns the deterministic `(direction, config_id) -> DeviceId` map for virtual devices
    /// registered with the attached backend (ADR 0190).
    #[must_use]
    pub fn virtual_backend_device_ids(&self) -> &BTreeMap<(DeviceDirection, String), DeviceId> {
        &self.virtual_backend_devices
    }

    /// Returns the devices currently registered in the attached virtual backend, if any.
    #[must_use]
    pub fn virtual_backend_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.virtual_backend
            .as_ref()
            .map(|b| b.list_devices())
            .unwrap_or_default()
    }

    fn allocate_virtual_device_id(&self, _direction: DeviceDirection) -> DeviceId {
        let mut candidate: u32 = 0;
        loop {
            let in_use = self
                .virtual_backend_devices
                .values()
                .any(|id| id.0 == candidate);
            if !in_use {
                return DeviceId(candidate);
            }
            candidate = candidate.saturating_add(1);
        }
    }

    fn sync_virtual_toggles_now(&mut self) {
        // The browser has no `Instant`, and no virtual device.
        if !self.virtual_toggles.is_empty() {
            self.sync_virtual_toggles(std::time::Instant::now());
        }
    }

    /// Switches the virtual devices in the backend as in the configuration: ON at once, and OFF
    /// after one second, when the bus has faded out (root ADR 0290). A switch that fails gives one
    /// warning, and is tried again after some seconds. Whoever owns the runtime calls it
    /// regularly, outside the audio thread.
    pub fn sync_virtual_toggles(&mut self, now: std::time::Instant) {
        let Some(backend) = self.virtual_backend.as_mut() else {
            return;
        };
        let inputs = self.config.inputs.iter().filter_map(|input| {
            (input.source_kind == InputSourceKind::Virtual).then_some((
                DeviceDirection::Input,
                &input.id,
                input.enabled,
            ))
        });
        let outputs = self.config.outputs.iter().filter_map(|output| {
            (output.target_kind == OutputTargetKind::Virtual).then_some((
                DeviceDirection::Output,
                &output.id,
                output.enabled,
            ))
        });
        for (direction, id, enabled) in inputs.chain(outputs) {
            let key = (direction, id.clone());
            let Some(&dev_id) = self.virtual_backend_devices.get(&key) else {
                continue;
            };
            if !self.virtual_toggles.is_due(&key, enabled, now) {
                continue;
            }
            match backend.set_device_enabled(dev_id, enabled) {
                Ok(()) => self.virtual_toggles.switched(&key, enabled),
                Err(err) => {
                    if self.virtual_toggles.failed(&key, now) {
                        self.backend_warnings.push(format!(
                            "virtual device `{id}` OS enabled sync failed: {err}"
                        ));
                    }
                }
            }
        }
    }

    fn sync_virtual_device_names_to_backend(&mut self, norm: &VoxidConfig) {
        if self.virtual_backend.is_none() {
            return;
        }
        let slots = self.virtual_slots.as_mut().map(|table| table.assign(norm));
        let mut desired: Vec<(DeviceDirection, String, String, bool)> = Vec::new();
        for input in &norm.inputs {
            if input.source_kind == InputSourceKind::Virtual {
                desired.push((
                    DeviceDirection::Input,
                    input.id.clone(),
                    input.name.clone(),
                    input.enabled,
                ));
            }
        }
        for output in &norm.outputs {
            if output.target_kind == OutputTargetKind::Virtual {
                desired.push((
                    DeviceDirection::Output,
                    output.id.clone(),
                    output.name.clone(),
                    output.enabled,
                ));
            }
        }

        let stale: Vec<(DeviceDirection, String, DeviceId)> = self
            .virtual_backend_devices
            .iter()
            .filter(|((dir, cfg_id), _)| {
                !desired
                    .iter()
                    .any(|(d_dir, d_id, _, _)| d_dir == dir && d_id == cfg_id)
            })
            .map(|((dir, cfg_id), dev_id)| (*dir, cfg_id.clone(), *dev_id))
            .collect();

        for (dir, cfg_id, dev_id) in stale {
            if let Some(backend) = self.virtual_backend.as_mut()
                && let Err(err) = backend.remove_device(dev_id)
            {
                self.backend_warnings.push(format!(
                    "virtual device `{cfg_id}` OS removal failed: {err}"
                ));
            }
            let key = (dir, cfg_id);
            self.virtual_toggles.remove(&key);
            self.virtual_backend_devices.remove(&key);
        }

        let buffer_frames = (norm.audio.buffer_frames as usize).max(64);
        for (dir, cfg_id, name, enabled) in desired {
            let key = (dir, cfg_id.clone());
            if let Some(&dev_id) = self.virtual_backend_devices.get(&key) {
                if let Some(backend) = self.virtual_backend.as_mut()
                    && let Err(err) = backend.rename_device(dev_id, &name)
                {
                    self.backend_warnings.push(format!(
                        "virtual device `{cfg_id}` OS name sync failed: {err}"
                    ));
                }
            } else {
                let dev_id = match &slots {
                    None => self.allocate_virtual_device_id(dir),
                    Some(slots) => match slots.get(&key) {
                        Some(&slot) => DeviceId(slot as u32),
                        None => {
                            let err = AudioBackendError::CapacityExceeded(dir);
                            self.backend_warnings.push(format!(
                                "virtual device `{cfg_id}` OS registration failed: {err}"
                            ));
                            continue;
                        }
                    },
                };
                let spec = VirtualDeviceSpec {
                    id: dev_id,
                    name,
                    direction: dir,
                    format: AudioFormat::stereo_48khz(buffer_frames),
                    enabled,
                };
                if let Some(backend) = self.virtual_backend.as_mut() {
                    match backend.add_device(spec) {
                        Ok(()) => {
                            self.virtual_toggles.add(key.clone(), enabled);
                            self.virtual_backend_devices.insert(key, dev_id);
                        }
                        Err(err) => {
                            self.backend_warnings.push(format!(
                                "virtual device `{cfg_id}` OS registration failed: {err}"
                            ));
                        }
                    }
                }
            }
        }
    }

    /// Marks the runtime as stopped.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Updates a specific input device's parametric EQ and pushes a zero-alloc update command (ADR 0040).
    pub fn set_input_eq(
        &mut self,
        id: &str,
        eq: crate::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let input_id = self
            .input_id(id)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown input `{id}`")))?;
        let norm_eq = eq.normalized();
        let snap = super::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.send_command(EngineCommand::SetInputEq {
            id: input_id,
            eq: snap,
        })?;
        if let Some(dev) = self.config.inputs.iter_mut().find(|d| d.id == id) {
            dev.eq = norm_eq;
        }
        Ok(())
    }

    /// Updates a specific output bus's parametric EQ and pushes a zero-alloc update command (ADR 0040).
    pub fn set_bus_eq(
        &mut self,
        id: &str,
        eq: crate::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let bus_id = self
            .bus_id(id)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown output bus `{id}`")))?;
        let norm_eq = eq.normalized();
        let snap = super::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.send_command(EngineCommand::SetBusEq {
            id: bus_id,
            eq: snap,
        })?;
        if let Some(dev) = self.config.outputs.iter_mut().find(|d| d.id == id) {
            dev.eq = norm_eq;
        }
        Ok(())
    }

    /// Updates the master parametric EQ and pushes a zero-alloc update command (ADR 0040).
    pub fn set_master_eq(
        &mut self,
        eq: crate::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        let snap = super::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.send_command(EngineCommand::SetMasterEq { eq: snap })?;
        self.config.master_eq = norm_eq;
        Ok(())
    }

    /// Resolves a [`RecordingTarget`] to an audio-thread [`RecordingTap`].
    pub fn resolve_recording_tap(
        &self,
        target: &RecordingTarget,
    ) -> Result<RecordingTap, EngineError> {
        match target {
            RecordingTarget::MonitorOutput => Ok(RecordingTap::MonitorOutput),
            RecordingTarget::Input { id } => {
                if !is_recording_target_active(&self.config, target) {
                    return Err(EngineError::InvalidConfig(format!(
                        "recording input `{id}` is inactive or unknown"
                    )));
                }
                self.input_id(id).map(RecordingTap::Input).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("unknown recording input `{id}`"))
                })
            }
            RecordingTarget::OutputBus { id } => {
                if !is_recording_target_active(&self.config, target) {
                    return Err(EngineError::InvalidConfig(format!(
                        "recording output bus `{id}` is inactive or unknown"
                    )));
                }
                self.bus_id(id).map(RecordingTap::OutputBus).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("unknown recording output bus `{id}`"))
                })
            }
        }
    }

    /// Updates `config.recording.output_dir` after validating it.
    pub fn set_recording_output_dir(
        &mut self,
        output_dir: Option<String>,
    ) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.recording.output_dir = output_dir;
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config.recording.output_dir = next.recording.output_dir;
        Ok(())
    }

    /// Starts recording audio to a 32-bit IEEE float WAV file in the configured output directory.
    #[cfg(feature = "fs")]
    pub fn start_recording(
        &mut self,
        config_path: &Path,
        target_override: Option<RecordingTarget>,
    ) -> Result<String, EngineError> {
        if self.recording_writer.is_some() {
            return Err(EngineError::InvalidConfig(
                "recording is already active".to_string(),
            ));
        }
        if self.pending_recording_stop
            || (self.recording_error.is_some() && self.recording_telemetry.is_active())
        {
            return Err(EngineError::InvalidConfig(
                "the audio thread is still stopping the previous recording".to_string(),
            ));
        }
        let target = target_override.unwrap_or_else(|| self.config.recording.target.clone());
        let tap = self.resolve_recording_tap(&target)?;
        let output_dir = crate::fs::resolve_recording_dir(
            config_path,
            self.config.recording.output_dir.as_deref(),
        );
        let consumer = self.recording_consumer.take().ok_or_else(|| {
            EngineError::InvalidConfig("recording consumer is unavailable".to_string())
        })?;
        let (waveform_tx, waveform_rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
        let writer = RecordingWriter::start_with_waveform(consumer, &output_dir, waveform_tx)?;
        let path_str = writer.path().display().to_string();
        if let Err(err) = self.send_command(EngineCommand::StartRecording { tap }) {
            if let Ok((restored, _)) = writer.stop() {
                self.recording_consumer = Some(restored);
            }
            return Err(err);
        }
        self.recording_writer = Some(writer);
        self.recording_error = None;
        #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
        {
            self.recording_closed_by_loss = false;
        }
        self.recording_wf_rx = Some(waveform_rx);
        self.prev_recording_output_path = self.recording_output_path.replace(path_str.clone());
        Ok(path_str)
    }

    /// Returns [`EngineError::UnsupportedTarget`] when `fs` support is disabled (e.g. `wasm32`).
    #[cfg(not(feature = "fs"))]
    pub fn start_recording(
        &mut self,
        config_path: &Path,
        target_override: Option<RecordingTarget>,
    ) -> Result<String, EngineError> {
        let _ = (config_path, target_override);
        Err(EngineError::UnsupportedTarget(
            "audio recording requires filesystem support (`fs` feature)".to_string(),
        ))
    }

    /// Stops the active recording, finalizes the WAV header, and returns the summary.
    #[cfg(feature = "fs")]
    pub fn stop_recording(&mut self) -> Result<RecordingSummary, EngineError> {
        let writer = self.recording_writer.take().ok_or_else(|| {
            self.recording_error
                .clone()
                .unwrap_or_else(|| EngineError::InvalidConfig("no active recording".to_string()))
        })?;
        self.pending_recording_stop = self.send_command(EngineCommand::StopRecording).is_err();
        let mut current_path = writer.current_path();
        let result = writer
            .stop_recovering_consumer()
            .and_then(|(consumer, path, summary)| {
                self.recording_consumer = Some(consumer);
                current_path = path;
                summary
            });
        let summary = match result {
            Ok(summary) => summary,
            Err(err) => {
                self.prev_recording_output_path = None;
                self.recording_output_path = Some(current_path.display().to_string());
                self.recording_error = Some(err.clone());
                return Err(err);
            }
        };
        if summary.frames_written == 0 {
            self.recording_output_path = self.prev_recording_output_path.take();
        } else {
            self.prev_recording_output_path = None;
            self.recording_output_path = Some(summary.last_path.display().to_string());
        }
        Ok(summary)
    }

    /// Closes the recording because its audio is lost, or does nothing without one (root ADR 0289).
    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    pub(crate) fn close_lost_recording(&mut self) -> Option<Result<RecordingSummary, EngineError>> {
        self.recording_writer.as_ref()?;
        self.recording_closed_by_loss = true;
        Some(self.stop_recording())
    }

    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    pub(crate) const fn is_recording_closed_by_loss(&self) -> bool {
        self.recording_closed_by_loss
    }

    /// Whether a recording is being written, also after the audio that it records was lost.
    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    pub(crate) const fn has_recording_file(&self) -> bool {
        self.recording_writer.is_some()
    }

    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    pub(crate) const fn recording_error(&self) -> Option<&EngineError> {
        self.recording_error.as_ref()
    }

    /// Reaps a writer that has exited on its own and reports the recording failure.
    #[cfg(feature = "fs")]
    pub fn poll_recording_failure(&mut self) -> Option<EngineError> {
        if self.pending_recording_stop {
            self.pending_recording_stop = self.send_command(EngineCommand::StopRecording).is_err();
        }
        if self
            .recording_writer
            .as_ref()
            .is_some_and(RecordingWriter::is_finished)
        {
            return self.stop_recording().err();
        }
        None
    }

    /// Returns [`EngineError::UnsupportedTarget`] when `fs` support is disabled (e.g. `wasm32`).
    #[cfg(not(feature = "fs"))]
    pub fn stop_recording(&mut self) -> Result<String, EngineError> {
        Err(EngineError::UnsupportedTarget(
            "audio recording requires filesystem support (`fs` feature)".to_string(),
        ))
    }
}

fn build_id_maps(
    config: &VoxidConfig,
) -> (
    BTreeMap<String, InputId>,
    BTreeMap<String, BusId>,
    BTreeMap<String, GroupId>,
) {
    let input_id_map = config
        .inputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.clone(), InputId(i as u32)))
        .collect();
    let bus_id_map = config
        .outputs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.clone(), BusId(i as u32)))
        .collect();
    let group_id_map = config
        .groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.clone(), GroupId(i as u32)))
        .collect();
    (input_id_map, bus_id_map, group_id_map)
}

fn build_graph_node_index_map(config: &VoxidConfig) -> BTreeMap<String, usize> {
    let Some(ref graph) = config.graph else {
        return BTreeMap::new();
    };
    let Ok(sorted) = graph.sorted_node_ids(&config.inputs, &config.outputs) else {
        return BTreeMap::new();
    };
    sorted
        .into_iter()
        .enumerate()
        .map(|(idx, id)| (id, idx))
        .collect()
}

fn build_graph_node_group_index_map(config: &VoxidConfig) -> BTreeMap<String, usize> {
    let Some(ref graph) = config.graph else {
        return BTreeMap::new();
    };
    graph
        .node_groups
        .iter()
        .enumerate()
        .map(|(idx, g)| (g.id.clone(), idx))
        .collect()
}

fn build_se_button_clip_map(
    config: &VoxidConfig,
    se_slot_assignments: &[Option<String>],
) -> BTreeMap<String, usize> {
    let slot_by_id: BTreeMap<&str, usize> = se_slot_assignments
        .iter()
        .enumerate()
        .filter_map(|(idx, slot)| slot.as_deref().map(|id| (id, idx)))
        .collect();
    let mut se_button_clip_map = BTreeMap::new();
    for btn in &config.se_buttons {
        if let Some(&idx) = slot_by_id.get(btn.id.as_str()) {
            se_button_clip_map.insert(btn.id.clone(), idx);
            se_button_clip_map
                .entry(btn.asset_path.clone())
                .or_insert(idx);
        }
    }
    se_button_clip_map
}

fn build_track_index_map(tracks: &[AudioTrackConfig]) -> BTreeMap<String, usize> {
    tracks
        .iter()
        .enumerate()
        .map(|(idx, t)| (t.id.clone(), idx))
        .collect()
}

fn build_bgm_se_maps(
    config: &VoxidConfig,
    se_slot_assignments: &[Option<String>],
) -> (
    BTreeMap<String, usize>,
    BTreeMap<String, usize>,
    BTreeMap<String, usize>,
) {
    let bgm_track_index_map = build_track_index_map(&config.bgm_deck.tracks);
    let se_queue_index_map = config
        .se_queues
        .iter()
        .enumerate()
        .map(|(idx, q)| (q.id.clone(), idx))
        .collect();
    let se_button_clip_map = build_se_button_clip_map(config, se_slot_assignments);
    (bgm_track_index_map, se_queue_index_map, se_button_clip_map)
}

impl AudioEngineRuntime {
    /// Looks up the playback slot of a `bgm_deck.tracks` id.
    #[must_use]
    pub fn bgm_track_index(&self, track_id: &str) -> Option<usize> {
        self.bgm_track_index_map.get(track_id).copied()
    }

    /// Looks up the SE queue index for a configured queue id.
    #[must_use]
    pub fn se_queue_index(&self, queue_id: &str) -> Option<usize> {
        self.se_queue_index_map.get(queue_id).copied()
    }

    /// Looks up the pre-decoded SE clip index for a button id or asset path.
    #[must_use]
    pub fn se_button_clip_index(&self, button_or_asset_id: &str) -> Option<usize> {
        self.se_button_clip_map.get(button_or_asset_id).copied()
    }

    fn ensure_bgm_deck_enabled(&self) -> Result<(), EngineError> {
        if !self.config.has_enabled_bgm_deck_input() {
            return Err(EngineError::InvalidConfig(
                "no enabled BGM Deck input configured".to_string(),
            ));
        }
        Ok(())
    }

    /// Enqueues a raw command from an IPC client, applying the same deck checks as the dedicated
    /// BGM and foley requests (ADR 0223).
    pub fn send_client_command(&mut self, cmd: EngineCommand) -> Result<(), EngineError> {
        match cmd {
            EngineCommand::BgmPlay { .. } | EngineCommand::BgmSwitch { .. } => {
                self.ensure_bgm_deck_enabled()?;
            }
            EngineCommand::FoleyLoopPlay { playing: true, .. } => {
                self.ensure_foley_loops_enabled()?;
            }
            _ => {}
        }
        let changes = stop_changes(&cmd);
        let is_snapshot = matches!(cmd, EngineCommand::ApplySnapshot(_));
        match self.send_command(cmd) {
            Err(EngineError::CommandQueueFull) if is_snapshot => {
                return Err(self.send_stops_of_snapshot(&changes));
            }
            sent => sent?,
        }
        self.command_only_stops.receive(&changes, &self.config);
        Ok(())
    }

    /// Sends the OFF and mutes of a refused snapshot that are new, and returns the error for the
    /// client (root ADR 0287).
    fn send_stops_of_snapshot(&mut self, changes: &[StopChange]) -> EngineError {
        let Ok(audible) = config_to_snapshot(&self.command_only_stops.laid_over(&self.config))
        else {
            return EngineError::CommandQueueFull;
        };
        let is_stopped = |change: &StopChange| {
            let index = change.index;
            match (change.kind, change.value) {
                (ChannelKind::Input, StopValue::Off(_)) => {
                    audible.inputs.iter().any(|i| i.id.0 == index && !i.enabled)
                }
                (ChannelKind::Input, StopValue::Muted(_)) => {
                    audible.inputs.iter().any(|i| i.id.0 == index && i.muted)
                }
                (ChannelKind::Output, _) => {
                    audible.buses.iter().any(|b| b.id.0 == index && b.muted)
                }
                (ChannelKind::Group, StopValue::Off(_)) => {
                    audible.groups.iter().any(|g| g.id.0 == index && !g.enabled)
                }
                (ChannelKind::Group, StopValue::Muted(_)) => {
                    audible.groups.iter().any(|g| g.id.0 == index && g.muted)
                }
            }
        };
        let mut sent = Vec::new();
        for change in changes {
            let Some(stop) = change.stop_command().filter(|_| !is_stopped(change)) else {
                continue;
            };
            if self.send_command(stop).is_ok() {
                sent.push(*change);
            }
        }
        if sent.is_empty() {
            return EngineError::CommandQueueFull;
        }
        self.command_only_stops.receive(&sent, &self.config);
        EngineError::OnlyStopsApplied(Box::new(EngineError::CommandQueueFull))
    }

    fn ensure_foley_loops_enabled(&self) -> Result<(), EngineError> {
        if !self.config.has_enabled_foley_loops_input() {
            return Err(EngineError::InvalidConfig(
                "no enabled Foley Loops input configured".to_string(),
            ));
        }
        Ok(())
    }

    /// Starts or stops one foley loop track (ADR 0223).
    pub fn foley_play(&mut self, track_id: &str, playing: bool) -> Result<(), EngineError> {
        self.ensure_foley_loops_enabled()?;
        let track_idx = self
            .foley_track_index_map
            .get(track_id)
            .copied()
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!("unknown foley loop `{track_id}`"))
            })?;
        self.send_command(EngineCommand::FoleyLoopPlay { track_idx, playing })
    }

    fn ensure_se_queue_enabled(&self, queue_id: &str) -> Result<(), EngineError> {
        if !self.config.is_se_queue_input_enabled(queue_id) {
            return Err(EngineError::InvalidConfig(format!(
                "no enabled SeQueue input configured for queue `{queue_id}`"
            )));
        }
        Ok(())
    }

    /// Starts or resumes BGM deck playback.
    pub fn bgm_play(
        &mut self,
        track_id: Option<&str>,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        let track_idx = match track_id {
            Some(id) => {
                let idx = self.bgm_track_index(id).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("unknown BGM track `{id}`"))
                })?;
                Some(idx)
            }
            None => self
                .config
                .bgm_deck
                .active_track_id
                .as_deref()
                .and_then(|id| self.bgm_track_index(id)),
        };
        let mode = mode.unwrap_or(self.config.bgm_deck.transition_mode);
        let fade = BgmDeckConfig::clamp_fade_seconds(
            fade_seconds.unwrap_or(self.config.bgm_deck.fade_seconds),
        );
        self.send_command(EngineCommand::BgmPlay {
            track_idx,
            mode,
            fade_seconds: fade,
        })?;
        if let Some(id) = track_id {
            self.config.bgm_deck.active_track_id = Some(id.to_string());
        }
        self.config.bgm_deck.transition_mode = mode;
        self.config.bgm_deck.fade_seconds = fade;
        Ok(())
    }

    /// Stops BGM deck playback (instant or fade out).
    pub fn bgm_stop(
        &mut self,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        let mode = mode.unwrap_or(self.config.bgm_deck.transition_mode);
        let fade = BgmDeckConfig::clamp_fade_seconds(
            fade_seconds.unwrap_or(self.config.bgm_deck.fade_seconds),
        );
        self.send_command(EngineCommand::BgmStop {
            mode,
            fade_seconds: fade,
        })
    }

    /// Switches the active BGM track with instant or fade transition.
    pub fn bgm_switch(
        &mut self,
        track_id: &str,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        let track_idx = self
            .bgm_track_index(track_id)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown BGM track `{track_id}`")))?;
        let mode = mode.unwrap_or(self.config.bgm_deck.transition_mode);
        let fade = BgmDeckConfig::clamp_fade_seconds(
            fade_seconds.unwrap_or(self.config.bgm_deck.fade_seconds),
        );
        self.send_command(EngineCommand::BgmSwitch {
            track_idx,
            mode,
            fade_seconds: fade,
        })?;
        self.config.bgm_deck.active_track_id = Some(track_id.to_string());
        self.config.bgm_deck.transition_mode = mode;
        self.config.bgm_deck.fade_seconds = fade;
        Ok(())
    }

    /// Sets the default BGM fade duration in seconds (clamped to `0.1..=10.0`).
    pub fn bgm_set_fade(&mut self, fade_seconds: f32) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        if !fade_seconds.is_finite() {
            return Err(EngineError::InvalidConfig(format!(
                "fade_seconds must be finite, got {fade_seconds}"
            )));
        }
        let clamped = BgmDeckConfig::clamp_fade_seconds(fade_seconds);
        self.send_command(EngineCommand::BgmSetFade {
            fade_seconds: clamped,
        })?;
        self.config.bgm_deck.fade_seconds = clamped;
        Ok(())
    }

    /// Enqueues an SE clip onto `queue_id` by button id or asset path.
    pub fn se_enqueue(
        &mut self,
        queue_id: &str,
        button_or_asset_id: &str,
    ) -> Result<(), EngineError> {
        self.ensure_se_queue_enabled(queue_id)?;
        let queue_idx = self
            .se_queue_index(queue_id)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown SE queue `{queue_id}`")))?;
        let clip_idx = self
            .se_button_clip_index(button_or_asset_id)
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!(
                    "unknown SE button or asset `{button_or_asset_id}`"
                ))
            })?;
        self.send_command(EngineCommand::SeEnqueue {
            queue_idx,
            clip_idx,
        })
    }

    /// Clears all waiting SE clips in `queue_id`.
    pub fn se_clear_queue(&mut self, queue_id: &str) -> Result<(), EngineError> {
        self.ensure_se_queue_enabled(queue_id)?;
        let queue_idx = self
            .se_queue_index(queue_id)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown SE queue `{queue_id}`")))?;
        self.send_command(EngineCommand::SeClearQueue { queue_idx })
    }

    /// Returns lock-free status snapshots for all queues (or a specific `queue_id`).
    pub fn se_queue_status(
        &self,
        queue_id: Option<&str>,
    ) -> Result<Vec<SeQueueStatusEntry>, EngineError> {
        if let Some(id) = queue_id {
            let idx = self
                .se_queue_index(id)
                .ok_or_else(|| EngineError::InvalidConfig(format!("unknown SE queue `{id}`")))?;
            let q = &self.config.se_queues[idx];
            let tel = self.se_queue_telemetry.get(idx);
            return Ok(vec![SeQueueStatusEntry {
                queue_id: q.id.clone(),
                name: q.name.clone(),
                active: tel.map_or(0, |t| t.active.load(Ordering::Relaxed)),
                queued: tel.map_or(0, |t| t.queued.load(Ordering::Relaxed)),
                capacity: q.max_queue_len,
                rejected: tel.map_or(0, |t| t.rejected.load(Ordering::Relaxed)),
            }]);
        }
        Ok(self
            .config
            .se_queues
            .iter()
            .enumerate()
            .map(|(idx, q)| {
                let tel = self.se_queue_telemetry.get(idx);
                SeQueueStatusEntry {
                    queue_id: q.id.clone(),
                    name: q.name.clone(),
                    active: tel.map_or(0, |t| t.active.load(Ordering::Relaxed)),
                    queued: tel.map_or(0, |t| t.queued.load(Ordering::Relaxed)),
                    capacity: q.max_queue_len,
                    rejected: tel.map_or(0, |t| t.rejected.load(Ordering::Relaxed)),
                }
            })
            .collect())
    }

    /// Handles BGM/SE [`IpcRequest`] variants, returning `None` for unrelated requests.
    pub fn handle_bgm_se_ipc_request(&mut self, req: &IpcRequest) -> Option<IpcResponse> {
        let to_resp = |res: Result<(), EngineError>| match res {
            Ok(()) => IpcResponse::Ok,
            Err(err) => IpcResponse::Error {
                code: "bgm_se_error".to_string(),
                message: err.to_string(),
            },
        };
        match req {
            IpcRequest::BgmPlay {
                track_id,
                mode,
                fade_seconds,
            } => Some(to_resp(self.bgm_play(
                track_id.as_deref(),
                *mode,
                *fade_seconds,
            ))),
            IpcRequest::BgmStop { mode, fade_seconds } => {
                Some(to_resp(self.bgm_stop(*mode, *fade_seconds)))
            }
            IpcRequest::BgmSwitch {
                track_id,
                mode,
                fade_seconds,
            } => Some(to_resp(self.bgm_switch(track_id, *mode, *fade_seconds))),
            IpcRequest::BgmSetFade { fade_seconds } => {
                Some(to_resp(self.bgm_set_fade(*fade_seconds)))
            }
            IpcRequest::FoleyPlay { track_id, playing } => {
                Some(to_resp(self.foley_play(track_id, *playing)))
            }
            IpcRequest::SeEnqueue {
                queue_id,
                button_or_asset_id,
            } => Some(to_resp(self.se_enqueue(queue_id, button_or_asset_id))),
            IpcRequest::SeClearQueue { queue_id } => Some(to_resp(self.se_clear_queue(queue_id))),
            IpcRequest::SeQueueStatus { queue_id } => {
                Some(match self.se_queue_status(queue_id.as_deref()) {
                    Ok(entries) => IpcResponse::SeQueueStatus(entries),
                    Err(err) => IpcResponse::Error {
                        code: "se_queue_not_found".to_string(),
                        message: err.to_string(),
                    },
                })
            }
            IpcRequest::PlaybackStatus => Some(IpcResponse::Playback(self.playback_snapshot())),
            _ => None,
        }
    }
}

/// Applies `desired` onto `runtime` (and an optional `io_driver`) via
/// [`super::EngineReconciler::diff`], returning the executed [`super::ReconcilePlan`].
#[cfg(not(target_arch = "wasm32"))]
pub fn commit_config_on_runtime(
    runtime: &mut AudioEngineRuntime,
    desired: VoxidConfig,
    io_driver: Option<&mut dyn crate::io::ReconfigurableIo>,
) -> Result<super::ReconcilePlan, EngineError> {
    commit_config_on_runtime_with_crossfade(runtime, desired, io_driver, None)
}

/// Applies `desired` onto `runtime` using `crossfade_ms` as the linear ramp duration
/// for live parameter commands (ADR 0161).
///
/// When the command queue has no room for the change, the devices do not respond, or a change of
/// streams comes while they are being opened again, only its OFF and mutes are applied, and the
/// result is [`EngineError::OnlyStopsApplied`] (root ADR 0279, root ADR 0287, root ADR 0289).
#[cfg(not(target_arch = "wasm32"))]
pub fn commit_config_on_runtime_with_crossfade(
    runtime: &mut AudioEngineRuntime,
    desired: VoxidConfig,
    mut io_driver: Option<&mut dyn crate::io::ReconfigurableIo>,
    crossfade_ms: Option<f32>,
) -> Result<super::ReconcilePlan, EngineError> {
    match commit_whole_config(
        runtime,
        &desired,
        io_driver.as_mut().map(|io| &mut **io as _),
        crossfade_ms,
    ) {
        Err(
            reason @ (EngineError::CommandQueueFull
            | EngineError::IoRecoveryStalled
            | EngineError::IoRecovering),
        ) => commit_only_stops(runtime, &desired, io_driver, reason),
        result => result,
    }
}

/// Like [`commit_config_on_runtime`], but changes nothing at all when the command queue has no
/// room, for a configuration that a file and not a client brings (root ADR 0287).
#[cfg(not(target_arch = "wasm32"))]
pub fn commit_whole_config_on_runtime(
    runtime: &mut AudioEngineRuntime,
    desired: &VoxidConfig,
    io_driver: Option<&mut dyn crate::io::ReconfigurableIo>,
) -> Result<super::ReconcilePlan, EngineError> {
    commit_whole_config(runtime, desired, io_driver, None)
}

/// Applies the OFF and mutes of `desired`, which was refused for `reason`.
#[cfg(not(target_arch = "wasm32"))]
fn commit_only_stops(
    runtime: &mut AudioEngineRuntime,
    desired: &VoxidConfig,
    io_driver: Option<&mut dyn crate::io::ReconfigurableIo>,
    reason: EngineError,
) -> Result<super::ReconcilePlan, EngineError> {
    use super::{EngineReconciler, ReconcilePlan};

    // With the graph nodes that follow their devices. Taken before the stops change the nodes, which
    // would make an old node of `desired` look like a change.
    let whole = EngineReconciler::sync_endpoints(runtime.config(), desired)?;
    let stops = super::with_stops_of(runtime.config(), desired)?;
    if stops == *runtime.config() {
        return Err(reason);
    }
    let Ok(plan) = commit_whole_config(runtime, &stops, io_driver, None) else {
        return Err(reason);
    };
    if matches!(
        EngineReconciler::diff(runtime.config(), &whole),
        Ok(ReconcilePlan::NoOp)
    ) {
        runtime.sync_config(whole);
        return Ok(plan);
    }
    Err(EngineError::OnlyStopsApplied(Box::new(reason)))
}

#[cfg(not(target_arch = "wasm32"))]
fn commit_whole_config(
    runtime: &mut AudioEngineRuntime,
    desired: &VoxidConfig,
    mut io: Option<&mut dyn crate::io::ReconfigurableIo>,
    crossfade_ms: Option<f32>,
) -> Result<super::ReconcilePlan, EngineError> {
    use super::ReconcilePlan;

    let reopen_all = || ReconcilePlan::Structural {
        requires_stream_rebuild: true,
        output_driver_toggles: Vec::new(),
        input_driver_toggles: Vec::new(),
    };
    let mut plan =
        super::EngineReconciler::diff_with_crossfade(runtime.config(), desired, crossfade_ms)?;
    let norm = desired.normalized();
    if matches!(
        plan,
        ReconcilePlan::InputTopology(_)
            | ReconcilePlan::Structural {
                requires_stream_rebuild: true,
                ..
            }
    ) {
        if runtime.is_io_stalled {
            return Err(EngineError::IoRecoveryStalled);
        }
        let is_recovering = match &io {
            Some(io) => io.has_lost_stream(),
            // Another thread has the driver and the graph.
            None => runtime.graph.is_none() && !runtime.cmd_tx.has_lost_graph(),
        };
        if is_recovering {
            return Err(EngineError::IoRecovering);
        }
    }
    if let ReconcilePlan::InputTopology(topology) = &plan {
        let driver_has_graph = runtime.graph.is_none() && !runtime.cmd_tx.has_lost_graph();
        let must_restart = |io: &dyn crate::io::ReconfigurableIo| {
            io.must_restart_for(runtime.config(), &norm, topology.inputs())
        };
        if !driver_has_graph || io.as_deref().is_none_or(must_restart) {
            plan = reopen_all();
        }
    }
    // Counted before any device is touched, so that a refused change leaves all as it was.
    let has_room = match &plan {
        ReconcilePlan::NoOp => true,
        ReconcilePlan::LiveCommands {
            commands,
            input_driver_toggles,
            ..
        } => runtime.has_room_for_commands(commands, input_driver_toggles, &norm),
        ReconcilePlan::Structural {
            requires_stream_rebuild,
            ..
        } => {
            let rebuilds = runtime.graph.is_some() || (*requires_stream_rebuild && io.is_some());
            runtime.has_room_for_structure(&norm, rebuilds)
        }
        ReconcilePlan::InputTopology(topology) => {
            runtime.drain_returned_clips();
            runtime.has_room_for_topology(topology, &norm)
        }
    };
    if !has_room {
        return Err(EngineError::CommandQueueFull);
    }

    let (ReconcilePlan::InputTopology(topology), Some(io)) = (&plan, io.as_deref_mut()) else {
        apply_plan(runtime, &plan, norm, io)?;
        return Ok(plan);
    };
    if !input_topology::apply_topology(runtime, topology, &norm, io)? {
        plan = reopen_all();
        apply_plan(runtime, &plan, norm, Some(io))?;
    }
    Ok(plan)
}

/// Applies `plan`, which leads to `norm`. The caller has checked that there is room for it, and has
/// done the swap of an [`super::ReconcilePlan::InputTopology`].
#[cfg(not(target_arch = "wasm32"))]
fn apply_plan(
    runtime: &mut AudioEngineRuntime,
    plan: &super::ReconcilePlan,
    norm: VoxidConfig,
    mut io: Option<&mut dyn crate::io::ReconfigurableIo>,
) -> Result<(), EngineError> {
    match plan {
        super::ReconcilePlan::NoOp | super::ReconcilePlan::InputTopology(_) => {
            if runtime.config() != &norm {
                runtime.sync_config(norm);
            }
        }
        super::ReconcilePlan::LiveCommands {
            commands,
            output_driver_toggles,
            input_driver_toggles,
        } => {
            if let Some(io) = io {
                io.switch_devices(input_driver_toggles, output_driver_toggles);
            }
            for cmd in commands {
                runtime.send_command(cmd.clone())?;
            }
            let mut needs_file_reload = false;
            for &(idx, enabled) in input_driver_toggles {
                if let Some(inp) = norm.inputs.get(idx) {
                    match track_deck_of(inp.source_kind) {
                        Some(deck) if !enabled => runtime.stop_disabled_deck(deck)?,
                        Some(_) => needs_file_reload = true,
                        None => {}
                    }
                }
            }
            runtime.sync_config(norm);
            if needs_file_reload {
                runtime.load_file_sources_with_warnings();
            }
        }
        super::ReconcilePlan::Structural {
            requires_stream_rebuild: true,
            ..
        } => {
            if let Some(graph) = io.as_deref_mut().and_then(|io| io.stop_streams()) {
                runtime.restore_graph(graph);
            }
            runtime.finish_commands_of_stopped_graph();
            runtime.reload_config(norm.clone())?;
            runtime.load_file_sources_with_warnings();
            if let Some(io) = io
                && let Some(graph) = runtime.take_graph()
            {
                let outcome = io.start_streams(graph, &norm, runtime);
                if let Some(graph) = outcome.unrecovered_graph {
                    runtime.restore_graph(graph);
                }
                for warning in outcome.warnings {
                    runtime.push_backend_warning(warning);
                }
            }
        }
        super::ReconcilePlan::Structural {
            output_driver_toggles,
            input_driver_toggles,
            ..
        } => {
            runtime.reload_config(norm)?;
            runtime.load_file_sources_with_warnings();
            if let Some(io) = io {
                io.switch_devices(input_driver_toggles, output_driver_toggles);
            }
        }
    }
    Ok(())
}

/// Returns the configuration that a daemon which runs `config` has after it applied `payload`.
#[cfg(feature = "ipc")]
pub fn config_after_live_commit(
    config: &VoxidConfig,
    payload: &super::LiveCommitPayload,
) -> Result<VoxidConfig, EngineError> {
    let mut next_config = config.clone();
    let sorted_graph_node_ids = match next_config.graph.as_ref() {
        Some(g) => Some(
            g.sorted_node_ids(&next_config.inputs, &next_config.outputs)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?,
        ),
        None => None,
    };

    apply_live_commit_to_config(&mut next_config, payload, sorted_graph_node_ids.as_deref())?;
    next_config
        .validate()
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    Ok(next_config)
}

/// Validates and applies a binary `LiveCommit` diff against `runtime` (ADR 0166).
///
/// - If `expected_revision != runtime.config_revision()`, returns `Ok(Err(RevisionMismatchPayload))`
///   without modifying state or advancing `config_revision`.
/// - If all commands and driver toggles are empty, returns `Ok(Ok(AckPayload))` with the
///   unchanged `config_revision`.
/// - Non-finite floating-point values, out-of-range indices, unsupported commands, or invalid
///   resulting configs are rejected before any mutation or command enqueue occurs.
#[cfg(feature = "ipc")]
pub fn apply_live_commit_on_runtime(
    runtime: &mut AudioEngineRuntime,
    payload: &super::LiveCommitPayload,
    #[cfg(not(target_arch = "wasm32"))] io_driver: Option<&mut dyn crate::io::ReconfigurableIo>,
) -> Result<Result<super::AckPayload, super::RevisionMismatchPayload>, EngineError> {
    let current_rev = runtime.config_revision();
    if payload.expected_revision != current_rev {
        return Ok(Err(super::RevisionMismatchPayload {
            current_revision: current_rev,
        }));
    }

    if payload.commands.is_empty()
        && payload.input_driver_toggles.is_empty()
        && payload.output_driver_toggles.is_empty()
    {
        return Ok(Ok(super::AckPayload {
            config_revision: current_rev,
        }));
    }

    let next_config = config_after_live_commit(runtime.config(), payload)?;

    #[cfg(not(target_arch = "wasm32"))]
    {
        let indices = |toggles: &[(u32, bool)]| -> Vec<(usize, bool)> {
            let toggles = toggles.iter();
            toggles.map(|&(i, enabled)| (i as usize, enabled)).collect()
        };
        let inputs = indices(&payload.input_driver_toggles);
        if !runtime.has_room_for_commands(&payload.commands, &inputs, &next_config) {
            let reason = EngineError::CommandQueueFull;
            commit_only_stops(runtime, &next_config, io_driver, reason)?;
            return Ok(Ok(super::AckPayload {
                config_revision: runtime.config_revision(),
            }));
        }
        if let Some(driver) = io_driver {
            driver.switch_devices(&inputs, &indices(&payload.output_driver_toggles));
        }
    }

    for cmd in &payload.commands {
        runtime.send_command(cmd.clone())?;
    }

    let mut needs_file_reload = false;
    for &(idx, enabled) in &payload.input_driver_toggles {
        if let Some(inp) = next_config.inputs.get(idx as usize) {
            match track_deck_of(inp.source_kind) {
                Some(deck) if !enabled => runtime.stop_disabled_deck(deck)?,
                Some(_) => needs_file_reload = true,
                None => {}
            }
        }
    }

    // An ON may be in the configuration already. The graph took it, so it ends the stop.
    for cmd in &payload.commands {
        runtime
            .command_only_stops
            .receive(&stop_changes(cmd), &next_config);
    }
    let new_revision = runtime.commit_live_config(next_config);
    if needs_file_reload {
        for (id, err) in runtime.load_file_sources(&crate::file_source::SymphoniaAudioDecoder) {
            runtime.push_backend_warning(format!("failed to load audio file for `{id}`: {err}"));
        }
    }
    Ok(Ok(super::AckPayload {
        config_revision: new_revision,
    }))
}

#[cfg(feature = "ipc")]
fn ensure_finite(value: f32, field: &str) -> Result<f32, EngineError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(EngineError::InvalidConfig(format!(
            "non-finite value for `{field}`"
        )))
    }
}

#[cfg(feature = "ipc")]
fn validate_eq_snapshot(
    eq: &super::compiled_graph::ParametricEqSnapshot,
) -> Result<(), EngineError> {
    let count = usize::from(eq.band_count);
    if count > crate::config::MAX_EQ_BANDS {
        return Err(EngineError::InvalidConfig(format!(
            "EQ band_count {count} exceeds max {}",
            crate::config::MAX_EQ_BANDS
        )));
    }
    for band in &eq.bands[..count] {
        ensure_finite(band.freq_hz, "eq.freq_hz")?;
        ensure_finite(band.gain_db, "eq.gain_db")?;
        ensure_finite(band.q, "eq.q")?;
    }
    Ok(())
}

#[cfg(feature = "ipc")]
fn set_graph_param_toml(params: &mut BTreeMap<String, toml::Value>, key: &str, value: f32) {
    let preserve = params.get(key).is_some_and(|existing| match existing {
        toml::Value::Float(v) => (*v as f32).to_bits() == value.to_bits(),
        toml::Value::Integer(v) => (*v as f32).to_bits() == value.to_bits(),
        _ => false,
    });
    if !preserve {
        params.insert(key.to_string(), toml::Value::Float(f64::from(value)));
    }
}

#[cfg(feature = "ipc")]
fn apply_live_commit_to_config(
    cfg: &mut VoxidConfig,
    payload: &super::LiveCommitPayload,
    sorted_graph_node_ids: Option<&[String]>,
) -> Result<(), EngineError> {
    use super::compiled_graph::GraphNodeParamKey;
    use crate::config::{
        BinauralMode, GraphNodeKind, VoiceConversionLatencyMode, VoiceIsolationPreset,
        VoiceTuningMode,
    };

    let mut toggled_outputs: BTreeMap<usize, bool> = BTreeMap::new();
    for &(idx, enabled) in &payload.input_driver_toggles {
        let i = idx as usize;
        let input = cfg.inputs.get_mut(i).ok_or_else(|| {
            EngineError::InvalidConfig(format!("input driver toggle index {i} out of range"))
        })?;
        input.enabled = enabled;
        let dev_id = input.id.clone();
        if let Some(ref mut g) = cfg.graph {
            for node in &mut g.nodes {
                if node.kind == GraphNodeKind::Input && node.device_id.as_deref() == Some(&dev_id) {
                    node.enabled = enabled;
                }
            }
        }
    }
    for &(bus_idx, enabled) in &payload.output_driver_toggles {
        let i = bus_idx as usize;
        let output = cfg.outputs.get_mut(i).ok_or_else(|| {
            EngineError::InvalidConfig(format!("output driver toggle index {i} out of range"))
        })?;
        output.enabled = enabled;
        toggled_outputs.insert(i, enabled);
        let dev_id = output.id.clone();
        if let Some(ref mut g) = cfg.graph {
            for node in &mut g.nodes {
                if node.kind == GraphNodeKind::Output && node.device_id.as_deref() == Some(&dev_id)
                {
                    node.enabled = enabled;
                }
            }
        }
    }

    for cmd in &payload.commands {
        match cmd {
            EngineCommand::SetHowlingProtectionMode(mode) => {
                cfg.howling_guard.mode = *mode;
            }
            EngineCommand::SetMasterEq { eq } => {
                validate_eq_snapshot(eq)?;
                cfg.master_eq = eq.to_config();
            }
            EngineCommand::SetInputEnabled { id, enabled } => {
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.enabled = *enabled;
            }
            EngineCommand::SetInputGainDb { id, gain_db } => {
                let v = ensure_finite(*gain_db, "input.gain_db")?;
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.gain_db = v;
            }
            EngineCommand::SetInputPan { id, pan } => {
                let v = ensure_finite(*pan, "input.pan")?;
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.pan = v / 100.0;
            }
            EngineCommand::SetInputMute { id, muted } => {
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.mute = *muted;
            }
            EngineCommand::SetInputSolo { id, solo } => {
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.solo = match solo {
                    SoloMode::Off => InputSoloMode::Off,
                    SoloMode::Pfl => InputSoloMode::Pfl,
                    SoloMode::Afl => InputSoloMode::Afl,
                };
            }
            EngineCommand::SetInputPhaseInvert { id, phase_invert } => {
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.phase_invert = *phase_invert;
            }
            EngineCommand::SetInputDelayMs { id, delay_ms } => {
                let v = ensure_finite(*delay_ms, "input.delay_ms")?;
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.delay_ms = v;
            }
            EngineCommand::SetInputBypass { id, bypass } => {
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.bypass = *bypass;
            }
            EngineCommand::SetInputChannelMode { id, channel_mode } => {
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.channel_mode = *channel_mode;
            }
            EngineCommand::SetInputEq { id, eq } => {
                validate_eq_snapshot(eq)?;
                let i = id.0 as usize;
                let input = cfg.inputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("input index {i} out of range"))
                })?;
                input.eq = eq.to_config();
            }
            EngineCommand::SetBusGainDb { id, gain_db } => {
                let v = ensure_finite(*gain_db, "output.gain_db")?;
                let i = id.0 as usize;
                let output = cfg.outputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("output index {i} out of range"))
                })?;
                output.gain_db = v;
            }
            EngineCommand::SetBusMute { id, muted } => {
                let i = id.0 as usize;
                let output = cfg.outputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("output index {i} out of range"))
                })?;
                match toggled_outputs.get(&i).copied() {
                    Some(false) if *muted => {
                        // `SetBusMute` encodes `!enabled || mute`; when disabled in this diff,
                        // do not clobber the underlying `mute` flag.
                    }
                    _ => {
                        if output.enabled {
                            output.mute = *muted;
                        }
                    }
                }
            }
            EngineCommand::SetBusMonitor { id, monitor } => {
                let i = id.0 as usize;
                let output = cfg.outputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("output index {i} out of range"))
                })?;
                output.monitor = *monitor;
            }
            EngineCommand::SetBusEq { id, eq } => {
                validate_eq_snapshot(eq)?;
                let i = id.0 as usize;
                let output = cfg.outputs.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("output index {i} out of range"))
                })?;
                output.eq = eq.to_config();
            }
            EngineCommand::SetGroupEnabled { id, enabled } => {
                let i = id.0 as usize;
                let grp = cfg.groups.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("group index {i} out of range"))
                })?;
                grp.enabled = *enabled;
            }
            EngineCommand::SetGroupMute { id, muted } => {
                let i = id.0 as usize;
                let grp = cfg.groups.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("group index {i} out of range"))
                })?;
                grp.mute = *muted;
            }
            EngineCommand::SetGroupSolo { id, solo } => {
                let i = id.0 as usize;
                let grp = cfg.groups.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("group index {i} out of range"))
                })?;
                grp.solo = *solo;
            }
            EngineCommand::SetGroupMonitor { id, monitor } => {
                let i = id.0 as usize;
                let grp = cfg.groups.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("group index {i} out of range"))
                })?;
                grp.monitor = *monitor;
            }
            EngineCommand::SetGroupGainDb { id, gain_db } => {
                let v = ensure_finite(*gain_db, "group.gain_db")?;
                let i = id.0 as usize;
                let grp = cfg.groups.get_mut(i).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("group index {i} out of range"))
                })?;
                grp.gain_db = v;
            }
            EngineCommand::SetSend {
                input_id,
                bus_id,
                level_db,
                tap,
                enabled,
            } => {
                let v = ensure_finite(*level_db, "send.level_db")?;
                let input_str = cfg
                    .inputs
                    .get(input_id.0 as usize)
                    .map(|d| d.id.as_str())
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "send input index {} out of range",
                            input_id.0
                        ))
                    })?;
                let output_str = cfg
                    .outputs
                    .get(bus_id.0 as usize)
                    .map(|d| d.id.as_str())
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "send output index {} out of range",
                            bus_id.0
                        ))
                    })?;
                let send = cfg
                    .sends
                    .iter_mut()
                    .find(|s| s.input_id == input_str && s.output_id == output_str)
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "send `{input_str}` -> `{output_str}` not found"
                        ))
                    })?;
                send.level_db = v;
                send.tap = match tap {
                    SendTap::PreFader => ConfigSendTap::PreFader,
                    SendTap::PostFader => ConfigSendTap::PostFader,
                };
                send.enabled = *enabled;
            }
            EngineCommand::SetDuckingRuleEnabled { index, enabled } => {
                let rule = cfg.ducking.get_mut(*index).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("ducking rule index {index} out of range"))
                })?;
                rule.enabled = *enabled;
            }
            EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled,
            } => {
                let node_id = sorted_graph_node_ids
                    .and_then(|ids| ids.get(*node_index))
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "graph node index {node_index} out of range"
                        ))
                    })?;
                let g = cfg.graph.as_mut().ok_or_else(|| {
                    EngineError::InvalidConfig("graph missing for SetGraphNodeEnabled".to_string())
                })?;
                let node = g
                    .nodes
                    .iter_mut()
                    .find(|n| n.id == *node_id)
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!("graph node `{node_id}` not found"))
                    })?;
                node.enabled = *enabled;
            }
            EngineCommand::SetGraphNodeBypass { node_index, bypass } => {
                let node_id = sorted_graph_node_ids
                    .and_then(|ids| ids.get(*node_index))
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "graph node index {node_index} out of range"
                        ))
                    })?;
                let g = cfg.graph.as_mut().ok_or_else(|| {
                    EngineError::InvalidConfig("graph missing for SetGraphNodeBypass".to_string())
                })?;
                let node = g
                    .nodes
                    .iter_mut()
                    .find(|n| n.id == *node_id)
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!("graph node `{node_id}` not found"))
                    })?;
                node.bypass = *bypass;
            }
            EngineCommand::SetGraphNodeGainPan {
                node_index,
                gain_db,
                pan,
            } => {
                let g_val = ensure_finite(*gain_db, "graph_node.gain_db")?;
                let p_val = ensure_finite(*pan, "graph_node.pan")?;
                let node_id = sorted_graph_node_ids
                    .and_then(|ids| ids.get(*node_index))
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "graph node index {node_index} out of range"
                        ))
                    })?;
                let g = cfg.graph.as_mut().ok_or_else(|| {
                    EngineError::InvalidConfig("graph missing for SetGraphNodeGainPan".to_string())
                })?;
                let node = g
                    .nodes
                    .iter_mut()
                    .find(|n| n.id == *node_id)
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!("graph node `{node_id}` not found"))
                    })?;
                set_graph_param_toml(&mut node.params, "gain_db", g_val);
                set_graph_param_toml(&mut node.params, "pan", p_val);
            }
            EngineCommand::SetGraphNodeDelayMs {
                node_index,
                delay_ms,
            } => {
                let v = ensure_finite(*delay_ms, "graph_node.delay_ms")?;
                let node_id = sorted_graph_node_ids
                    .and_then(|ids| ids.get(*node_index))
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "graph node index {node_index} out of range"
                        ))
                    })?;
                let g = cfg.graph.as_mut().ok_or_else(|| {
                    EngineError::InvalidConfig("graph missing for SetGraphNodeDelayMs".to_string())
                })?;
                let node = g
                    .nodes
                    .iter_mut()
                    .find(|n| n.id == *node_id)
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!("graph node `{node_id}` not found"))
                    })?;
                set_graph_param_toml(&mut node.params, "delay_ms", v);
            }
            EngineCommand::SetGraphNodeParam {
                node_index,
                key,
                value,
            } => {
                let v = ensure_finite(*value, key.as_str())?;
                let node_id = sorted_graph_node_ids
                    .and_then(|ids| ids.get(*node_index))
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!(
                            "graph node index {node_index} out of range"
                        ))
                    })?;
                let g = cfg.graph.as_mut().ok_or_else(|| {
                    EngineError::InvalidConfig("graph missing for SetGraphNodeParam".to_string())
                })?;
                let node = g
                    .nodes
                    .iter_mut()
                    .find(|n| n.id == *node_id)
                    .ok_or_else(|| {
                        EngineError::InvalidConfig(format!("graph node `{node_id}` not found"))
                    })?;
                match key {
                    GraphNodeParamKey::VoiceTuningMode => {
                        let s = VoiceTuningMode::from_param_f32(v).as_str();
                        node.params
                            .insert(key.as_str().to_string(), toml::Value::String(s.to_string()));
                    }
                    GraphNodeParamKey::LatencyMode => {
                        let s = VoiceConversionLatencyMode::from_param_f32(v).as_str();
                        node.params
                            .insert(key.as_str().to_string(), toml::Value::String(s.to_string()));
                    }
                    GraphNodeParamKey::BinauralMode => {
                        let s = BinauralMode::from_param_f32(v).as_str();
                        node.params
                            .insert(key.as_str().to_string(), toml::Value::String(s.to_string()));
                    }
                    // `graph.rs` validates these as a preset string and as booleans; the
                    // attached GUI sends them through `LiveCommit` (root ADR 0226).
                    GraphNodeParamKey::VoiceIsolationPreset => {
                        let s = VoiceIsolationPreset::from_param_f32(v).as_str();
                        node.params
                            .insert(key.as_str().to_string(), toml::Value::String(s.to_string()));
                    }
                    GraphNodeParamKey::NsEnabled | GraphNodeParamKey::AecEnabled => {
                        node.params
                            .insert(key.as_str().to_string(), toml::Value::Boolean(v >= 0.5));
                    }
                    _ => {
                        set_graph_param_toml(&mut node.params, key.as_str(), v);
                    }
                }
            }
            EngineCommand::SetNodeGroupEnabled {
                group_index,
                enabled,
            } => {
                let g = cfg.graph.as_mut().ok_or_else(|| {
                    EngineError::InvalidConfig("graph missing for SetNodeGroupEnabled".to_string())
                })?;
                let grp = g.node_groups.get_mut(*group_index).ok_or_else(|| {
                    EngineError::InvalidConfig(format!(
                        "node group index {group_index} out of range"
                    ))
                })?;
                grp.enabled = *enabled;
            }
            EngineCommand::SetNodeGroupBypass {
                group_index,
                bypass,
            } => {
                let g = cfg.graph.as_mut().ok_or_else(|| {
                    EngineError::InvalidConfig("graph missing for SetNodeGroupBypass".to_string())
                })?;
                let grp = g.node_groups.get_mut(*group_index).ok_or_else(|| {
                    EngineError::InvalidConfig(format!(
                        "node group index {group_index} out of range"
                    ))
                })?;
                grp.bypass = *bypass;
            }
            EngineCommand::BgmSetFade { fade_seconds } => {
                cfg.bgm_deck.fade_seconds = ensure_finite(*fade_seconds, "bgm_deck.fade_seconds")?;
            }
            _ => {
                return Err(EngineError::InvalidConfig(
                    "unsupported EngineCommand in LiveCommit".to_string(),
                ));
            }
        }
    }

    Ok(())
}

/// Applies `desired` onto `runtime` on `wasm32` targets without a native `PlatformAudioIoDriver`.
#[cfg(target_arch = "wasm32")]
pub fn commit_config_on_runtime(
    runtime: &mut AudioEngineRuntime,
    desired: VoxidConfig,
) -> Result<super::ReconcilePlan, EngineError> {
    commit_config_on_runtime_with_crossfade(runtime, desired, None)
}

/// Applies `desired` onto `runtime` on `wasm32` targets with an optional crossfade ramp (ADR 0161).
#[cfg(target_arch = "wasm32")]
pub fn commit_config_on_runtime_with_crossfade(
    runtime: &mut AudioEngineRuntime,
    desired: VoxidConfig,
    crossfade_ms: Option<f32>,
) -> Result<super::ReconcilePlan, EngineError> {
    let plan =
        super::EngineReconciler::diff_with_crossfade(runtime.config(), &desired, crossfade_ms)?;
    let norm = desired.normalized();
    match &plan {
        super::ReconcilePlan::NoOp => {
            if runtime.config() != &norm {
                runtime.sync_config(norm);
            }
        }
        super::ReconcilePlan::LiveCommands { commands, .. } => {
            for cmd in commands {
                runtime.send_command(cmd.clone())?;
            }
            runtime.sync_config(norm);
        }
        super::ReconcilePlan::Structural { .. } | super::ReconcilePlan::InputTopology(_) => {
            runtime.reload_config(norm)?;
        }
    }
    Ok(plan)
}

#[cfg(all(test, feature = "fs"))]
mod recording_rollover_tests {
    use super::*;
    use crate::file_source::{AudioFileDecoder, WavFileDecoder};
    use crate::telemetry::RECORDING_CHANNEL_ID;
    use std::time::{Duration, Instant};

    #[test]
    fn root_adr0270_i4_a1_runtime_status_and_stop_count_every_segment() {
        let dir = std::env::temp_dir().join(format!("vx270-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut config = VoxidConfig::default();
        config
            .inputs
            .push(crate::config::InputDevice::new("mic", "Mic"));
        config
            .outputs
            .push(crate::config::OutputDevice::new("main", "Main"));
        let mut rt =
            AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();
        let (wf_tx, wf_rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
        let writer = RecordingWriter::start_with_waveform_and_limit(
            rt.recording_consumer.take().unwrap(),
            &dir,
            wf_tx,
            128,
        )
        .unwrap();
        let first_path = writer.path().to_owned();
        let start = first_path.display().to_string();
        rt.recording_writer = Some(writer);
        rt.recording_wf_rx = Some(wf_rx);
        let tap = rt
            .resolve_recording_tap(&RecordingTarget::MonitorOutput)
            .unwrap();
        rt.send_command(EngineCommand::StartRecording { tap })
            .unwrap();
        let input = [[0.2, -0.1]; 128];
        let mut output = [[0.0; 2]; 128];
        let mut monitor = [[0.0; 2]; 128];
        rt.process_block(&[&input], &mut [&mut output], &mut monitor, 128);
        let before = rt.status();
        assert_eq!(before.recording_output_path.as_ref(), Some(&start));
        assert_eq!(before.recording_session_path().as_ref(), Some(&start));
        assert_eq!(before.recording_elapsed_ms, 2);
        rt.process_block(&[&input], &mut [&mut output], &mut monitor, 128);

        let deadline = Instant::now() + Duration::from_secs(3);
        let after = loop {
            let status = rt.status();
            if status.recording_output_path.as_ref() != Some(&start) {
                break status;
            }
            assert!(Instant::now() < deadline, "writer never switched files");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(after.recording_session_path().as_ref(), Some(&start));
        assert_eq!(after.recording_elapsed_ms, 5);
        assert_eq!(after.recording_dropped_frames, 0);

        let summary = rt.stop_recording().unwrap();
        assert_eq!(summary.frames_written, 256);
        assert_eq!(summary.path, first_path);
        assert_eq!(summary.dropped_frames, 0);
        assert_eq!(
            after.recording_output_path.as_deref(),
            summary.last_path.to_str()
        );
        let decoded_frames = [&summary.path, &summary.last_path]
            .into_iter()
            .map(|path| {
                WavFileDecoder
                    .decode_stereo_48khz(path)
                    .unwrap()
                    .frames
                    .len()
            })
            .sum::<usize>();
        assert_eq!(decoded_frames, 256);
        rt.process_block(&[&input], &mut [&mut output], &mut monitor, 128);
        let stopped = rt.status();
        assert!(!stopped.recording_active);
        assert_eq!(stopped.recording_elapsed_ms, 5);
        assert_eq!(stopped.recording_output_path, after.recording_output_path);
        let mut buckets = Vec::new();
        rt.drain_waveform_buckets(|bucket| {
            if bucket.channel_id == RECORDING_CHANNEL_ID {
                buckets.push(bucket);
            }
        });
        assert_eq!(buckets.len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn root_adr0270_i5_failed_rollover_notifies_and_allows_another_recording() {
        let dir = std::env::temp_dir().join(format!("vx270-failure-{}", std::process::id()));
        let moved = dir.with_extension("moved");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&moved);
        let mut config = VoxidConfig::default();
        config.recording.output_dir = Some(dir.display().to_string());
        config
            .inputs
            .push(crate::config::InputDevice::new("mic", "Mic"));
        config
            .outputs
            .push(crate::config::OutputDevice::new("main", "Main"));
        let mut rt =
            AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();
        let (wf_tx, _wf_rx) = WaveformRing::new(RECORDING_WAVEFORM_RING_BUCKETS);
        let writer = RecordingWriter::start_with_waveform_and_limit(
            rt.recording_consumer.take().unwrap(),
            &dir,
            wf_tx,
            128,
        )
        .unwrap();
        let first_filename = writer.path().file_name().unwrap().to_owned();
        rt.recording_writer = Some(writer);
        let tap = rt
            .resolve_recording_tap(&RecordingTarget::MonitorOutput)
            .unwrap();
        rt.send_command(EngineCommand::StartRecording { tap })
            .unwrap();

        std::fs::rename(&dir, &moved).unwrap();
        let input = [[0.2, -0.1]; 256];
        let mut output = [[0.0; 2]; 256];
        let mut monitor = [[0.0; 2]; 256];
        rt.process_block(&[&input], &mut [&mut output], &mut monitor, 256);

        let deadline = Instant::now() + Duration::from_secs(3);
        let error = loop {
            if let Some(error) = rt.poll_recording_failure() {
                break error.to_string();
            }
            assert!(
                Instant::now() < deadline,
                "writer did not report a rollover failure"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(error.contains("-part-0002.wav"), "{error}");
        let failed = rt.status();
        assert!(!failed.recording_active);
        assert_eq!(failed.recording_error.as_deref(), Some(error.as_str()));
        assert_eq!(
            WavFileDecoder
                .decode_stereo_48khz(&moved.join(first_filename))
                .unwrap()
                .frames
                .len(),
            128
        );

        rt.process_block(&[&input], &mut [&mut output], &mut monitor, 256);
        rt.start_recording(&dir.join("config.toml"), None).unwrap();
        assert!(rt.status().recording_error.is_none());
        rt.process_block(&[&input], &mut [&mut output], &mut monitor, 256);
        let summary = rt.stop_recording().unwrap();
        assert_eq!(summary.frames_written, 256);
        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_dir_all(moved).unwrap();
    }
}
