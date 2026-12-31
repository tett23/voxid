//! Audio engine runtime, real-time 6-stage audio graph, SPSC command queue,
//! parameter smoothing, hot reload, and native IPC/locking
//! (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

pub mod audio_edit;
pub mod binaural;
pub mod compiled_graph;
pub mod graph;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use graph::input_swap::touch;
pub mod howling_guard;
#[cfg(all(any(unix, windows), feature = "ipc"))]
pub mod ipc;
#[cfg(feature = "ipc")]
pub mod ipc_wire;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod local_bridge;
#[cfg(all(any(unix, windows), feature = "fs"))]
pub mod lock;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub mod obs_ws;
pub mod queue;
pub mod reconciler;
pub mod reverb;
pub mod runtime;
pub mod smoothing;
mod stops;
pub mod telemetry_shm;
pub mod virtual_slots;
mod virtual_toggles;
pub mod voice_conversion;
pub mod voice_isolation;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
mod ws_common;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::backend::AudioBackendError;
use crate::catalog::CatalogSnapshot;
use crate::config::{
    BgmTransitionMode, HowlingProtectionMode, InputChannelMode, InputSoloMode, RecordingTarget,
    SendTap as ConfigSendTap, VoxidConfig,
};
use crate::file_source::DecodedAudioClip;
use crate::mixer::{BusId, GroupId, InputId, MixerError, MixerSnapshot, SendTap, SoloMode};
use crate::recording::RecordingTap;
use crate::telemetry::{AudioEngineStatus, WaveformBucket};

/// Explicit IPC wire protocol version negotiated during `IpcRequest::Hello` (ADR 0162).
pub const IPC_PROTOCOL_VERSION: u32 = 1;
/// Opt-in local Hello for discovering the stream mapping (root ADR 0262).
pub const STREAM_HELLO_PROTOCOL_VERSION: u32 = 2;

/// OS identity of an IPC peer: the effective UID on Unix, the user SID string
/// on Windows (ADR 0162, root ADR 0226 section 4).
#[cfg(not(windows))]
pub type PeerUserId = u32;
/// OS identity of an IPC peer: the effective UID on Unix, the user SID string
/// on Windows (ADR 0162, root ADR 0226 section 4).
#[cfg(windows)]
pub type PeerUserId = String;

/// IPC peer identity verification result obtained from OS credentials (ADR 0162).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), derive(Copy))]
pub struct PeerCredentials {
    pub uid: PeerUserId,
    pub pid: Option<u32>,
}

/// Validates `protocol_version` for `IpcRequest::Hello` and returns either
/// `IpcResponse::Hello` or a `protocol_mismatch` error response.
#[must_use]
pub fn negotiate_hello_response(
    protocol_version: u32,
    telemetry_shm_name: Option<String>,
    config_revision: u64,
) -> IpcResponse {
    if protocol_version != IPC_PROTOCOL_VERSION {
        return IpcResponse::Error {
            code: "protocol_mismatch".to_string(),
            message: format!(
                "IPC protocol mismatch: client={protocol_version}, daemon={IPC_PROTOCOL_VERSION}. Restart or update voxid daemon and GUI."
            ),
        };
    }
    IpcResponse::Hello {
        protocol_version: IPC_PROTOCOL_VERSION,
        engine_version: crate::VERSION.to_string(),
        shm_protocol_version: crate::driver::SHM_PROTOCOL_VERSION,
        telemetry_shm_name,
        config_revision,
    }
}

/// Answers an opt-in stream discovery Hello without changing the version 1 reply.
#[must_use]
pub fn negotiate_stream_hello_response(
    protocol_version: u32,
    telemetry_shm_name: Option<String>,
    config_revision: u64,
    stream_shm: Option<(&str, u64)>,
) -> IpcResponse {
    if protocol_version != STREAM_HELLO_PROTOCOL_VERSION {
        return negotiate_hello_response(protocol_version, telemetry_shm_name, config_revision);
    }

    match stream_shm {
        Some((name, epoch)) => IpcResponse::StreamHello {
            name: name.to_owned(),
            epoch,
        },
        None => IpcResponse::Error {
            code: "stream_shm_unavailable".to_string(),
            message: "Audio stream shared memory is unavailable.".to_string(),
        },
    }
}

