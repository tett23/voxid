//! Platform-independent UI shell state, OBS-style group/channel filtering,
//! mixer inspector state updates, and 2D waveform history ring buffer
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md).

pub mod loading;
pub mod ring;

use std::collections::{HashMap, VecDeque};

use crate::config::{AudioGraphConfig, GraphPortRef, HowlingProtectionMode, InputChannelMode};
pub use loading::{
    ConsentAction, ConsentPromptState, LOADING_THRESHOLD_MS, LoadingTracker, OperationId,
    PendingOperation, UiBlockingReason,
};
pub use ring::{WaveformConsumer, WaveformProducer, WaveformRing};

/// Maximum number of 2 ms waveform sub-buckets retained per track (10 s, ADR 0165).
pub const MAX_HISTORY_BUCKETS: usize = 5_000;
/// Shared SPSC ring buffer capacity for high-resolution waveform sub-buckets (ADR 0165).
pub const WAVEFORM_RING_CAPACITY: usize = 8_192;

/// Minimum allowed gain in dB.
pub const MIN_GAIN_DB: f32 = -60.0;
/// Maximum allowed gain in dB.
pub const MAX_GAIN_DB: f32 = 12.0;
/// Minimum allowed stereo pan.
pub const MIN_PAN: f32 = -1.0;
/// Maximum allowed stereo pan.
pub const MAX_PAN: f32 = 1.0;
/// Minimum allowed delay compensation in ms.
pub const MIN_DELAY_MS: f32 = 0.0;
/// Maximum allowed delay compensation in ms.
pub const MAX_DELAY_MS: f32 = 500.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ChannelId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GroupId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BusId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SnapshotId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoDirection {
    Input,
    Output,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrePostMode {
    PreFader,
    PostFader,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BusSend {
    pub bus_id: BusId,
    pub level_db: f32,
    pub mode: PrePostMode,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelMixerState {
    pub id: ChannelId,
    pub name: String,
    pub direction: IoDirection,
    pub group_id: Option<GroupId>,
    pub enabled: bool,
    /// Whether a corresponding `GraphNodeKind::Input` or `Output` node exists
    /// in `config.graph` (defaults to `true` when `config.graph` is `None`, ADR 0205).
    pub has_graph_node: bool,
    pub solo: bool,
    /// Allowed range: -60.0 to 12.0 dB.
    pub gain_db: f32,
    /// Allowed range: -1.0 (L) to 1.0 (R).
    pub pan: f32,
    /// Allowed range: 0.0 to 500.0 ms.
    pub delay_ms: f32,
    pub phase_inverted: bool,
    pub conversion_bypass: bool,
    pub channel_mode: InputChannelMode,
    pub bus_sends: Vec<BusSend>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IoGroup {
    pub id: GroupId,
    pub name: String,
    pub direction: IoDirection,
    pub collapsed: bool,
    pub enabled: bool,
    pub mute: bool,
    pub solo: bool,
    pub monitor: bool,
    /// Allowed range: -60.0 to 12.0 dB.
    pub gain_db: f32,
    pub member_ids: Vec<ChannelId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionTarget {
    Channel(ChannelId),
    Group(GroupId),
}

/// Center pane display mode (ADR 0011, ADR 0094).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CenterPaneMode {
    #[default]
    Waveform2D,
    NodeEditor,
    Split,
}

impl CenterPaneMode {
    /// Returns whether the waveform pane is visible in this mode (ADR 0102).
    #[must_use]
    pub const fn is_waveform_visible(self) -> bool {
        matches!(self, Self::Waveform2D | Self::Split)
    }

    /// Returns whether the node editor pane is visible in this mode (ADR 0102).
    #[must_use]
    pub const fn is_node_editor_visible(self) -> bool {
        matches!(self, Self::NodeEditor | Self::Split)
    }

    /// Toggles the waveform pane while keeping at least one pane visible (ADR 0102).
    #[must_use]
    pub const fn toggle_waveform(self) -> Self {
        match self {
            Self::Waveform2D => Self::Waveform2D,
            Self::NodeEditor => Self::Split,
            Self::Split => Self::NodeEditor,
        }
    }

    /// Toggles the node editor pane while keeping at least one pane visible (ADR 0102).
    #[must_use]
    pub const fn toggle_node_editor(self) -> Self {
        match self {
            Self::Waveform2D => Self::Split,
            Self::NodeEditor => Self::NodeEditor,
            Self::Split => Self::Waveform2D,
        }
    }
}

/// Left sidebar tab selection (ADR 0019, ADR 0094).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarTab {
    #[default]
    Devices,
    Assets,
}

/// Extended inspector selection target supporting graph nodes and edges (ADR 0011).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphSelectionTarget {
    Channel(ChannelId),
    Group(GroupId),
    GraphNode(String),
    GraphEdge {
        from: GraphPortRef,
        to: GraphPortRef,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SidebarFilter {
    pub query: String,
    pub enabled_only: bool,
}

/// Empty state kind for the left sidebar (ADR 0016).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarEmptyState {
    /// At least one channel or group is visible.
    None,
    /// Neither channels nor groups are configured.
    NoDevicesConfigured,
    /// Devices exist, but current search query or filter matches none.
    NoFilterMatches { has_query: bool, enabled_only: bool },
}

/// Empty state kind for the center 2D waveform pane (ADR 0016).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveformEmptyState {
    /// At least one waveform track is visible.
    None,
    /// No channels are configured.
    NoDevicesConfigured,
    /// Channels exist, but none are enabled under `EnabledOnly`.
    NoEnabledChannels,
    /// `SelectedOnly` is active, but no displayable channel is selected.
    NoSelectedChannel,
}

/// Empty state kind for the node editor canvas (ADR 0016).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeEditorEmptyState {
    /// At least one node exists in the graph.
    None,
    /// No nodes exist in the graph.
    NoNodes,
}

/// Empty state kind for the inspector pane when nothing is selected (ADR 0016).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorEmptyState {
    /// A channel, group, graph node, or graph edge is selected.
    Selected,
    /// No channels or groups are configured and nothing is selected.
    NoDevicesConfigured,
    /// Channels or groups exist, but nothing is selected.
    NothingSelected,
}

/// Candidate availability state for a catalog picker category (ADR 0016).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerCategoryState {
    /// One or more candidates are available.
    Available(usize),
    /// Supported on this platform, but zero candidates were found.
    Empty,
    /// Unavailable due to platform or permission restrictions.
    Unsupported,
}

/// Evaluates whether the node editor graph has any nodes (ADR 0016 I4).
#[must_use]
pub fn node_editor_empty_state(graph: &AudioGraphConfig) -> NodeEditorEmptyState {
    if graph.nodes.is_empty() {
        NodeEditorEmptyState::NoNodes
    } else {
        NodeEditorEmptyState::None
    }
}

