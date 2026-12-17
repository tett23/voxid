//! Platform-independent UI shell state, OBS-style group/channel filtering,
//! mixer inspector state updates, and 2D waveform history ring buffer
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md).

pub mod ring;

use std::collections::{HashMap, VecDeque};

use crate::config::GraphPortRef;
pub use ring::{WaveformConsumer, WaveformProducer, WaveformRing};

/// Maximum number of 10 ms waveform buckets retained per track (10 s).
pub const MAX_HISTORY_BUCKETS: usize = 1000;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    pub solo: bool,
    /// Allowed range: -60.0 to 12.0 dB.
    pub gain_db: f32,
    /// Allowed range: -1.0 (L) to 1.0 (R).
    pub pan: f32,
    /// Allowed range: 0.0 to 500.0 ms.
    pub delay_ms: f32,
    pub phase_inverted: bool,
    pub conversion_bypass: bool,
    pub bus_sends: Vec<BusSend>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IoGroup {
    pub id: GroupId,
    pub name: String,
    pub collapsed: bool,
    pub enabled: bool,
    pub solo: bool,
    /// Allowed range: -60.0 to 12.0 dB.
    pub gain_db: f32,
    pub member_ids: Vec<ChannelId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionTarget {
    Channel(ChannelId),
    Group(GroupId),
}

/// Center pane display mode (ADR 0011).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CenterPaneMode {
    #[default]
    Waveform2D,
    NodeEditor,
    Split,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveformScope {
    EnabledOnly,
    All,
    SelectedOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timebase {
    Ms500,
    Sec2,
    Sec10,
}

impl Timebase {
    /// Returns the number of visible 10 ms buckets for this timebase.
    #[must_use]
    pub const fn visible_bucket_count(self) -> usize {
        match self {
            Self::Ms500 => 50,
            Self::Sec2 => 200,
            Self::Sec10 => MAX_HISTORY_BUCKETS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioEngineStatus {
    pub running: bool,
    pub sample_rate_hz: u32,
    pub block_size_frames: u32,
    pub estimated_latency_ms: f32,
}

/// Fixed-size telemetry bucket sent from the audio thread over an SPSC ring buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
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
    /// Retains at most 1000 buckets (10 s).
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

    /// Appends a bucket while enforcing the 1000-bucket ring capacity and clip latch.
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

    pub fn assign_channel_group(&mut self, channel_id: ChannelId, group_id: Option<GroupId>) {
        for group in &mut self.groups {
            group.member_ids.retain(|&m| m != channel_id);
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

    pub fn set_group_solo(&mut self, id: GroupId, solo: bool) {
        if let Some(group) = self.group_mut(id) {
            group.solo = solo;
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
                    .and_then(|gid| self.group(gid))
                    .is_none_or(|g| g.enabled);
                if any_solo {
                    ch.solo || group_solo
                } else {
                    ch.enabled && group_enabled
                }
            })
            .map(|ch| ch.id)
            .collect()
    }

    /// Returns channels to display in the 2D waveform view (ADR 0004 I7).
    #[must_use]
    pub fn visible_waveform_channels(&self) -> Vec<&ChannelMixerState> {
        match self.waveform_scope {
            WaveformScope::All => self.channels.iter().collect(),
            WaveformScope::EnabledOnly => self.channels.iter().filter(|c| c.enabled).collect(),
            WaveformScope::SelectedOnly => match self.selected_target {
                Some(SelectionTarget::Channel(cid)) => {
                    self.channels.iter().filter(|c| c.id == cid).collect()
                }
                Some(SelectionTarget::Group(gid)) => self
                    .channels
                    .iter()
                    .filter(|c| c.group_id == Some(gid))
                    .collect(),
                None => Vec::new(),
            },
        }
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
}
