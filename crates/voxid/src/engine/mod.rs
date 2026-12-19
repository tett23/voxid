//! Audio engine runtime, real-time 6-stage audio graph, SPSC command queue,
//! parameter smoothing, hot reload, and native IPC/locking
//! (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

pub mod audio_edit;
pub mod binaural;
pub mod compiled_graph;
pub mod graph;
pub mod howling_guard;
#[cfg(all(unix, feature = "ipc"))]
pub mod ipc;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod local_bridge;
#[cfg(all(unix, feature = "fs"))]
pub mod lock;
pub mod queue;
pub mod reconciler;
pub mod reverb;
pub mod runtime;
pub mod smoothing;
pub mod voice_conversion;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::backend::AudioBackendError;
use crate::catalog::CatalogSnapshot;
use crate::config::{
    BgmTransitionMode, HowlingProtectionMode, InputChannelMode, InputSoloMode, RecordingTarget,
    SendTap as ConfigSendTap, VoxidConfig,
};
use crate::file_source::{DecodedAudioClip, FilePlaybackMode};
use crate::mixer::{BusId, GroupId, InputId, MixerError, MixerSnapshot, SendTap, SoloMode};
use crate::recording::RecordingTap;
use crate::ui_state::AudioEngineStatus;

pub use binaural::{
    BinauralPannerProcessor, HRIR_AZIMUTH_POINTS, HRIR_ELEVATION_POINTS, HRIR_TAPS, HrirGridPoint,
    HrirTable, MAX_BINAURAL_DELAY_SAMPLES,
};
pub use compiled_graph::{
    CompiledAudioGraph, CompiledDuckingRule, CompiledDuckingTarget, DEFAULT_GRAPH_RETURN_CAPACITY,
    GraphNodeParamKey, GraphReturnConsumer, GraphReturnProducer, GraphReturnQueue,
    MAX_DUCKING_RULES, compile_ducking_rules,
};
pub use graph::{AudioGraph, BasicWaveformTap, Bs1770MeteringTap, MeteringTap};
pub use howling_guard::{HowlingGuard, HowlingGuardTelemetry};
#[cfg(all(unix, feature = "ipc"))]
pub use ipc::{IpcClient, IpcServer, send_ipc_request};
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub use local_bridge::LocalBridgeServer;
#[cfg(all(unix, feature = "fs"))]
pub use lock::{RuntimeLock, default_runtime_dir, lock_file_path, socket_file_path};
pub use queue::{
    DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandConsumer, EngineCommandProducer,
    EngineCommandQueue,
};
pub use reconciler::{EngineReconciler, ReconcilePlan};
pub use reverb::ReverbProcessor;
pub use runtime::{AudioEngineRuntime, commit_config_on_runtime, config_to_snapshot};
pub use smoothing::{DEFAULT_SMOOTHING_MS, DEFAULT_SMOOTHING_SAMPLES, SmoothedParam};
pub use voice_conversion::{VoiceConversionProcessor, calibrate_speaker_baseline};