/// Evaluates a picker category's state from support flag and item count (ADR 0016 I6).
#[must_use]
pub fn picker_category_state(supported: bool, item_count: usize) -> PickerCategoryState {
    if !supported {
        PickerCategoryState::Unsupported
    } else if item_count == 0 {
        PickerCategoryState::Empty
    } else {
        PickerCategoryState::Available(item_count)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveformScope {
    EnabledOnly,
    #[default]
    All,
    SelectedOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timebase {
    Ms100,
    Ms250,
    Ms500,
    #[default]
    Sec2,
    Sec10,
}

impl Timebase {
    /// Returns the visible time window duration in milliseconds (ADR 0165).
    #[must_use]
    pub const fn duration_ms(self) -> u32 {
        match self {
            Self::Ms100 => 100,
            Self::Ms250 => 250,
            Self::Ms500 => 500,
            Self::Sec2 => 2_000,
            Self::Sec10 => 10_000,
        }
    }

    /// Returns the number of visible 2 ms waveform sub-buckets for this timebase (ADR 0165).
    #[must_use]
    pub const fn visible_bucket_count(self) -> usize {
        match self {
            Self::Ms100 => 50,
            Self::Ms250 => 125,
            Self::Ms500 => 250,
            Self::Sec2 => 1_000,
            Self::Sec10 => MAX_HISTORY_BUCKETS,
        }
    }
}

/// オーディオ I/O ドライバのクロック駆動モード (ADR 0022)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoClockMode {
    /// 入力と出力が同一物理デバイス UID のときに使用する全二重コールバック直接駆動。
    FullDuplexCallback,
    /// マスター出力デバイスのハードウェアコールバックから直接グラフを駆動するモード。
    OutputCallbackDirect,
    /// 物理出力が存在しない仮想出力専用またはヘッドレス環境向けのタイマー駆動フォールバック。
    #[default]
    TimerFallback,
}

/// ハードウェアおよびグラフから収集した遅延内訳（フレーム単位、ADR 0023、ADR 0108）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct DeviceLatencyMetrics {
    pub actual_buffer_frames: u32,
    pub device_latency_frames: u32,
    pub safety_offset_frames: u32,
    pub graph_latency_frames: u32,
    #[serde(default)]
    pub input_device_latency_frames: u32,
    #[serde(default)]
    pub asrc_buffer_frames: u32,
}

impl DeviceLatencyMetrics {
    /// 指定されたサンプルレート（Hz）から総推定遅延（ms）を算出する。
    #[must_use]
    pub fn total_latency_ms(self, sample_rate_hz: u32) -> f32 {
        let sr = f64::from(sample_rate_hz.max(1));
        let total_frames = u64::from(self.actual_buffer_frames)
            + u64::from(self.device_latency_frames)
            + u64::from(self.safety_offset_frames)
            + u64::from(self.graph_latency_frames)
            + u64::from(self.input_device_latency_frames)
            + u64::from(self.asrc_buffer_frames);
        ((total_frames as f64) * 1000.0 / sr) as f32
    }

    /// 出力デバイスのハードウェア遅延が 10.0 ms（`sample_rate_hz / 100` フレーム）を超えるか判定する（ADR 0108）。
    #[must_use]
    pub fn is_high_output_device_latency(self, sample_rate_hz: u32) -> bool {
        let threshold_frames = sample_rate_hz.max(1) / 100; // 10.0 ms
        self.device_latency_frames > threshold_frames
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioEngineStatus {
    pub running: bool,
    pub sample_rate_hz: u32,
    pub block_size_frames: u32,
    pub estimated_latency_ms: f32,
    #[serde(default)]
    pub latency_metrics: DeviceLatencyMetrics,
    #[serde(default)]
    pub clock_mode: IoClockMode,
    #[serde(default)]
    pub howling_mode: HowlingProtectionMode,
    #[serde(default)]
    pub howling_tripped: bool,
    #[serde(default)]
    pub current_attenuation_db: f32,
    #[serde(default)]
    pub recording_active: bool,
    #[serde(default)]
    pub recording_elapsed_ms: u64,
    #[serde(default)]
    pub recording_dropped_frames: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_output_path: Option<String>,
    #[serde(default)]
    pub config_revision: u64,
}

/// Fixed-size telemetry bucket sent from the audio thread over an SPSC ring buffer.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WaveformBucket {
    pub channel_id: ChannelId,
    pub seq: u64,
    pub peak_l_linear: f32,
    pub peak_r_linear: f32,
    pub rms_l_linear: f32,
    pub rms_r_linear: f32,
    pub true_peak_dbtp: f32,
    pub lufs_momentary: f32,
    pub clipped: bool,
}

#[derive(Debug, Clone)]
pub struct TrackWaveformHistory {
    pub channel_id: ChannelId,
    /// Retains at most `MAX_HISTORY_BUCKETS` (5,000) 2 ms sub-buckets (10 s).
    pub buckets: VecDeque<WaveformBucket>,
    pub true_peak_hold_dbtp: f32,
    pub lufs_display: f32,
    pub clip_latched: bool,
}

impl TrackWaveformHistory {
    /// Creates an empty history for `channel_id`.
    #[must_use]
    pub fn new(channel_id: ChannelId) -> Self {
        Self {
            channel_id,
            buckets: VecDeque::with_capacity(MAX_HISTORY_BUCKETS),
            true_peak_hold_dbtp: -60.0,
            lufs_display: -60.0,
            clip_latched: false,
        }
    }

    /// Appends a bucket while enforcing the `MAX_HISTORY_BUCKETS`-bucket ring capacity and clip latch.
    pub fn push_bucket(&mut self, bucket: WaveformBucket) {
        if self.buckets.len() >= MAX_HISTORY_BUCKETS {
            self.buckets.pop_front();
        }
        self.buckets.push_back(bucket);
        if bucket.true_peak_dbtp > self.true_peak_hold_dbtp {
            self.true_peak_hold_dbtp = bucket.true_peak_dbtp;
        }
        self.lufs_display = bucket.lufs_momentary;
        if bucket.clipped {
            self.clip_latched = true;
        }
    }

    /// Clears the latched clip indicator.
    pub fn reset_clip(&mut self) {
        self.clip_latched = false;
        self.true_peak_hold_dbtp = self.buckets.back().map_or(-60.0, |b| b.true_peak_dbtp);
    }
}

/// Target placement when reordering a channel in [`VoxidShellState`] (ADR 0078, ADR 0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReorderPlacement {
    Top,
    Bottom,
    Before(ChannelId),
    After(ChannelId),
}

/// Backward-compatible alias for [`ReorderPlacement`] (ADR 0078, ADR 0099).
pub type ShellInputPlacement = ReorderPlacement;

#[derive(Debug, Clone)]
pub struct VoxidShellState {
    pub active_snapshot: SnapshotId,
    pub snapshots: Vec<SnapshotId>,
    pub master_bypass: bool,
    pub audio_status: AudioEngineStatus,
    pub groups: Vec<IoGroup>,
    pub channels: Vec<ChannelMixerState>,
    pub selected_target: Option<SelectionTarget>,
    pub graph_selection: Option<GraphSelectionTarget>,
    pub center_pane_mode: CenterPaneMode,
    pub sidebar_filter: SidebarFilter,
    pub waveform_scope: WaveformScope,
    pub timebase: Timebase,
    pub frozen: bool,
    pub right_pane_collapsed: bool,
    pub histories: HashMap<ChannelId, TrackWaveformHistory>,
    pub consent_prompt: Option<ConsentPromptState>,
    pub loading_tracker: LoadingTracker,
    pub cpu_usage_pct: Option<f32>,
}

/// Clamps gain in dB to `[-60.0, 12.0]`, replacing `NaN` with `0.0`.
#[must_use]
pub fn clamp_gain_db(gain_db: f32) -> f32 {
    if gain_db.is_nan() {
        0.0
    } else {
        gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB)
    }
}