pub use binaural::{
    BinauralPannerProcessor, HRIR_AZIMUTH_POINTS, HRIR_ELEVATION_POINTS, HRIR_TAPS, HrirGridPoint,
    HrirTable, MAX_BINAURAL_DELAY_SAMPLES,
};
pub use compiled_graph::{
    CompiledAudioGraph, CompiledDuckingRule, CompiledDuckingTarget, DEFAULT_GRAPH_RETURN_CAPACITY,
    GraphNodeParamKey, GraphReturnConsumer, GraphReturnProducer, GraphReturnQueue,
    MAX_DUCKING_RULES, compile_ducking_rules,
};
pub use graph::{AudioGraph, BasicWaveformTap, Bs1770MeteringTap, MeteringTap, TrackListState};
pub use howling_guard::{HowlingGuard, HowlingGuardTelemetry};
#[cfg(all(unix, feature = "ipc"))]
pub use ipc::read_peer_credentials;
#[cfg(all(any(unix, windows), feature = "ipc"))]
pub use ipc::{
    DEFAULT_DAEMON_WAIT_TIMEOUT, HelloFailure, IpcClient, IpcEndpoint, IpcServer, IpcWaitOutcome,
    PersistentIpcClient, WakeupFd, WakeupPipe, engine_endpoint, player_endpoint, post_ipc_request,
    send_ipc_request, write_ipc_request,
};
#[cfg(feature = "ipc")]
pub use ipc_wire::{
    AckPayload, HelloRespPayload, IPC_FRAME_HEADER_BYTES, IPC_FRAME_MAGIC, IPC_FRAME_VERSION,
    IpcFrameKind, LiveCommitPayload, MAX_DRIVER_TOGGLES, MAX_IPC_PAYLOAD_BYTES, MAX_LIVE_COMMANDS,
    RevisionMismatchPayload, is_ipc_timeout_message, is_live_commit_encodable,
};
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub use local_bridge::LocalBridgeServer;
#[cfg(all(any(unix, windows), feature = "ipc"))]
pub use lock::{
    DaemonPhase, EnginePhase, EngineState, EngineStateFile, LockHolder, STARTUP_GRACE,
    daemon_phase, end_daemon, engine_state_path, settled_daemon_phase, starting_daemon_pid,
};
#[cfg(all(any(unix, windows), feature = "fs"))]
pub use lock::{
    RuntimeLock, default_runtime_dir, ensure_private_dir, is_lock_file_held, is_runtime_lock_held,
    lock_file_path, player_lock_file_path, service_runtime_dir, socket_file_path,
};
#[cfg(all(unix, feature = "fs"))]
pub use lock::{current_euid, login_home_dir};
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub use obs_ws::{
    OBS_EVENT_CHANNEL_CAPACITY, ObsAuthSource, ObsConnectionState, ObsInboundEvent,
    ObsWebSocketClient, apply_obs_disconnect_policy, apply_obs_scene_binding,
    apply_obs_scene_binding_with_config_profile, compute_obs_auth, find_obs_scene_binding,
    inspect_auth_source, sha256,
};
pub use queue::{
    DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandConsumer, EngineCommandProducer,
    EngineCommandQueue,
};
pub use reconciler::{EngineReconciler, InputTopologyPlan, ReconcilePlan};
pub use reverb::ReverbProcessor;
#[cfg(not(target_arch = "wasm32"))]
pub use runtime::commit_whole_config_on_runtime;
pub use runtime::{
    AudioEngineRuntime, commit_config_on_runtime, commit_config_on_runtime_with_crossfade,
    config_to_snapshot,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use runtime::{ChannelKind, CommandRoom, StopValue, stop_changes};
#[cfg(feature = "ipc")]
pub use runtime::{apply_live_commit_on_runtime, config_after_live_commit};
pub use smoothing::{DEFAULT_SMOOTHING_MS, DEFAULT_SMOOTHING_SAMPLES, SmoothedParam};
pub use stops::{STOP_COMMAND_RESERVE, with_stops_of};
#[cfg(all(any(unix, windows), not(target_arch = "wasm32"), feature = "ipc"))]
pub use telemetry_shm::current_user_telemetry_shm_name;
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub use telemetry_shm::unlink_telemetry_shm;
pub use telemetry_shm::{
    TELEMETRY_FLAG_CLIPPED, TELEMETRY_SHM_CAPACITY, TELEMETRY_SHM_MAGIC, TELEMETRY_SHM_VERSION,
    TelemetryBucketSlot, TelemetryHistoryBuffer, TelemetryShmHeader, default_telemetry_shm_name,
    telemetry_shm_byte_len,
};
#[cfg(all(any(unix, windows), not(target_arch = "wasm32")))]
pub use telemetry_shm::{TelemetryShmReader, TelemetryShmWriter};
#[cfg(feature = "fs")]
pub use virtual_slots::{VirtualSlotFile, read_virtual_slots, virtual_slots_path};
pub use virtual_slots::{VirtualSlotMap, VirtualSlotTable};
pub use voice_conversion::{VoiceConversionProcessor, calibrate_speaker_baseline};
pub use voice_isolation::{
    VOICE_ISOLATION_FRAME_SAMPLES, VOICE_ISOLATION_MAX_DELAY_MS, VoiceIsolationProcessor,
};

/// Errors produced by the audio engine runtime and control plane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    AlreadyRunning,
    NotRunning,
    CommandQueueFull,
    /// Only the changes that turn something off or mute it were applied. The rest was refused for
    /// the reason inside (root ADR 0287).
    OnlyStopsApplied(Box<Self>),
    InvalidConfig(String),
    Backend(AudioBackendError),
    Mixer(MixerError),
    Ipc(String),
    ProtocolMismatch {
        expected: u32,
        actual: u32,
        message: String,
    },
    UnsupportedTarget(String),
    /// The thread that opens the audio devices does not come back (root ADR 0289).
    IoRecoveryStalled,
    /// The audio devices are being opened again, or a lost one is about to be closed. The same change
    /// can be made after that (root ADR 0279).
    IoRecovering,
    /// The audio was lost and is not running again yet (root ADR 0289).
    AudioStopped,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => write!(f, "audio engine is already running"),
            Self::NotRunning => write!(f, "audio engine is not running"),
            Self::CommandQueueFull => write!(f, "engine command queue is full"),
            Self::OnlyStopsApplied(reason) => write!(
                f,
                "only the changes that turn off or mute devices were applied; the rest was refused: {reason}"
            ),
            Self::InvalidConfig(msg) => write!(f, "invalid engine configuration: {msg}"),
            Self::Backend(err) => write!(f, "backend error: {err}"),
            Self::Mixer(err) => write!(f, "mixer error: {err}"),
            Self::Ipc(msg) => write!(f, "IPC error: {msg}"),
            Self::ProtocolMismatch { message, .. } => write!(f, "IPC protocol mismatch: {message}"),
            Self::UnsupportedTarget(msg) => write!(f, "unsupported target: {msg}"),
            Self::IoRecoveryStalled => write!(f, "audio devices are not responding"),
            Self::IoRecovering => write!(f, "audio devices are being opened again"),
            Self::AudioStopped => write!(f, "audio is stopped"),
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
    SetSmoothingMs(f32),
    ApplySnapshot(MixerSnapshot),
    #[serde(skip)]
    SwapCompiledGraph(Box<CompiledAudioGraph>),
    ClearCompiledGraph,
    /// Replaces the BGM and foley track lists (root ADR 0252).
    #[serde(skip)]
    SwapTrackLists(Box<graph::TrackListState>),
    /// Fades out an input that the next swap of the inputs ends. `seq` comes with the last of them;
    /// the audio thread reports it when all are silent (root ADR 0279).
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(skip)]
    SilenceInput {
        id: InputId,
        seq: Option<u64>,
    },
    /// Takes the inputs that wait in their own queue (root ADR 0279).
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(skip)]
    SwapInputTopology,
    /// Connects the deck inputs to the streams of the player (root ADR 0262).
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    #[serde(skip)]
    SwapStreamInputs(Box<graph::stream_input::StreamBindings>),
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
    FoleyLoadClip {
        track_idx: usize,
        clip: DecodedAudioClip,
    },
    FoleyLoopPlay {
        track_idx: usize,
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
    SeClearClip {
        clip_idx: usize,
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

impl EngineCommand {
    /// Whether the command starts or stops deck playback. The control thread and the audio thread
    /// both count these commands, so [`PlaybackSnapshot::settled`] depends on their agreement
    /// (root ADR 0238).
    #[must_use]
    pub const fn is_deck_playback(&self) -> bool {
        matches!(
            self,
            Self::BgmPlay { .. }
                | Self::BgmStop { .. }
                | Self::BgmSwitch { .. }
                | Self::FoleyLoopPlay { .. }
        )
    }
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
    Hello {
        protocol_version: u32,
    },
    PollTelemetry {
        epoch: u64,
        since_seq: u64,
        max_buckets: usize,
    },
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
    /// Turns an input or an output ON or OFF (root ADR 0301). `kind` is as in
    /// [`Self::DevicesMute`].
    DevicesEnabled {
        id: String,
        kind: Option<String>,
        enabled: bool,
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
    #[cfg(feature = "ipc")]
    LiveCommit(LiveCommitPayload),
    Shutdown,
    GetConfig,
    CatalogList,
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
    /// Starts or stops one foley loop track (ADR 0223).
    FoleyPlay {
        track_id: String,
        playing: bool,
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
    /// Reads what the BGM deck and the foley loops are playing (root ADR 0238).
    PlaybackStatus,
    /// On-demand non-destructive I/O diagnostics snapshot over cold JSON IPC (ADR 0192).
    IoDiagnostics,
    /// Replaces the current preview with the audio file at the absolute `path` and answers
    /// without waiting for the decode (root ADR 0230).
    PreviewPlay {
        path: String,
    },
    /// Stops the preview only while `preview_id` is the current one (root ADR 0230).
    PreviewStop {
        preview_id: u64,
    },
    /// Reads the preview state and renews the lease of the current preview (root ADR 0230).
    PreviewStatus {
        preview_id: u64,
    },
    /// Only the player answers it (root ADR 0262).
    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    Player(crate::player::request::PlayerRequest),
}

impl IpcRequest {
    /// Whether the request only asks for something, so that the engine stays as it is
    /// (root ADR 0243).
    #[must_use]
    pub const fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::Hello { .. }
                | Self::PollTelemetry { .. }
                | Self::Status
                | Self::DevicesList { .. }
                | Self::GetConfig
                | Self::CatalogList
                | Self::ProfilerStatus
                | Self::ProfilerReport { .. }
                | Self::ProfilerTrace
                | Self::SeQueueStatus { .. }
                | Self::PlaybackStatus
                | Self::IoDiagnostics
                | Self::PreviewStatus { .. }
        )
    }
}

/// Playback phase of the BGM deck (root ADR 0238).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BgmPlaybackPhase {
    Stopped,
    Playing,
    FadingOut,
}

/// What the BGM deck and the foley loops are playing in the audio graph (root ADR 0238).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    /// Every deck command accepted so far has reached the audio thread.
    pub settled: bool,
    pub bgm_phase: BgmPlaybackPhase,
    /// `None` exactly when `bgm_phase` is `Stopped`.
    pub bgm_track_id: Option<String>,
    /// Ids of the playing foley loops, in config order.
    pub foley_playing: Vec<String>,
}