/// Errors produced by the audio engine runtime and control plane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    AlreadyRunning,
    NotRunning,
    CommandQueueFull,
    InvalidConfig(String),
    Backend(AudioBackendError),
    Mixer(MixerError),
    Ipc(String),
    UnsupportedTarget(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => write!(f, "audio engine is already running"),
            Self::NotRunning => write!(f, "audio engine is not running"),
            Self::CommandQueueFull => write!(f, "engine command queue is full"),
            Self::InvalidConfig(msg) => write!(f, "invalid engine configuration: {msg}"),
            Self::Backend(err) => write!(f, "backend error: {err}"),
            Self::Mixer(err) => write!(f, "mixer error: {err}"),
            Self::Ipc(msg) => write!(f, "IPC error: {msg}"),
            Self::UnsupportedTarget(msg) => write!(f, "unsupported target: {msg}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<AudioBackendError> for EngineError {
    fn from(err: AudioBackendError) -> Self {
        Self::Backend(err)
    }
}

impl From<MixerError> for EngineError {
    fn from(err: MixerError) -> Self {
        Self::Mixer(err)
    }
}

/// Lock-free commands sent from control/UI threads to the audio thread.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EngineCommand {
    SetMasterBypass(bool),
    SetInputEnabled {
        id: InputId,
        enabled: bool,
    },
    SetInputGainDb {
        id: InputId,
        gain_db: f32,
    },
    SetInputPan {
        id: InputId,
        pan: f32,
    },
    SetInputMute {
        id: InputId,
        muted: bool,
    },
    SetInputBypass {
        id: InputId,
        bypass: bool,
    },
    SetInputSolo {
        id: InputId,
        solo: SoloMode,
    },
    SetInputPhaseInvert {
        id: InputId,
        phase_invert: bool,
    },
    SetInputDelayMs {
        id: InputId,
        delay_ms: f32,
    },
    SetInputChannelMode {
        id: InputId,
        channel_mode: InputChannelMode,
    },
    SetBusGainDb {
        id: BusId,
        gain_db: f32,
    },
    SetBusMute {
        id: BusId,
        muted: bool,
    },
    SetBusMonitor {
        id: BusId,
        monitor: bool,
    },
    SetSend {
        input_id: InputId,
        bus_id: BusId,
        level_db: f32,
        tap: SendTap,
        enabled: bool,
    },
    SetGroupGainDb {
        id: GroupId,
        gain_db: f32,
    },
    SetGroupMute {
        id: GroupId,
        muted: bool,
    },
    SetGroupEnabled {
        id: GroupId,
        enabled: bool,
    },
    SetGroupSolo {
        id: GroupId,
        solo: bool,
    },
    SetGroupMonitor {
        id: GroupId,
        monitor: bool,
    },
    SetMonitorDevice(Option<String>),
    SetMaxBlockFrames(u32),
    ApplySnapshot(MixerSnapshot),
    #[serde(skip)]
    SwapCompiledGraph(Box<CompiledAudioGraph>),
    ClearCompiledGraph,
    SetGraphNodeEnabled {
        node_index: usize,
        enabled: bool,
    },
    SetGraphNodeBypass {
        node_index: usize,
        bypass: bool,
    },
    SetGraphNodeGainPan {
        node_index: usize,
        gain_db: f32,
        pan: f32,
    },
    SetGraphNodeDelayMs {
        node_index: usize,
        delay_ms: f32,
    },
    SetGraphNodeParam {
        node_index: usize,
        key: GraphNodeParamKey,
        value: f32,
    },
    SetNodeGroupEnabled {
        group_index: usize,
        enabled: bool,
    },
    SetNodeGroupBypass {
        group_index: usize,
        bypass: bool,
    },
    #[serde(skip)]
    LoadFileClip {
        id: InputId,
        mode: FilePlaybackMode,
        clip: DecodedAudioClip,
        auto_play: bool,
    },
    TriggerOneShot {
        id: InputId,
    },
    StopFileSource {
        id: InputId,
    },
    SetLoopPlaying {
        id: InputId,
        playing: bool,
    },
    SetHowlingProtectionMode(HowlingProtectionMode),
    ResetHowlingGuard,
    StartRecording {
        tap: RecordingTap,
    },
    StopRecording,
    #[serde(skip)]
    ClearDuckingRules,
    #[serde(skip)]
    SetDuckingRule {
        index: usize,
        rule: CompiledDuckingRule,
    },
    SetDuckingRuleEnabled {
        index: usize,
        enabled: bool,
    },
    SetInputEq {
        id: InputId,
        eq: compiled_graph::ParametricEqSnapshot,
    },
    SetBusEq {
        id: BusId,
        eq: compiled_graph::ParametricEqSnapshot,
    },
    SetMasterEq {
        eq: compiled_graph::ParametricEqSnapshot,
    },
    #[serde(skip)]
    BgmLoadClip {
        track_idx: usize,
        clip: DecodedAudioClip,
    },
    BgmPlay {
        track_idx: Option<usize>,
        mode: BgmTransitionMode,
        fade_seconds: f32,
    },
    BgmStop {
        mode: BgmTransitionMode,
        fade_seconds: f32,
    },
    BgmSwitch {
        track_idx: usize,
        mode: BgmTransitionMode,
        fade_seconds: f32,
    },
    BgmSetFade {
        fade_seconds: f32,
    },
    #[serde(skip)]
    SeLoadClip {
        clip_idx: usize,
        clip: DecodedAudioClip,
    },
    SeEnqueue {
        queue_idx: usize,
        clip_idx: usize,
    },
    SeClearQueue {
        queue_idx: usize,
    },
    #[serde(skip)]
    LoadPreviewClip {
        clip: DecodedAudioClip,
        auto_play: bool,
    },
    StopPreview,
}