/// Clamps stereo pan to `[-1.0, 1.0]`, replacing `NaN` with `0.0`.
#[must_use]
pub fn clamp_pan(pan: f32) -> f32 {
    if pan.is_nan() {
        0.0
    } else {
        pan.clamp(MIN_PAN, MAX_PAN)
    }
}

/// Clamps delay in ms to `[0.0, 500.0]`, replacing `NaN` with `0.0`.
#[must_use]
pub fn clamp_delay_ms(delay_ms: f32) -> f32 {
    if delay_ms.is_nan() {
        0.0
    } else {
        delay_ms.clamp(MIN_DELAY_MS, MAX_DELAY_MS)
    }
}

impl VoxidShellState {
    /// Creates a new shell state with the right pane collapsed by default.
    #[must_use]
    pub fn new(
        active_snapshot: SnapshotId,
        snapshots: Vec<SnapshotId>,
        audio_status: AudioEngineStatus,
    ) -> Self {
        Self {
            active_snapshot,
            snapshots,
            master_bypass: false,
            audio_status,
            groups: Vec::new(),
            channels: Vec::new(),
            selected_target: None,
            graph_selection: None,
            center_pane_mode: CenterPaneMode::default(),
            sidebar_filter: SidebarFilter::default(),
            waveform_scope: WaveformScope::All,
            timebase: Timebase::Sec2,
            frozen: false,
            right_pane_collapsed: true,
            histories: HashMap::new(),
            consent_prompt: None,
            loading_tracker: LoadingTracker::default(),
            cpu_usage_pct: None,
        }
    }

    #[must_use]
    pub fn channel(&self, id: ChannelId) -> Option<&ChannelMixerState> {
        self.channels.iter().find(|c| c.id == id)
    }

    pub fn channel_mut(&mut self, id: ChannelId) -> Option<&mut ChannelMixerState> {
        self.channels.iter_mut().find(|c| c.id == id)
    }

    #[must_use]
    pub fn group(&self, id: GroupId) -> Option<&IoGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn group_mut(&mut self, id: GroupId) -> Option<&mut IoGroup> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn add_channel(&mut self, mut channel: ChannelMixerState) {
        channel.gain_db = clamp_gain_db(channel.gain_db);
        channel.pan = clamp_pan(channel.pan);
        channel.delay_ms = clamp_delay_ms(channel.delay_ms);
        let id = channel.id;
        if let Some(gid) = channel.group_id
            && let Some(group) = self.group_mut(gid)
            && !group.member_ids.contains(&id)
        {
            group.member_ids.push(id);
        }
        self.histories
            .entry(id)
            .or_insert_with(|| TrackWaveformHistory::new(id));
        self.channels.push(channel);
    }

    pub fn remove_channel(&mut self, id: ChannelId) -> bool {
        let Some(pos) = self.channels.iter().position(|c| c.id == id) else {
            return false;
        };
        self.channels.remove(pos);
        for group in &mut self.groups {
            group.member_ids.retain(|&m| m != id);
        }
        self.histories.remove(&id);
        if self.selected_target == Some(SelectionTarget::Channel(id)) {
            self.selected_target = None;
        }
        true
    }

    pub fn add_group(&mut self, mut group: IoGroup) {
        group.gain_db = clamp_gain_db(group.gain_db);
        self.groups.push(group);
    }

    pub fn remove_group(&mut self, id: GroupId) -> bool {
        let Some(pos) = self.groups.iter().position(|g| g.id == id) else {
            return false;
        };
        self.groups.remove(pos);
        for ch in &mut self.channels {
            if ch.group_id == Some(id) {
                ch.group_id = None;
            }
        }
        if self.selected_target == Some(SelectionTarget::Group(id)) {
            self.selected_target = None;
        }
        true
    }

    pub fn assign_channel_group(
        &mut self,
        channel_id: ChannelId,
        group_id: Option<GroupId>,
    ) -> bool {
        let Some(channel_dir) = self.channel(channel_id).map(|c| c.direction) else {
            return false;
        };
        if let Some(gid) = group_id {
            let Some(target_dir) = self.group(gid).map(|g| g.direction) else {
                return false;
            };
            if target_dir != channel_dir {
                return false;
            }
        }
        for group in &mut self.groups {
            if group.direction == channel_dir {
                group.member_ids.retain(|&m| m != channel_id);
            }
        }
        if let Some(gid) = group_id
            && let Some(group) = self.group_mut(gid)
            && !group.member_ids.contains(&channel_id)
        {
            group.member_ids.push(channel_id);
        }
        if let Some(ch) = self.channel_mut(channel_id) {
            ch.group_id = group_id;
        }
        true
    }