/// Phase of a preview owned by the daemon (root ADR 0230).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewPhase {
    /// Waiting for the decoder or decoding.
    Loading,
    /// The clip was sent to the audio thread.
    Playing,
    /// Played to the end, or stopped by another client's `SendCommand(StopPreview)`.
    Ended,
    /// Stopped by a request, by lease expiry, or by a newer preview; also an unknown id.
    Stopped,
    /// The file could not be read or decoded.
    Failed,
}

/// Answer to every `Preview*` request (root ADR 0230).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewSnapshot {
    pub preview_id: u64,
    pub phase: PreviewPhase,
    /// `0` unless `Playing`, and until the audio thread has taken the clip.
    pub cursor_frames: u64,
    /// `0` until the decode finishes.
    pub total_frames: u64,
    /// `false` when the monitor bus reaches no device.
    pub monitor_audible: bool,
    /// `Some` only when `Failed`.
    #[serde(default)]
    pub error: Option<String>,
}

/// Source category of a faulted audio device or file entry (ADR 0197).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FaultedSourceKind {
    #[default]
    Input,
    OutputBus,
    MasterOutput,
    SeButton,
    /// BGM deck track or foley loop; `device_id` is the track id (ADR 0223).
    BgmTrack,
    FoleyTrack,
}