/// Real-time status snapshot for a single SE FIFO queue (ADR 0041).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeQueueStatusEntry {
    pub queue_id: String,
    pub name: String,
    pub active: usize,
    pub queued: usize,
    pub capacity: usize,
    pub rejected: usize,
}

/// Execution counters of the real-time audio graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioGraphStats {
    pub processed_blocks: u64,
    pub xrun_count: u64,
    pub last_block_frames: u32,
}

/// Newline-delimited JSON request sent over local Unix domain socket IPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IpcRequest {
    Status,
    DevicesList {
        kind: Option<String>,
    },
    DevicesGain {
        id: String,
        db: f32,
    },
    DevicesPan {
        id: String,
        pan: f32,
    },
    DevicesMute {
        id: String,
        kind: Option<String>,
        muted: bool,
    },
    DevicesSolo {
        id: String,
        solo: InputSoloMode,
    },
    DevicesPhase {
        id: String,
        phase_invert: bool,
    },
    DevicesDelay {
        id: String,
        ms: f32,
    },
    DevicesBypass {
        id: String,
        bypass: bool,
    },
    GroupGain {
        id: String,
        db: f32,
    },
    GroupEnabled {
        id: String,
        enabled: bool,
    },
    GroupSolo {
        id: String,
        solo: bool,
    },
    SendSet {
        input_id: String,
        output_id: String,
        level_db: f32,
        tap: Option<ConfigSendTap>,
    },
    BusGain {
        id: String,
        db: f32,
    },
    BusMute {
        id: String,
        muted: bool,
    },
    BusMonitor {
        id: String,
        enabled: bool,
    },
    SnapshotApply {
        id: String,
    },
    ProfileUse {
        id: String,
    },
    MonitorSet {
        device: Option<String>,
    },
    ReloadConfig,
    CommitConfig {
        config: Box<VoxidConfig>,
    },
    Shutdown,
    GetConfig,
    CatalogList,
    InputTrigger {
        id: String,
    },
    InputStop {
        id: String,
    },
    InputLoopPlay {
        id: String,
        playing: bool,
    },
    SendCommand(EngineCommand),
    ProfilerStatus,
    ProfilerControl {
        enabled: bool,
        reset: bool,
    },
    ProfilerReport {
        top_n: usize,
    },
    ProfilerTrace,
    SetHowlingProtectionMode {
        mode: HowlingProtectionMode,
    },
    ResetHowlingGuard,
    StartRecording {
        target: Option<RecordingTarget>,
    },
    StopRecording,
    SetRecordingOutputDir {
        output_dir: Option<String>,
    },
    BgmPlay {
        track_id: Option<String>,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    },
    BgmStop {
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    },
    BgmSwitch {
        track_id: String,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    },
    BgmSetFade {
        fade_seconds: f32,
    },
    SeEnqueue {
        queue_id: String,
        button_or_asset_id: String,
    },
    SeClearQueue {
        queue_id: String,
    },
    SeQueueStatus {
        queue_id: Option<String>,
    },
}

/// Newline-delimited JSON response returned over local Unix domain socket IPC.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IpcResponse {
    Ok,
    Status(AudioEngineStatus),
    Config(VoxidConfig),
    Catalog(CatalogSnapshot),
    SeQueueStatus(Vec<SeQueueStatusEntry>),
    ProfilerReport(crate::profiler::ProfilerReport),
    ProfilerTraceJson(String),
    Error { code: String, message: String },
}

/// Placement of the audio engine according to the launch mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeMode {
    /// Headless daemon started via `voxid run`.
    HeadlessDaemon,
    /// In-process engine embedded inside `voxid-gui`.
    EmbeddedInGui,
    /// `voxid-gui` attached to an existing headless daemon over IPC.
    AttachedClient,
    /// In-process engine running in `wasm32` without IPC.
    WasmInProcess,
}