    /// Reorders a channel (Input or Output) in `self.channels` without altering
    /// `ChannelId` or `histories`, and optionally updates its group membership (ADR 0078, ADR 0099).
    pub fn reorder_channel(
        &mut self,
        cid: ChannelId,
        placement: ReorderPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> bool {
        let Some(src_ch) = self.channel(cid) else {
            return false;
        };
        let target_dir = src_ch.direction;
        if let Some(Some(gid)) = target_group
            && self
                .group(gid)
                .is_none_or(|group| group.direction != target_dir)
        {
            return false;
        }

        let mut same_dir: Vec<ChannelMixerState> = self
            .channels
            .iter()
            .filter(|c| c.direction == target_dir)
            .cloned()
            .collect();

        let prev_ids: Vec<ChannelId> = same_dir.iter().map(|c| c.id).collect();
        let is_self_anchor = matches!(
            placement,
            ReorderPlacement::Before(anchor) | ReorderPlacement::After(anchor) if anchor == cid
        );
        if !is_self_anchor {
            if let ReorderPlacement::Before(anchor) | ReorderPlacement::After(anchor) = placement
                && !same_dir.iter().any(|c| c.id == anchor)
            {
                return false;
            }
            if let Some(pos) = same_dir.iter().position(|c| c.id == cid) {
                let moved = same_dir.remove(pos);
                match placement {
                    ReorderPlacement::Top => same_dir.insert(0, moved),
                    ReorderPlacement::Bottom => same_dir.push(moved),
                    ReorderPlacement::Before(anchor) => {
                        let dst = same_dir.iter().position(|c| c.id == anchor).unwrap_or(0);
                        same_dir.insert(dst, moved);
                    }
                    ReorderPlacement::After(anchor) => {
                        let dst = same_dir
                            .iter()
                            .position(|c| c.id == anchor)
                            .map_or(same_dir.len(), |i| i + 1);
                        same_dir.insert(dst, moved);
                    }
                }
            }
        }

        let order_changed = same_dir.iter().map(|c| c.id).ne(prev_ids);
        let prev_group = self.channel(cid).and_then(|c| c.group_id);
        let group_changed = target_group.is_some_and(|g| g != prev_group);

        let mut same_iter = same_dir.into_iter();
        for ch in &mut self.channels {
            if ch.direction == target_dir
                && let Some(next_ch) = same_iter.next()
            {
                *ch = next_ch;
            }
        }

        if let Some(group_opt) = target_group {
            self.assign_channel_group(cid, group_opt);
        }

        order_changed || group_changed
    }

    /// Reorders an input channel in `self.channels` without altering `ChannelId` or `histories`,
    /// and optionally updates its group membership (ADR 0078).
    pub fn reorder_input_channel(
        &mut self,
        cid: ChannelId,
        placement: ShellInputPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> bool {
        if self
            .channel(cid)
            .is_none_or(|c| c.direction != IoDirection::Input)
        {
            return false;
        }
        self.reorder_channel(cid, placement, target_group)
    }

    pub fn set_channel_gain_db(&mut self, id: ChannelId, gain_db: f32) {
        if let Some(ch) = self.channel_mut(id) {
            ch.gain_db = clamp_gain_db(gain_db);
        }
    }

    pub fn set_channel_pan(&mut self, id: ChannelId, pan: f32) {
        if let Some(ch) = self.channel_mut(id) {
            ch.pan = clamp_pan(pan);
        }
    }

    pub fn set_channel_delay_ms(&mut self, id: ChannelId, delay_ms: f32) {
        if let Some(ch) = self.channel_mut(id) {
            ch.delay_ms = clamp_delay_ms(delay_ms);
        }
    }

    pub fn set_channel_enabled(&mut self, id: ChannelId, enabled: bool) {
        if let Some(ch) = self.channel_mut(id) {
            ch.enabled = enabled;
        }
    }

    pub fn set_channel_solo(&mut self, id: ChannelId, solo: bool) {
        if let Some(ch) = self.channel_mut(id) {
            ch.solo = solo;
        }
    }

    pub fn set_channel_phase_inverted(&mut self, id: ChannelId, phase_inverted: bool) {
        if let Some(ch) = self.channel_mut(id) {
            ch.phase_inverted = phase_inverted;
        }
    }

    pub fn set_channel_conversion_bypass(&mut self, id: ChannelId, conversion_bypass: bool) {
        if let Some(ch) = self.channel_mut(id) {
            ch.conversion_bypass = conversion_bypass;
        }
    }

    pub fn set_channel_mode(&mut self, id: ChannelId, channel_mode: InputChannelMode) {
        if let Some(ch) = self.channel_mut(id) {
            ch.channel_mode = channel_mode;
        }
    }

    pub fn set_channel_bus_send(&mut self, id: ChannelId, send: BusSend) {
        if let Some(ch) = self.channel_mut(id) {
            let clamped = BusSend {
                level_db: clamp_gain_db(send.level_db),
                ..send
            };
            if let Some(existing) = ch.bus_sends.iter_mut().find(|s| s.bus_id == clamped.bus_id) {
                *existing = clamped;
            } else {
                ch.bus_sends.push(clamped);
            }
        }
    }

    pub fn set_group_gain_db(&mut self, id: GroupId, gain_db: f32) {
        if let Some(group) = self.group_mut(id) {
            group.gain_db = clamp_gain_db(gain_db);
        }
    }

    pub fn set_group_enabled(&mut self, id: GroupId, enabled: bool) {
        if let Some(group) = self.group_mut(id) {
            group.enabled = enabled;
        }
    }

    pub fn set_group_muted(&mut self, id: GroupId, muted: bool) {
        if let Some(group) = self.group_mut(id) {
            group.mute = muted;
        }
    }

    #[must_use]
    pub fn is_group_effectively_enabled(&self, id: GroupId) -> bool {
        self.group(id).is_none_or(|g| g.enabled && !g.mute)
    }

    #[must_use]
    pub fn is_channel_effectively_enabled(&self, channel: &ChannelMixerState) -> bool {
        channel.enabled
            && channel
                .group_id
                .is_none_or(|gid| self.is_group_effectively_enabled(gid))
    }

    pub fn set_group_solo(&mut self, id: GroupId, solo: bool) {
        if let Some(group) = self.group_mut(id) {
            group.solo = solo;
        }
    }

    pub fn set_group_monitor(&mut self, id: GroupId, monitor: bool) {
        if let Some(group) = self.group_mut(id) {
            group.monitor = monitor;
        }
    }

    pub fn toggle_group_collapsed(&mut self, id: GroupId) {
        if let Some(group) = self.group_mut(id) {
            group.collapsed = !group.collapsed;
        }
    }

    pub fn set_sidebar_filter(&mut self, filter: SidebarFilter) {
        self.sidebar_filter = filter;
    }

    /// Switches `active_snapshot` if `target` exists in `self.snapshots`.
    pub fn switch_snapshot(&mut self, target: SnapshotId) -> bool {
        if self.snapshots.contains(&target) {
            self.active_snapshot = target;
            true
        } else {
            false
        }
    }

    pub fn toggle_master_bypass(&mut self) {
        self.master_bypass = !self.master_bypass;
    }

    /// Returns the short top-bar button label for the active howling protection mode.
    #[must_use]
    pub const fn howling_mode_label(&self) -> &'static str {
        match self.audio_status.howling_mode {
            HowlingProtectionMode::AutoAttenuate => "Guard: Attenuate",
            HowlingProtectionMode::AutoDisable => "Guard: Mute",
            HowlingProtectionMode::Off => "Guard: Off",
        }
    }

    /// Returns the warning badge label when howling protection is tripped.
    #[must_use]
    pub fn howling_tripped_badge_label(&self) -> Option<String> {
        if !self.audio_status.howling_tripped {
            return None;
        }
        match self.audio_status.howling_mode {
            HowlingProtectionMode::AutoAttenuate => Some(format!(
                "GUARD {:.1} dB",
                self.audio_status.current_attenuation_db
            )),
            HowlingProtectionMode::AutoDisable => Some("GUARD MUTED".to_string()),
            HowlingProtectionMode::Off => None,
        }
    }

    /// Cycles the howling protection mode and updates local status immediately.
    pub fn cycle_howling_protection_mode(&mut self) -> HowlingProtectionMode {
        let next = self.audio_status.howling_mode.next();
        self.audio_status.howling_mode = next;
        if next == HowlingProtectionMode::Off {
            self.audio_status.howling_tripped = false;
            self.audio_status.current_attenuation_db = 0.0;
        }
        next
    }

    pub fn set_frozen(&mut self, frozen: bool) {
        self.frozen = frozen;
    }

    pub fn toggle_freeze(&mut self) {
        self.frozen = !self.frozen;
    }

    pub fn toggle_right_pane(&mut self) {
        self.right_pane_collapsed = !self.right_pane_collapsed;
    }

    /// Returns channels matching the current [`SidebarFilter`] (ADR 0004 I2).
    #[must_use]
    pub fn filtered_channels(&self) -> Vec<&ChannelMixerState> {
        let query_lower = self.sidebar_filter.query.to_lowercase();
        let has_query = !query_lower.is_empty();
        self.channels
            .iter()
            .filter(|ch| {
                if self.sidebar_filter.enabled_only && !ch.enabled {
                    return false;
                }
                if !has_query {
                    return true;
                }
                if ch.name.to_lowercase().contains(&query_lower) {
                    return true;
                }
                ch.group_id
                    .and_then(|gid| self.group(gid))
                    .is_some_and(|g| g.name.to_lowercase().contains(&query_lower))
            })
            .collect()
    }

    /// Returns channel IDs that are currently monitored (ADR 0004 I3).
    #[must_use]
    pub fn monitored_channel_ids(&self) -> Vec<ChannelId> {
        let any_solo = self.channels.iter().any(|c| c.solo) || self.groups.iter().any(|g| g.solo);
        self.channels
            .iter()
            .filter(|ch| {
                let group_solo = ch
                    .group_id
                    .and_then(|gid| self.group(gid))
                    .is_some_and(|g| g.solo);
                let group_enabled = ch
                    .group_id
                    .is_none_or(|gid| self.is_group_effectively_enabled(gid));
                if any_solo {
                    ch.solo || group_solo
                } else {
                    ch.enabled && group_enabled
                }
            })
            .map(|ch| ch.id)
            .collect()
    }

    /// Returns channels to display in the 2D waveform view (ADR 0004 I7, ADR 0100 I1, ADR 0205 I2).
    #[must_use]
    pub fn visible_waveform_channels(&self) -> Vec<&ChannelMixerState> {
        match self.waveform_scope {
            WaveformScope::All => self.channels.iter().filter(|c| c.has_graph_node).collect(),
            WaveformScope::EnabledOnly => self
                .channels
                .iter()
                .filter(|c| c.has_graph_node && self.is_channel_effectively_enabled(c))
                .collect(),
            WaveformScope::SelectedOnly => match self.selected_target {
                Some(SelectionTarget::Channel(cid)) => self
                    .channels
                    .iter()
                    .filter(|c| c.has_graph_node && c.id == cid)
                    .collect(),
                Some(SelectionTarget::Group(gid)) => self
                    .channels
                    .iter()
                    .filter(|c| c.has_graph_node && c.group_id == Some(gid))
                    .collect(),
                None => Vec::new(),
            },
        }
    }

    /// Returns true when the waveform view is filtered to enabled channels only (ADR 0071).
    #[must_use]
    pub const fn is_waveform_enabled_only(&self) -> bool {
        matches!(self.waveform_scope, WaveformScope::EnabledOnly)
    }

    /// Toggles `waveform_scope` between `WaveformScope::EnabledOnly` and `WaveformScope::All` (ADR 0071).
    pub fn toggle_waveform_enabled_only(&mut self) {
        self.waveform_scope = match self.waveform_scope {
            WaveformScope::EnabledOnly => WaveformScope::All,
            WaveformScope::All | WaveformScope::SelectedOnly => WaveformScope::EnabledOnly,
        };
    }

    /// Drains all buckets from `consumer`. When `frozen` is true, displayed
    /// histories are preserved without modification (ADR 0004 I4, I5, I6).
    pub fn drain_waveform_ring(&mut self, consumer: &mut WaveformConsumer) {
        let frozen = self.frozen;
        consumer.drain_into(|bucket| {
            if frozen {
                return;
            }
            self.histories
                .entry(bucket.channel_id)
                .or_insert_with(|| TrackWaveformHistory::new(bucket.channel_id))
                .push_bucket(bucket);
        });
    }

    /// Manually resets the latched clip indicator for `channel_id` (ADR 0004 I5).
    pub fn reset_clip(&mut self, channel_id: ChannelId) {
        if let Some(history) = self.histories.get_mut(&channel_id) {
            history.reset_clip();
        }
    }

    /// Evaluates the sidebar empty state (ADR 0016 I1, I2).
    #[must_use]
    pub fn sidebar_empty_state(&self) -> SidebarEmptyState {
        if self.channels.is_empty() && self.groups.is_empty() {
            SidebarEmptyState::NoDevicesConfigured
        } else if self.filtered_channels().is_empty() && self.groups.is_empty() {
            SidebarEmptyState::NoFilterMatches {
                has_query: !self.sidebar_filter.query.is_empty(),
                enabled_only: self.sidebar_filter.enabled_only,
            }
        } else {
            SidebarEmptyState::None
        }
    }

    /// Clears both search query and `enabled_only` sidebar filter (ADR 0016 I2).
    pub fn clear_sidebar_filter(&mut self) {
        self.sidebar_filter.query.clear();
        self.sidebar_filter.enabled_only = false;
    }

    /// Evaluates the 2D waveform empty state (ADR 0016 I3).
    #[must_use]
    pub fn waveform_empty_state(&self) -> WaveformEmptyState {
        if !self.visible_waveform_channels().is_empty() {
            return WaveformEmptyState::None;
        }
        if self.channels.is_empty() {
            return WaveformEmptyState::NoDevicesConfigured;
        }
        match self.waveform_scope {
            WaveformScope::All => WaveformEmptyState::NoDevicesConfigured,
            WaveformScope::EnabledOnly => WaveformEmptyState::NoEnabledChannels,
            WaveformScope::SelectedOnly => WaveformEmptyState::NoSelectedChannel,
        }
    }

    /// Evaluates the inspector empty state (ADR 0016 I5).
    #[must_use]
    pub fn inspector_empty_state(&self) -> InspectorEmptyState {
        if self.selected_target.is_some() || self.graph_selection.is_some() {
            InspectorEmptyState::Selected
        } else if self.channels.is_empty() && self.groups.is_empty() {
            InspectorEmptyState::NoDevicesConfigured
        } else {
            InspectorEmptyState::NothingSelected
        }
    }

    /// Returns the sole permitted modal blocking reason when a consent prompt is active (ADR 0018 I1).
    #[must_use]
    pub fn blocking_reason(&self) -> Option<UiBlockingReason> {
        self.consent_prompt.as_ref().map(|p| p.reason)
    }

    /// Requests user consent before deleting a channel (ADR 0018 A2).
    pub fn request_delete_channel_consent(
        &mut self,
        channel_id: ChannelId,
        name: impl Into<String>,
    ) {
        self.consent_prompt = Some(ConsentPromptState::delete_channel(channel_id, name));
    }

    /// Requests user consent before deleting a group (ADR 0018 A2).
    pub fn request_delete_group_consent(&mut self, group_id: GroupId, name: impl Into<String>) {
        self.consent_prompt = Some(ConsentPromptState::delete_group(group_id, name));
    }

    /// Requests user consent before uninstalling the native driver (ADR 0189).
    pub fn request_uninstall_driver_consent(&mut self) {
        self.consent_prompt = Some(ConsentPromptState::uninstall_driver());
    }

    /// Confirms the active consent prompt and returns its action, clearing the modal state.
    pub fn confirm_consent(&mut self) -> Option<ConsentAction> {
        self.consent_prompt.take().map(|p| p.action)
    }

    /// Cancels the active consent prompt and clears the modal state.
    pub fn cancel_consent(&mut self) {
        self.consent_prompt = None;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::config::{AudioGraphConfig, GraphNodeConfig, GraphNodeKind, NodePosition};

    fn empty_shell() -> VoxidShellState {
        VoxidShellState::new(
            SnapshotId("default".to_string()),
            vec![SnapshotId("default".to_string())],
            AudioEngineStatus {
                running: true,
                sample_rate_hz: 48_000,
                block_size_frames: 256,
                estimated_latency_ms: 5.33,
                latency_metrics: DeviceLatencyMetrics::default(),
                clock_mode: IoClockMode::default(),
                howling_mode: HowlingProtectionMode::default(),
                howling_tripped: false,
                current_attenuation_db: 0.0,
                recording_active: false,
                recording_elapsed_ms: 0,
                recording_dropped_frames: 0,
                recording_output_path: None,
                config_revision: 0,
            },
        )
    }

    fn make_channel(id: u32, name: &str, enabled: bool) -> ChannelMixerState {
        ChannelMixerState {
            id: ChannelId(id),
            name: name.to_string(),
            direction: IoDirection::Input,
            group_id: None,
            enabled,
            has_graph_node: true,
            solo: false,
            gain_db: 0.0,
            pan: 0.0,
            delay_ms: 0.0,
            phase_inverted: false,
            conversion_bypass: false,
            channel_mode: InputChannelMode::Stereo,
            bus_sends: Vec::new(),
        }
    }

    #[test]
    fn adr0016_i1_empty_shell_reports_no_devices_configured() {
        let shell = empty_shell();
        assert_eq!(
            shell.sidebar_empty_state(),
            SidebarEmptyState::NoDevicesConfigured
        );
    }

    #[test]
    fn adr0016_i2_filter_mismatch_distinguished_and_cleared() {
        let mut shell = empty_shell();
        shell.channels.push(make_channel(1, "Mic 1", false));

        shell.sidebar_filter.enabled_only = true;
        assert_eq!(
            shell.sidebar_empty_state(),
            SidebarEmptyState::NoFilterMatches {
                has_query: false,
                enabled_only: true,
            }
        );

        shell.sidebar_filter.enabled_only = false;
        shell.sidebar_filter.query = "nonexistent".to_string();
        assert_eq!(
            shell.sidebar_empty_state(),
            SidebarEmptyState::NoFilterMatches {
                has_query: true,
                enabled_only: false,
            }
        );

        shell.clear_sidebar_filter();
        assert_eq!(shell.sidebar_filter.query, "");
        assert!(!shell.sidebar_filter.enabled_only);
        assert_eq!(shell.sidebar_empty_state(), SidebarEmptyState::None);
    }

    #[test]
    fn adr0016_i3_waveform_empty_state_matches_scope_and_devices() {
        let mut shell = empty_shell();
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoDevicesConfigured
        );

        shell.channels.push(make_channel(1, "Mic 1", false));
        shell.waveform_scope = WaveformScope::All;
        assert_eq!(shell.waveform_empty_state(), WaveformEmptyState::None);

        shell.waveform_scope = WaveformScope::EnabledOnly;
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoEnabledChannels
        );

        shell.waveform_scope = WaveformScope::SelectedOnly;
        shell.selected_target = None;
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoSelectedChannel
        );