/// Direction of a faulted audio device or source entry (ADR 0197).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultedDeviceDirection {
    Input,
    Output,
}

/// Normalized failure category for user-facing diagnosis and recovery routing (ADR 0197).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultReasonKind {
    DeviceNotFound,
    PermissionDenied,
    FileMissing,
    SampleRateMismatch,
    StreamOpenFailed,
    Unknown,
}

/// Structured record of a single faulted device or file source returned in `IoDiagnosticsSnapshot` (ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultedDeviceEntry {
    pub device_id: String,
    pub display_name: String,
    #[serde(default)]
    pub source_kind: FaultedSourceKind,
    #[serde(default)]
    pub direction: Option<FaultedDeviceDirection>,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub reason_kind: FaultReasonKind,
    #[serde(default)]
    pub raw_error: String,
}

/// Classifies a raw audio I/O or file-source error message into a normalized [`FaultReasonKind`] (ADR 0197).
#[must_use]
pub fn classify_fault_reason(raw_error: &str, is_file_source: bool) -> FaultReasonKind {
    if is_file_source {
        return FaultReasonKind::FileMissing;
    }
    let lower = raw_error.to_ascii_lowercase();
    if lower.contains("no macos input device found")
        || lower.contains("no macos output device found")
        || lower.contains("no macos full-duplex device found")
        || lower.contains("no coreaudio process object found")
        || lower.contains("not found")
    {
        FaultReasonKind::DeviceNotFound
    } else if lower.contains("not authorized")
        || lower.contains("permission denied")
        || lower.contains("not allowed")
        || lower.contains("permission")
    {
        FaultReasonKind::PermissionDenied
    } else if lower.contains("sample rate")
        || lower.contains("sample_rate")
        || lower.contains("outputcallbackdirect")
    {
        FaultReasonKind::SampleRateMismatch
    } else if lower.contains("stream")
        || lower.contains("open failed")
        || lower.contains("osstatus")
        || lower.contains("busy")
        || lower.contains("audio unit")
        || lower.contains("coreaudio")
        || lower.contains("hardware")
    {
        FaultReasonKind::StreamOpenFailed
    } else {
        FaultReasonKind::Unknown
    }
}

/// Whether the daemon has its audio devices in hand (root ADR 0287, root ADR 0289).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoState {
    #[default]
    Running,
    /// A lost stream waits to be closed, or another thread opens all devices again.
    Recovering,
    /// The thread that opens the devices does not come back.
    Stalled,
    /// The audio was lost, and the daemon makes it anew soon.
    Rebuilding,
    /// The daemon makes it anew only after a change of the devices.
    GaveUp,
}

/// Shown with [`IoState::stopped_text`] after the loss has closed a recording.
pub const RECORDING_CLOSED_TEXT: &str = "Recording stopped because audio stopped.";

impl IoState {
    /// What a user reads while there is no audio, and `None` while there is, or is soon.
    #[must_use]
    pub const fn stopped_text(self) -> Option<&'static str> {
        match self {
            Self::Running | Self::Recovering => None,
            Self::Rebuilding => Some("Audio stopped unexpectedly. Voxid is starting it again."),
            Self::Stalled => Some(
                "Audio devices are not responding. If audio does not come back, press Restart Daemon.",
            ),
            Self::GaveUp => Some(
                "Audio could not be started again. Turn off or change the device that fails, or press Restart Daemon.",
            ),
        }
    }

    /// The name in the output of the CLI.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Recovering => "recovering",
            Self::Stalled => "stalled",
            Self::Rebuilding => "rebuilding",
            Self::GaveUp => "gave_up",
        }
    }
}

/// Non-destructive I/O diagnostics snapshot returned by `IpcRequest::IoDiagnostics` (ADR 0192, ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IoDiagnosticsSnapshot {
    pub clock_mode: crate::telemetry::IoClockMode,
    pub faulted_slots: u32,
    #[serde(default)]
    pub recent_warnings: Vec<String>,
    #[serde(default)]
    pub capture_stream_metrics: Vec<crate::io::CaptureStreamLatencyReport>,
    #[serde(default)]
    pub faulted_devices: Vec<FaultedDeviceEntry>,
    #[serde(default)]
    pub io_state: IoState,
    /// A recording was closed because the audio was lost (root ADR 0289).
    #[serde(default)]
    pub recording_closed: bool,
}