        shell.channels[0].enabled = true;
        shell.waveform_scope = WaveformScope::EnabledOnly;
        assert_eq!(shell.waveform_empty_state(), WaveformEmptyState::None);

        shell.waveform_scope = WaveformScope::SelectedOnly;
        shell.selected_target = Some(SelectionTarget::Channel(ChannelId(1)));
        assert_eq!(shell.waveform_empty_state(), WaveformEmptyState::None);
    }

    #[test]
    fn adr0016_i4_node_editor_empty_state_checks_nodes() {
        let empty_graph = AudioGraphConfig::default();
        assert_eq!(
            node_editor_empty_state(&empty_graph),
            NodeEditorEmptyState::NoNodes
        );

        let mut non_empty_graph = AudioGraphConfig::default();
        non_empty_graph.nodes.push(GraphNodeConfig {
            id: "node-1".to_string(),
            kind: GraphNodeKind::GainPan,
            label: None,
            device_id: None,
            enabled: true,
            bypass: false,
            position: NodePosition { x: 100.0, y: 100.0 },
            params: BTreeMap::new(),
        });
        assert_eq!(
            node_editor_empty_state(&non_empty_graph),
            NodeEditorEmptyState::None
        );
    }

    #[test]
    fn adr0016_i5_inspector_empty_state_checks_selection_and_devices() {
        let mut shell = empty_shell();
        assert_eq!(
            shell.inspector_empty_state(),
            InspectorEmptyState::NoDevicesConfigured
        );

        shell.channels.push(make_channel(1, "Mic 1", true));
        assert_eq!(
            shell.inspector_empty_state(),
            InspectorEmptyState::NothingSelected
        );

        shell.selected_target = Some(SelectionTarget::Channel(ChannelId(1)));
        assert_eq!(shell.inspector_empty_state(), InspectorEmptyState::Selected);

        shell.selected_target = None;
        shell.graph_selection = Some(GraphSelectionTarget::GraphNode("node-1".to_string()));
        assert_eq!(shell.inspector_empty_state(), InspectorEmptyState::Selected);
    }

    #[test]
    fn adr0016_i6_picker_category_state_distinguishes_unsupported_and_empty() {
        assert_eq!(
            picker_category_state(false, 0),
            PickerCategoryState::Unsupported
        );
        assert_eq!(
            picker_category_state(false, 3),
            PickerCategoryState::Unsupported
        );
        assert_eq!(picker_category_state(true, 0), PickerCategoryState::Empty);
        assert_eq!(
            picker_category_state(true, 1),
            PickerCategoryState::Available(1)
        );
        assert_eq!(
            picker_category_state(true, 2),
            PickerCategoryState::Available(2)
        );
    }

    #[test]
    fn adr0018_i1_blocking_reason_only_allows_user_consent() {
        let mut shell = empty_shell();
        assert_eq!(shell.blocking_reason(), None);

        let op_id = shell.loading_tracker.start("Scanning devices", 0, false);
        assert!(shell.loading_tracker.active_count() > 0);
        assert_eq!(shell.blocking_reason(), None);
        assert!(shell.loading_tracker.is_spinner_visible(1000));
        assert_eq!(shell.blocking_reason(), None);

        shell.consent_prompt = Some(ConsentPromptState {
            reason: UiBlockingReason::UserConsentRequired,
            action: ConsentAction::DeleteChannel {
                channel_id: ChannelId(1),
                name: "Mic 1".to_string(),
            },
            title: "Delete Channel".to_string(),
            message: "Delete channel \"Mic 1\"?".to_string(),
            confirm_label: "Delete".to_string(),
            cancel_label: "Cancel".to_string(),
        });
        assert_eq!(
            shell.blocking_reason(),
            Some(UiBlockingReason::UserConsentRequired)
        );

        assert!(shell.loading_tracker.finish(op_id));
    }

    #[test]
    fn adr0018_i2_empty_tracker_never_shows_spinner() {
        let tracker = LoadingTracker::default();
        assert_eq!(tracker.active_count(), 0);
        assert!(!tracker.is_spinner_visible(0));
        assert!(!tracker.is_spinner_visible(1000));
        assert!(tracker.visible_operations(1000).is_empty());
    }

    #[test]
    fn adr0018_i3_a3_below_500ms_threshold_hides_spinner() {
        let mut tracker = LoadingTracker::default();
        let _id = tracker.start("Loading config", 100, false);
        assert!(!tracker.is_spinner_visible(100));
        assert!(!tracker.is_spinner_visible(599));
        assert!(tracker.visible_operations(599).is_empty());
    }

    #[test]
    fn adr0018_i4_a3_at_or_above_500ms_shows_spinner() {
        let mut tracker = LoadingTracker::default();
        let id = tracker.start("Scanning devices", 100, true);
        assert!(tracker.is_spinner_visible(600));
        assert!(tracker.is_spinner_visible(1100));

        let visible = tracker.visible_operations(600);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, id);
        assert_eq!(visible[0].label, "Scanning devices");
        assert!(visible[0].cancellable);
    }

    #[test]
    fn adr0018_i5_a3_finishing_long_operation_clears_spinner() {
        let mut tracker = LoadingTracker::default();
        let long_id = tracker.start("Long scan", 100, true);
        let short_id = tracker.start("Quick sync", 600, false);
        // At now_ms = 700: long_id elapsed = 600 >= 500, short_id elapsed = 100 < 500
        assert!(tracker.is_spinner_visible(700));
        assert!(tracker.finish(long_id));
        assert!(!tracker.is_spinner_visible(700));

        let second_long_id = tracker.start("Second long", 150, true);
        // At now_ms = 700: second_long_id elapsed = 550 >= 500
        let third_long_id = tracker.start("Third long", 0, true);
        // At now_ms = 700: third_long_id elapsed = 700 >= 500
        assert!(tracker.finish(third_long_id));
        assert!(tracker.is_spinner_visible(700));
        assert!(tracker.finish(second_long_id));
        assert!(tracker.finish(short_id));
        assert!(!tracker.is_spinner_visible(700));
    }

    #[test]
    fn adr0018_a2_consent_prompt_lifecycle_on_delete() {
        let mut shell = empty_shell();
        shell.add_channel(make_channel(1, "Mic 1", true));
        assert_eq!(shell.blocking_reason(), None);

        shell.request_delete_channel_consent(ChannelId(1), "Mic 1");
        assert_eq!(
            shell.blocking_reason(),
            Some(UiBlockingReason::UserConsentRequired)
        );
        assert!(matches!(
            shell.consent_prompt.as_ref().map(|p| &p.action),
            Some(ConsentAction::DeleteChannel {
                channel_id: ChannelId(1),
                ..
            })
        ));

        // Cancel returns consent_prompt to None without removing channel
        shell.cancel_consent();
        assert_eq!(shell.blocking_reason(), None);
        assert!(shell.consent_prompt.is_none());
        assert!(shell.channel(ChannelId(1)).is_some());

        // Confirm returns action and clears consent_prompt
        shell.request_delete_channel_consent(ChannelId(1), "Mic 1");
        let confirmed = shell.confirm_consent();
        assert!(matches!(
            confirmed,
            Some(ConsentAction::DeleteChannel {
                channel_id: ChannelId(1),
                ..
            })
        ));
        assert_eq!(shell.blocking_reason(), None);
        assert!(shell.consent_prompt.is_none());
    }

    #[test]
    fn adr0071_i3_toggle_waveform_enabled_only_transitions() {
        let mut shell = empty_shell();
        shell.channels.push(make_channel(1, "Mic 1", true));
        shell.channels.push(make_channel(2, "Mic 2", false));

        // Initial state: WaveformScope::All
        assert_eq!(shell.waveform_scope, WaveformScope::All);
        assert!(!shell.is_waveform_enabled_only());
        assert_eq!(shell.visible_waveform_channels().len(), 2);
        assert_eq!(shell.filtered_channels().len(), 2);

        // Toggle from All -> EnabledOnly
        shell.toggle_waveform_enabled_only();
        assert_eq!(shell.waveform_scope, WaveformScope::EnabledOnly);
        assert!(shell.is_waveform_enabled_only());
        let visible = shell.visible_waveform_channels();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, ChannelId(1));
        assert_eq!(shell.waveform_empty_state(), WaveformEmptyState::None);
        // Sidebar filtered_channels remains unaffected (2 channels)
        assert_eq!(shell.filtered_channels().len(), 2);
        assert!(!shell.sidebar_filter.enabled_only);

        // Toggle from EnabledOnly -> All
        shell.toggle_waveform_enabled_only();
        assert_eq!(shell.waveform_scope, WaveformScope::All);
        assert!(!shell.is_waveform_enabled_only());
        assert_eq!(shell.visible_waveform_channels().len(), 2);

        // Toggle from SelectedOnly -> EnabledOnly
        shell.waveform_scope = WaveformScope::SelectedOnly;
        shell.selected_target = Some(SelectionTarget::Channel(ChannelId(2)));
        assert!(!shell.is_waveform_enabled_only());
        shell.toggle_waveform_enabled_only();
        assert_eq!(shell.waveform_scope, WaveformScope::EnabledOnly);
        assert!(shell.is_waveform_enabled_only());

        // When no enabled channels exist, EnabledOnly reports NoEnabledChannels
        shell.channels[0].enabled = false;
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoEnabledChannels
        );
        // Sidebar still shows both disabled channels
        assert_eq!(shell.filtered_channels().len(), 2);
    }

    fn make_group(
        id: u32,
        name: &str,
        enabled: bool,
        mute: bool,
        member_ids: Vec<ChannelId>,
    ) -> IoGroup {
        IoGroup {
            id: GroupId(id),
            name: name.to_string(),
            direction: IoDirection::Input,
            collapsed: false,
            enabled,
            mute,
            solo: false,
            monitor: false,
            gain_db: 0.0,
            member_ids,
        }
    }

    #[test]
    fn adr0100_i1_i2_enabled_only_excludes_disabled_or_muted_group_and_restores() {
        let mut shell = empty_shell();
        let gid = GroupId(10);
        shell.add_group(make_group(
            10,
            "Voices",
            true,
            false,
            vec![ChannelId(1), ChannelId(2)],
        ));

        let mut ch1 = make_channel(1, "Mic 1", true);
        ch1.group_id = Some(gid);
        let mut ch2 = make_channel(2, "Mic 2", false);
        ch2.group_id = Some(gid);
        let ch3 = make_channel(3, "Solo Mic", true);

        shell.add_channel(ch1);
        shell.add_channel(ch2);
        shell.add_channel(ch3);
        shell.waveform_scope = WaveformScope::EnabledOnly;

        // Initially: ch1 (enabled, group enabled & unmuted) and ch3 (ungrouped, enabled)
        let visible_ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(visible_ids, vec![ChannelId(1), ChannelId(3)]);

        // Disable group -> ch1 excluded, ch3 remains, channel enabled flags preserved
        shell.set_group_enabled(gid, false);
        let visible_ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(visible_ids, vec![ChannelId(3)]);
        assert!(shell.channel(ChannelId(1)).unwrap().enabled);
        assert!(!shell.channel(ChannelId(2)).unwrap().enabled);
        assert_eq!(shell.monitored_channel_ids(), vec![ChannelId(3)]);

        // Re-enable group -> ch1 restored, ch2 still excluded
        shell.set_group_enabled(gid, true);
        let visible_ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(visible_ids, vec![ChannelId(1), ChannelId(3)]);

        // Mute group -> ch1 excluded, ch3 remains, channel enabled flags preserved
        shell.set_group_muted(gid, true);
        let visible_ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(visible_ids, vec![ChannelId(3)]);
        assert!(shell.channel(ChannelId(1)).unwrap().enabled);
        assert!(!shell.channel(ChannelId(2)).unwrap().enabled);
        assert_eq!(shell.monitored_channel_ids(), vec![ChannelId(3)]);

        // Unmute group -> ch1 restored, ch2 still excluded
        shell.set_group_muted(gid, false);
        let visible_ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(visible_ids, vec![ChannelId(1), ChannelId(3)]);
    }

    #[test]
    fn adr0100_i3_all_and_selected_only_ignore_group_enabled_and_mute() {
        let mut shell = empty_shell();
        let gid = GroupId(10);
        shell.add_group(make_group(10, "Voices", false, true, vec![ChannelId(1)]));

        let mut ch1 = make_channel(1, "Mic 1", true);
        ch1.group_id = Some(gid);
        shell.add_channel(ch1);

        // EnabledOnly hides ch1
        shell.waveform_scope = WaveformScope::EnabledOnly;
        assert!(shell.visible_waveform_channels().is_empty());

        // All ignores group enabled and mute
        shell.waveform_scope = WaveformScope::All;
        assert_eq!(shell.visible_waveform_channels().len(), 1);
        assert_eq!(shell.visible_waveform_channels()[0].id, ChannelId(1));

        // SelectedOnly ignores group enabled and mute
        shell.waveform_scope = WaveformScope::SelectedOnly;
        shell.selected_target = Some(SelectionTarget::Group(gid));
        assert_eq!(shell.visible_waveform_channels().len(), 1);
        assert_eq!(shell.visible_waveform_channels()[0].id, ChannelId(1));

        shell.selected_target = Some(SelectionTarget::Channel(ChannelId(1)));
        assert_eq!(shell.visible_waveform_channels().len(), 1);
        assert_eq!(shell.visible_waveform_channels()[0].id, ChannelId(1));
    }

    #[test]
    fn adr0100_i4_empty_state_no_enabled_channels_when_all_groups_disabled() {
        let mut shell = empty_shell();
        shell.waveform_scope = WaveformScope::EnabledOnly;
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoDevicesConfigured
        );

        let gid = GroupId(10);
        shell.add_group(make_group(10, "Voices", true, false, vec![ChannelId(1)]));
        let mut ch1 = make_channel(1, "Mic 1", true);
        ch1.group_id = Some(gid);
        shell.add_channel(ch1);
        assert_eq!(shell.waveform_empty_state(), WaveformEmptyState::None);

        // Disable group -> NoEnabledChannels
        shell.set_group_enabled(gid, false);
        assert!(shell.visible_waveform_channels().is_empty());
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoEnabledChannels
        );

        // Re-enable but mute group -> NoEnabledChannels
        shell.set_group_enabled(gid, true);
        shell.set_group_muted(gid, true);
        assert!(shell.visible_waveform_channels().is_empty());
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoEnabledChannels
        );
    }

    #[test]
    fn adr0205_i2_visible_waveform_channels_excludes_missing_graph_node() {
        let mut shell = empty_shell();
        let gid = GroupId(10);
        shell.add_group(make_group(
            10,
            "Group A",
            true,
            false,
            vec![ChannelId(1), ChannelId(2)],
        ));

        let mut ch_present_enabled = make_channel(1, "Mic Present", true);
        ch_present_enabled.group_id = Some(gid);
        ch_present_enabled.has_graph_node = true;

        let mut ch_missing_enabled = make_channel(2, "Mic Missing Enabled", true);
        ch_missing_enabled.group_id = Some(gid);
        ch_missing_enabled.has_graph_node = false;

        let mut ch_missing_disabled = make_channel(3, "Mic Missing Disabled", false);
        ch_missing_disabled.has_graph_node = false;

        let mut ch_present_disabled = make_channel(4, "Mic Present Disabled", false);
        ch_present_disabled.has_graph_node = true;

        shell.add_channel(ch_present_enabled);
        shell.add_channel(ch_missing_enabled);
        shell.add_channel(ch_missing_disabled);
        shell.add_channel(ch_present_disabled);

        // Sidebar retains all channels regardless of has_graph_node.
        assert_eq!(shell.channels.len(), 4);
        assert_eq!(shell.filtered_channels().len(), 4);

        // WaveformScope::All excludes !has_graph_node.
        shell.waveform_scope = WaveformScope::All;
        let ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![ChannelId(1), ChannelId(4)]);

        // WaveformScope::EnabledOnly excludes !has_graph_node even when enabled.
        shell.waveform_scope = WaveformScope::EnabledOnly;
        let ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![ChannelId(1)]);

        // WaveformScope::SelectedOnly (single channel) excludes !has_graph_node.
        shell.waveform_scope = WaveformScope::SelectedOnly;
        shell.selected_target = Some(SelectionTarget::Channel(ChannelId(2)));
        assert!(shell.visible_waveform_channels().is_empty());

        shell.selected_target = Some(SelectionTarget::Channel(ChannelId(1)));
        let ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![ChannelId(1)]);

        // WaveformScope::SelectedOnly (group) excludes !has_graph_node members.
        shell.selected_target = Some(SelectionTarget::Group(gid));
        let ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![ChannelId(1)]);

        // Restoring has_graph_node = true brings ch 2 back immediately.
        shell.channel_mut(ChannelId(2)).unwrap().has_graph_node = true;
        shell.waveform_scope = WaveformScope::All;
        let ids: Vec<ChannelId> = shell
            .visible_waveform_channels()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![ChannelId(1), ChannelId(2), ChannelId(4)]);

        // When all channels lose their graph node, waveform_empty_state returns scope-appropriate values.
        for ch in &mut shell.channels {
            ch.has_graph_node = false;
        }
        assert!(shell.visible_waveform_channels().is_empty());
        assert_eq!(shell.channels.len(), 4);

        shell.waveform_scope = WaveformScope::All;
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoDevicesConfigured
        );
        shell.waveform_scope = WaveformScope::EnabledOnly;
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoEnabledChannels
        );
        shell.waveform_scope = WaveformScope::SelectedOnly;
        assert_eq!(
            shell.waveform_empty_state(),
            WaveformEmptyState::NoSelectedChannel
        );
    }
}