/// Newline-delimited JSON response returned over local Unix domain socket IPC.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IpcResponse {
    Ok,
    Hello {
        protocol_version: u32,
        engine_version: String,
        shm_protocol_version: u32,
        telemetry_shm_name: Option<String>,
        config_revision: u64,
    },
    /// Name and daemon generation for an opt-in local stream connection.
    StreamHello {
        name: String,
        epoch: u64,
    },
    TelemetryBatch {
        epoch: u64,
        latest_seq: u64,
        buckets: Vec<WaveformBucket>,
    },
    Status(AudioEngineStatus),
    Config(VoxidConfig),
    #[cfg(feature = "ipc")]
    Ack(AckPayload),
    #[cfg(feature = "ipc")]
    RevisionMismatch(RevisionMismatchPayload),
    Catalog(CatalogSnapshot),
    SeQueueStatus(Vec<SeQueueStatusEntry>),
    /// Playback state of the decks (root ADR 0238).
    Playback(PlaybackSnapshot),
    ProfilerReport(crate::profiler::ProfilerReport),
    ProfilerTraceJson(String),
    IoDiagnostics(IoDiagnosticsSnapshot),
    /// State of a preview (root ADR 0230).
    Preview(PreviewSnapshot),
    /// Answer of the player (root ADR 0262).
    #[cfg(all(feature = "ipc", feature = "fs", not(target_arch = "wasm32")))]
    Player(crate::player::request::PlayerResponse),
    Error {
        code: String,
        message: String,
    },
}

/// Placement of the audio engine according to the launch mode.
///
/// `voxid-gui` never embeds the engine on native targets; it is always an
/// `AttachedClient` (root ADR 0226).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeMode {
    /// Headless daemon started via `voxid run`.
    HeadlessDaemon,
    /// `voxid-gui` attached to an existing headless daemon over IPC.
    AttachedClient,
    /// In-process engine running in `wasm32` without IPC.
    WasmInProcess,
}

#[cfg(all(test, feature = "ipc"))]
mod adr0197_tests {
    use super::*;
    use crate::telemetry::IoClockMode;

    #[test]
    fn adr0197_i1_io_diagnostics_snapshot_legacy_compat_and_roundtrip() {
        let legacy_json = r#"{"clock_mode":"timer_fallback","faulted_slots":1}"#;
        let parsed: IoDiagnosticsSnapshot =
            serde_json::from_str(legacy_json).expect("legacy JSON must deserialize");
        assert_eq!(parsed.clock_mode, IoClockMode::TimerFallback);
        assert_eq!(parsed.faulted_slots, 1);
        assert!(parsed.faulted_devices.is_empty());

        let snap = IoDiagnosticsSnapshot {
            io_state: IoState::Recovering,
            recording_closed: false,
            clock_mode: IoClockMode::OutputCallbackDirect,
            faulted_slots: 1,
            recent_warnings: Vec::new(),
            capture_stream_metrics: Vec::new(),
            faulted_devices: vec![
                FaultedDeviceEntry {
                    device_id: "in-7".to_string(),
                    display_name: "AirPods Pro".to_string(),
                    source_kind: FaultedSourceKind::Input,
                    direction: Some(FaultedDeviceDirection::Input),
                    driver_device: Some("30-A7-F5-2A-AD-E3:input".to_string()),
                    reason_kind: FaultReasonKind::DeviceNotFound,
                    raw_error: "no macOS input device found".to_string(),
                },
                FaultedDeviceEntry {
                    device_id: "se-1".to_string(),
                    display_name: "Airhorn".to_string(),
                    source_kind: FaultedSourceKind::SeButton,
                    direction: None,
                    driver_device: Some("assets/missing.wav".to_string()),
                    reason_kind: FaultReasonKind::FileMissing,
                    raw_error: "file not found".to_string(),
                },
            ],
        };
        let encoded = serde_json::to_string(&snap).expect("serialize");
        let decoded: IoDiagnosticsSnapshot = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, snap);

        // A daemon from before root ADR 0287 does not send the state.
        let old = encoded.replace("\"io_state\":\"recovering\"", "\"unknown\":0");
        let decoded: IoDiagnosticsSnapshot = serde_json::from_str(&old).expect("deserialize");
        assert_eq!(decoded.io_state, IoState::Running);
    }
}
