//! Real-time 6-stage audio graph execution with zero heap allocations and zero locks.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
pub(super) mod input_swap;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
pub(super) mod stream_input;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
use stream_input::{GraphStreamInput, StreamBindings};

use crate::config::{
    AudioTrackConfig, FoleyPlaybackMode, HowlingGuardConfig, InputChannelMode, InputSourceKind,
    VoxidConfig,
};
use crate::file_source::{
    BgmDeckProcessor, DecodedAudioClip, FileClipReturnProducer, FilePlaybackMode, FilePlaybackSlot,
    SeQueueSlot,
};
use crate::metering::{LevelMeter, METER_SAMPLE_RATE_HZ};
use crate::mixer::{
    BusId, ConversionStage, GroupId, InputId, MixerSnapshot, SendTap, SoloMode, StereoFrame,
    db_to_linear, pan_gains,
};
use crate::profile_scope;
use crate::profiler::span::{
    SPAN_DSP_BGM_SE_DECK, SPAN_GRAPH_PROCESS_BLOCK, SPAN_GRAPH_STAGE1_COMMANDS,
    SPAN_GRAPH_STAGE2_INPUT, SPAN_GRAPH_STAGE3_CONVERSION, SPAN_GRAPH_STAGE4_MIXER,
    SPAN_GRAPH_STAGE5_OUTPUT, SPAN_GRAPH_STAGE6_METERING,
};
use crate::recording::{RecordingProducer, RecordingTap};
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
use crate::stream_shm::StreamRegion;
use crate::telemetry::{ChannelId, WaveformBucket, WaveformProducer};

use super::compiled_graph::{
    CompiledAudioGraph, CompiledDuckingRule, GraphReturnProducer, MAX_DUCKING_RULES,
    ParametricEqProcessor, compile_ducking_rules, compute_ducking_gains,
};
use super::howling_guard::{HowlingGuard, HowlingGuardTelemetry};
use super::queue::EngineCommandConsumer;
use super::smoothing::{SmoothedParam, smoothing_samples_for_rate};
use super::{AudioGraphStats, BgmPlaybackPhase, EngineCommand, EngineError, PlaybackSnapshot};

/// Default frames per 10 ms waveform bucket at 48 kHz.
pub const DEFAULT_METERING_FRAMES: usize = 480;

/// Hook for audio metering taps (stage 6 of [`AudioGraph::process_block`]).
///
/// Implementations must not allocate or lock inside [`MeteringTap::process_channel`].
pub trait MeteringTap: Send {
    /// Preallocates per-channel metering state for `num_channels` channels.
    fn reset(&mut self, num_channels: usize);

    /// Gives each channel the state of the channel with the number in `from`, which only grows, and
    /// starts the others anew. Runs on the audio thread, so it must not allocate or free for up to
    /// [`MAX_METER_CHANNELS`] channels (root ADR 0279). Without an implementation, all channels start
    /// anew by [`Self::reset`], which then has to keep that rule.
    fn move_channels(&mut self, from: &[Option<usize>]) {
        self.reset(from.len());
    }

    /// Feeds one audio block for `channel_index` and pushes [`WaveformBucket`]s
    /// into `producer` when a 10 ms window completes.
    fn process_channel(
        &mut self,
        channel_index: usize,
        channel_id: ChannelId,
        samples: &[StereoFrame],
        sample_rate_hz: u32,
        producer: &mut WaveformProducer,
    );
}

/// Inputs and outputs that a graph can have.
pub const MAX_METER_CHANNELS: usize =
    crate::config::MAX_MIXER_INPUTS + crate::config::MAX_MIXER_OUTPUTS;

/// Vector of `len` channels with written memory for all that a swap of the inputs may bring.
fn new_channels<T>(len: usize, mut new: impl FnMut() -> T) -> Vec<T> {
    let mut channels = Vec::with_capacity(len.max(MAX_METER_CHANNELS));
    channels.resize_with(len.max(MAX_METER_CHANNELS), &mut new);
    channels.truncate(len);
    channels
}

/// See [`MeteringTap::move_channels`].
fn move_channels<T>(channels: &mut Vec<T>, from: &[Option<usize>], mut new: impl FnMut() -> T) {
    // First all to the left, so that none is overwritten when they go to the right after that.
    let mut kept = 0;
    let old_len = channels.len();
    for old in from.iter().flatten().filter(|old| **old < old_len) {
        channels.swap(kept, *old);
        kept += 1;
    }
    channels.resize_with(from.len(), &mut new);
    for (to, old) in from.iter().enumerate().rev() {
        if old.is_some_and(|old| old < old_len) {
            kept -= 1;
            channels.swap(kept, to);
        } else {
            channels[to] = new();
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ChannelMeterAcc {
    frames: usize,
    peak_l: f32,
    peak_r: f32,
    sum_sq_l: f64,
    sum_sq_r: f64,
    clipped: bool,
    seq: u64,
}

/// Default lightweight metering tap emitting [`WaveformBucket`] every 2 ms (96 frames at 48 kHz, ADR 0165).
#[derive(Debug, Clone)]
pub struct BasicWaveformTap {
    channels: Vec<ChannelMeterAcc>,
}

impl Default for BasicWaveformTap {
    fn default() -> Self {
        Self::new(0)
    }
}

impl BasicWaveformTap {
    /// Creates a preallocated metering tap for `num_channels`.
    #[must_use]
    pub fn new(num_channels: usize) -> Self {
        Self {
            channels: new_channels(num_channels, ChannelMeterAcc::default),
        }
    }
}

impl MeteringTap for BasicWaveformTap {
    fn reset(&mut self, num_channels: usize) {
        self.channels = new_channels(num_channels, ChannelMeterAcc::default);
    }

    fn move_channels(&mut self, from: &[Option<usize>]) {
        move_channels(&mut self.channels, from, ChannelMeterAcc::default);
    }

    fn process_channel(
        &mut self,
        channel_index: usize,
        channel_id: ChannelId,
        samples: &[StereoFrame],
        sample_rate_hz: u32,
        producer: &mut WaveformProducer,
    ) {
        let Some(acc) = self.channels.get_mut(channel_index) else {
            return;
        };
        let window_frames = ((sample_rate_hz / 500).max(1)) as usize;
        for &[l, r] in samples {
            let abs_l = l.abs();
            let abs_r = r.abs();
            if abs_l > acc.peak_l {
                acc.peak_l = abs_l;
            }
            if abs_r > acc.peak_r {
                acc.peak_r = abs_r;
            }
            if abs_l >= 1.0 || abs_r >= 1.0 {
                acc.clipped = true;
            }
            acc.sum_sq_l += f64::from(l) * f64::from(l);
            acc.sum_sq_r += f64::from(r) * f64::from(r);
            acc.frames += 1;

            if acc.frames >= window_frames {
                let n = acc.frames as f64;
                let rms_l = (acc.sum_sq_l / n).sqrt() as f32;
                let rms_r = (acc.sum_sq_r / n).sqrt() as f32;
                let max_peak = acc.peak_l.max(acc.peak_r).max(1e-12);
                let true_peak_dbtp = 20.0 * max_peak.log10();
                let mean_sq = ((acc.sum_sq_l + acc.sum_sq_r) / (2.0 * n)).max(1e-12);
                let lufs_momentary = -0.691 + 10.0 * (mean_sq as f32).log10();

                let bucket = WaveformBucket {
                    channel_id,
                    seq: acc.seq,
                    peak_l_linear: acc.peak_l,
                    peak_r_linear: acc.peak_r,
                    rms_l_linear: rms_l,
                    rms_r_linear: rms_r,
                    true_peak_dbtp,
                    lufs_momentary,
                    clipped: acc.clipped,
                };
                let _ = producer.push(bucket);
                acc.seq = acc.seq.wrapping_add(1);
                acc.frames = 0;
                acc.peak_l = 0.0;
                acc.peak_r = 0.0;
                acc.sum_sq_l = 0.0;
                acc.sum_sq_r = 0.0;
                acc.clipped = false;
            }
        }
    }
}

struct ChannelTapState {
    meter: LevelMeter,
    last_true_peak_dbtp: f32,
    last_lufs_momentary: f32,
}

impl ChannelTapState {
    fn new() -> Self {
        Self {
            meter: LevelMeter::new(METER_SAMPLE_RATE_HZ).expect("48 kHz is supported"),
            last_true_peak_dbtp: crate::metering::METER_FLOOR_DB,
            last_lufs_momentary: crate::metering::METER_FLOOR_DB,
        }
    }
}

/// BS.1770-4 metering tap wrapping [`LevelMeter`] with 2 ms sub-buckets and zero audio-thread allocations (ADR 0165).
pub struct Bs1770MeteringTap {
    channels: Vec<ChannelTapState>,
    dropped_buckets: AtomicU64,
}

impl Default for Bs1770MeteringTap {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Bs1770MeteringTap {
    /// Creates a preallocated BS.1770-4 metering tap for `num_channels`.
    #[must_use]
    pub fn new(num_channels: usize) -> Self {
        Self {
            channels: new_channels(num_channels, ChannelTapState::new),
            dropped_buckets: AtomicU64::new(0),
        }
    }

    /// Returns the number of [`WaveformBucket`]s dropped because the ring was full.
    #[must_use]
    pub fn dropped_buckets(&self) -> u64 {
        self.dropped_buckets.load(Ordering::Relaxed)
    }
}

impl MeteringTap for Bs1770MeteringTap {
    fn reset(&mut self, num_channels: usize) {
        self.channels = new_channels(num_channels, ChannelTapState::new);
    }

    fn move_channels(&mut self, from: &[Option<usize>]) {
        move_channels(&mut self.channels, from, ChannelTapState::new);
    }

    fn process_channel(
        &mut self,
        channel_index: usize,
        channel_id: ChannelId,
        samples: &[StereoFrame],
        _sample_rate_hz: u32,
        producer: &mut WaveformProducer,
    ) {
        let Some(state) = self.channels.get_mut(channel_index) else {
            return;
        };
        let last_tp = std::cell::Cell::new(state.last_true_peak_dbtp);
        let last_lufs = std::cell::Cell::new(state.last_lufs_momentary);
        let dropped = &self.dropped_buckets;
        state.meter.process_frames_with_sub_buckets(
            samples,
            |sub| {
                let bucket = WaveformBucket {
                    channel_id,
                    seq: sub.seq,
                    peak_l_linear: sub.peak_linear[0],
                    peak_r_linear: sub.peak_linear[1],
                    rms_l_linear: sub.rms_linear[0],
                    rms_r_linear: sub.rms_linear[1],
                    true_peak_dbtp: last_tp.get(),
                    lufs_momentary: last_lufs.get(),
                    clipped: sub.clipped,
                };
                if !producer.try_push(bucket) {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
            },
            |frame| {
                last_tp.set(frame.true_peak_dbtp);
                last_lufs.set(frame.lufs_momentary);
            },
        );
        state.last_true_peak_dbtp = last_tp.get();
        state.last_lufs_momentary = last_lufs.get();
    }
}

#[derive(Debug, Clone)]
struct GraphSend {
    bus_idx: usize,
    bus_id: BusId,
    gain: SmoothedParam,
    tap: SendTap,
    enabled: bool,
}

#[derive(Debug, Clone)]
struct GraphInput {
    id: InputId,
    enabled: bool,
    muted: bool,
    active_gain: SmoothedParam,
    fader_gain: SmoothedParam,
    pan_left: SmoothedParam,
    pan_right: SmoothedParam,
    phase_sign: f32,
    delay_samples: usize,
    delay_ring: Vec<StereoFrame>,
    delay_write_pos: usize,
    conversion_bypass: bool,
    channel_mode: InputChannelMode,
    solo: SoloMode,
    group_idx: Option<usize>,
    sends: Vec<GraphSend>,
    compiled_scratch: Vec<StereoFrame>,
    eq: ParametricEqProcessor,
    /// Fades out, because a swap of the inputs ends it (root ADR 0279).
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "no driver swaps there")
    )]
    is_ending: bool,
}

#[derive(Debug, Clone)]
struct GraphGroup {
    id: GroupId,
    enabled: bool,
    muted: bool,
    solo: bool,
    monitor: bool,
    master_gain_linear: f32,
    gain: SmoothedParam,
}

#[derive(Debug, Clone)]
struct GraphBus {
    id: BusId,
    group_idx: Option<usize>,
    master_gain_linear: f32,
    master_gain: SmoothedParam,
    muted: bool,
    monitor: bool,
    buffer: Vec<StereoFrame>,
    eq: ParametricEqProcessor,
    master_eq: ParametricEqProcessor,
}

/// Lock-free telemetry counters for a single SE FIFO queue (ADR 0041).
#[derive(Debug, Default)]
pub struct SeQueueTelemetry {
    pub active: AtomicUsize,
    pub queued: AtomicUsize,
    pub rejected: AtomicUsize,
}

/// Lock-free copy of the deck playback state, written by the audio thread and read by the control
/// thread (root ADR 0238). The ids never change after construction, so a track index always
/// resolves against the list it was written for.
#[derive(Debug)]
pub struct DeckPlaybackTelemetry {
    bgm_track_ids: Box<[String]>,
    foley_track_ids: Box<[String]>,
    /// Phase in the high 32 bits, track index in the low 32 bits.
    bgm: AtomicU64,
    /// One flag per entry of `foley_track_ids`.
    foley: Box<[AtomicBool]>,
    /// Deck commands processed by the audio thread. Written last, read first.
    applied_commands: AtomicU64,
}

impl DeckPlaybackTelemetry {
    fn new(bgm_tracks: &[AudioTrackConfig], foley_tracks: &[AudioTrackConfig]) -> Self {
        let ids = |tracks: &[AudioTrackConfig]| tracks.iter().map(|t| t.id.clone()).collect();
        Self {
            bgm_track_ids: ids(bgm_tracks),
            foley_track_ids: ids(foley_tracks),
            bgm: AtomicU64::new(pack_bgm(BgmPlaybackPhase::Stopped, None)),
            foley: foley_tracks
                .iter()
                .map(|_| AtomicBool::new(false))
                .collect(),
            applied_commands: AtomicU64::new(0),
        }
    }

    /// Copies the state of `previous`, whose tracks moved to `new_index`, so a reader of `self` does
    /// not see `Stopped` until the audio thread writes to it (root ADR 0252).
    fn copy_state(&self, previous: &Self, new_index: &TrackIndexMap) {
        // First, so the state read below is at least as new as the count.
        let applied_commands = previous.applied_commands.load(Ordering::Acquire);
        let (phase, track_idx) = unpack_bgm(previous.bgm.load(Ordering::Relaxed));
        let track_idx = track_idx.and_then(|idx| new_index.bgm.get(idx).copied().flatten());
        self.bgm
            .store(pack_bgm(phase, track_idx), Ordering::Relaxed);
        for (old, new) in previous.foley.iter().zip(&new_index.foley) {
            if let Some(flag) = new.and_then(|idx| self.foley.get(idx)) {
                flag.store(old.load(Ordering::Relaxed), Ordering::Relaxed);
            }
        }
        self.applied_commands
            .store(applied_commands, Ordering::Release);
    }

    /// Publishes the state without allocating or locking.
    fn publish(&self, bgm: &BgmDeckProcessor, foley: &[FilePlaybackSlot], applied_commands: u64) {
        let (phase, track_idx) = bgm.playback_state();
        self.bgm
            .store(pack_bgm(phase, track_idx), Ordering::Relaxed);
        for (flag, slot) in self.foley.iter().zip(foley) {
            flag.store(slot.is_audible(), Ordering::Relaxed);
        }
        // Last, so a reader that sees the new count also sees the state it produced.
        self.applied_commands
            .store(applied_commands, Ordering::Release);
    }

    /// Reads the state; `sent_commands` is the number of deck commands queued so far.
    pub(super) fn snapshot(&self, sent_commands: u64) -> PlaybackSnapshot {
        // First, so the state read below is at least as new as the count.
        let settled = self.applied_commands.load(Ordering::Acquire) == sent_commands;
        let (phase, track_idx) = unpack_bgm(self.bgm.load(Ordering::Relaxed));
        let bgm_track_id = track_idx.and_then(|idx| self.bgm_track_ids.get(idx).cloned());
        PlaybackSnapshot {
            settled,
            bgm_phase: if bgm_track_id.is_some() {
                phase
            } else {
                BgmPlaybackPhase::Stopped
            },
            bgm_track_id,
            foley_playing: self
                .foley_track_ids
                .iter()
                .zip(&self.foley)
                .filter(|(_, playing)| playing.load(Ordering::Relaxed))
                .map(|(id, _)| id.clone())
                .collect(),
        }
    }
}

const fn pack_bgm(phase: BgmPlaybackPhase, track_idx: Option<usize>) -> u64 {
    let (phase, idx) = match (phase, track_idx) {
        (BgmPlaybackPhase::Playing, Some(idx)) => (1, idx),
        (BgmPlaybackPhase::FadingOut, Some(idx)) => (2, idx),
        _ => (0, 0),
    };
    (phase << 32) | (idx as u64 & 0xFFFF_FFFF)
}

const fn unpack_bgm(packed: u64) -> (BgmPlaybackPhase, Option<usize>) {
    let idx = Some((packed & 0xFFFF_FFFF) as usize);
    match packed >> 32 {
        1 => (BgmPlaybackPhase::Playing, idx),
        2 => (BgmPlaybackPhase::FadingOut, idx),
        _ => (BgmPlaybackPhase::Stopped, None),
    }
}

/// New index of each old track, `None` when the track is gone or its file changed.
#[derive(Debug, Clone)]
struct TrackIndexMap {
    bgm: Vec<Option<usize>>,
    foley: Vec<Option<usize>>,
}

impl TrackIndexMap {
    fn new(
        [old_bgm, old_foley]: [&[AudioTrackConfig]; 2],
        [new_bgm, new_foley]: [&[AudioTrackConfig]; 2],
    ) -> Self {
        let map = |old: &[AudioTrackConfig], new: &[AudioTrackConfig]| {
            old.iter()
                .map(|o| new.iter().position(|n| n.id == o.id && n.path == o.path))
                .collect()
        };
        Self {
            bgm: map(old_bgm, new_bgm),
            foley: map(old_foley, new_foley),
        }
    }

    /// Moves what the old decks play to the new ones, which must not have been used yet. Neither
    /// allocates nor frees.
    fn take_over_playback(
        &self,
        (old_bgm, old_foley): (&mut BgmDeckProcessor, &mut [FilePlaybackSlot]),
        (new_bgm, new_foley): (&mut BgmDeckProcessor, &mut [FilePlaybackSlot]),
    ) {
        new_bgm.take_over_playback(old_bgm, |old| self.bgm.get(old).copied().flatten());
        for (old, new) in old_foley.iter_mut().zip(&self.foley) {
            if let Some(slot) = new.and_then(|idx| new_foley.get_mut(idx)) {
                let mode = slot.mode;
                *slot = std::mem::take(old);
                slot.mode = mode;
            }
        }
    }
}

/// Everything in the audio graph that depends on the track lists (root ADR 0252). It carries the
/// new state to the audio thread and the old state back.
#[derive(Debug, Clone)]
pub struct TrackListState {
    /// Serial number of the swap.
    seq: u64,
    bgm_deck: BgmDeckProcessor,
    bgm_tracks: Vec<AudioTrackConfig>,
    foley_slots: Vec<FilePlaybackSlot>,
    foley_tracks: Vec<AudioTrackConfig>,
    deck_playback: Arc<DeckPlaybackTelemetry>,
    new_index: TrackIndexMap,
}

/// A graph takes each swap once, so the serial number identifies it.
impl PartialEq for TrackListState {
    fn eq(&self, other: &Self) -> bool {
        self.seq == other.seq
    }
}

impl TrackListState {
    /// Builds the state for the lists of `next` on the control thread. `published` is the playback
    /// state of the lists of `current`.
    pub(super) fn new(
        seq: u64,
        current: &VoxidConfig,
        next: &VoxidConfig,
        published: &DeckPlaybackTelemetry,
    ) -> Self {
        let (bgm_tracks, foley_tracks) = (
            next.bgm_deck.tracks.clone(),
            next.foley_loops.tracks.clone(),
        );
        let new_index = TrackIndexMap::new(
            [&current.bgm_deck.tracks, &current.foley_loops.tracks],
            [&bgm_tracks, &foley_tracks],
        );
        let deck_playback = DeckPlaybackTelemetry::new(&bgm_tracks, &foley_tracks);
        deck_playback.copy_state(published, &new_index);
        Self {
            seq,
            bgm_deck: new_bgm_deck(next),
            foley_slots: new_foley_slots(&foley_tracks),
            bgm_tracks,
            foley_tracks,
            deck_playback: Arc::new(deck_playback),
            new_index,
        }
    }

    pub(super) fn deck_playback(&self) -> Arc<DeckPlaybackTelemetry> {
        Arc::clone(&self.deck_playback)
    }
}

fn new_foley_slots(tracks: &[AudioTrackConfig]) -> Vec<FilePlaybackSlot> {
    tracks
        .iter()
        .map(|track| FilePlaybackSlot {
            mode: match track.playback_mode {
                FoleyPlaybackMode::Loop => FilePlaybackMode::Loop,
                FoleyPlaybackMode::OneShot => FilePlaybackMode::OneShot,
            },
            ..FilePlaybackSlot::default()
        })
        .collect()
}

fn new_bgm_deck(config: &VoxidConfig) -> BgmDeckProcessor {
    let num_tracks = config.bgm_deck.tracks.len().max(1);
    let mut deck = BgmDeckProcessor::new(config.audio.sample_rate, num_tracks);
    deck.set_default_fade_seconds(config.bgm_deck.fade_seconds);
    deck
}

/// Real-time 6-stage audio graph processor.
pub struct AudioGraph {
    sample_rate_hz: u32,
    max_block_frames: usize,
    ramp_samples: usize,
    master_bypass: bool,
    inputs: Vec<GraphInput>,
    /// Persistent config IDs, absent for graphs built from a mixer snapshot.
    config_input_ids: Option<Vec<String>>,
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    stream_region: Option<Arc<StreamRegion>>,
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    stream_inputs: Vec<Option<GraphStreamInput>>,
    /// One slot per `foley_loops.tracks` entry.
    foley_slots: Vec<FilePlaybackSlot>,
    foley_tracks: Vec<AudioTrackConfig>,
    foley_input_index: Option<usize>,
    foley_scratch: Vec<StereoFrame>,
    file_scratch: Vec<StereoFrame>,
    preview_slot: FilePlaybackSlot,
    preview_cursor_frames: Arc<AtomicU64>,
    preview_playing: Arc<AtomicBool>,
    /// `LoadPreviewClip` commands consumed by the audio thread (root ADR 0230).
    preview_load_seq: Arc<AtomicU64>,
    bgm_deck: BgmDeckProcessor,
    bgm_tracks: Vec<AudioTrackConfig>,
    bgm_deck_input_index: Option<usize>,
    bgm_scratch: Vec<StereoFrame>,
    deck_playback: Arc<DeckPlaybackTelemetry>,
    /// Deck playback commands drained so far (root ADR 0238).
    applied_deck_commands: u64,
    se_queues: Vec<SeQueueSlot>,
    se_queue_input_indices: Vec<Option<usize>>,
    se_queue_telemetry: Vec<Arc<SeQueueTelemetry>>,
    se_clips: Vec<Option<DecodedAudioClip>>,
    se_scratch_per_queue: Vec<Vec<StereoFrame>>,
    groups: Vec<GraphGroup>,
    buses: Vec<GraphBus>,
    scratch: Vec<StereoFrame>,
    monitor_buffer: Vec<StereoFrame>,
    cmd_rx: EngineCommandConsumer,
    waveform_tx: WaveformProducer,
    conversion_stage: Option<Box<dyn ConversionStage + Send>>,
    metering_tap: Box<dyn MeteringTap>,
    compiled_graph: Option<Box<CompiledAudioGraph>>,
    graph_return_tx: Option<GraphReturnProducer>,
    track_list_return_tx: Option<GraphReturnProducer<Box<TrackListState>>>,
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    stream_return_tx: Option<GraphReturnProducer<Box<StreamBindings>>>,
    /// Swaps up to this serial number were queued before the last rebuild (root ADR 0252).
    stale_track_list_seq: u64,
    #[cfg(not(target_arch = "wasm32"))]
    input_topology_rx: Option<input_swap::InputTopologyRx>,
    /// Change whose ending inputs are not known to be silent yet.
    #[cfg(not(target_arch = "wasm32"))]
    silence_seq: Option<u64>,
    file_return_tx: Option<FileClipReturnProducer>,
    recording_tx: Option<RecordingProducer>,
    recording_active: bool,
    recording_tap: RecordingTap,
    recording_scratch: Vec<StereoFrame>,
    howling_guard: HowlingGuard,
    ducking_rules: Vec<CompiledDuckingRule>,
    input_duck_gains: Vec<Vec<f32>>,
    output_duck_gains: Vec<Vec<f32>>,
    group_gain_scratch: Vec<Vec<f32>>,
    graph_swap_fade: SmoothedParam,
    stats: AudioGraphStats,
}

impl AudioGraph {
    /// Returns the active linear smoothing ramp length in samples.
    #[must_use]
    pub const fn ramp_samples(&self) -> usize {
        self.ramp_samples
    }

    /// Returns the active legacy-mixer ducking rules slice.
    #[must_use]
    pub fn ducking_rules(&self) -> &[CompiledDuckingRule] {
        &self.ducking_rules
    }

    /// Builds a preallocated [`AudioGraph`] from a validated [`VoxidConfig`].
    pub fn from_config(
        config: &VoxidConfig,
        cmd_rx: EngineCommandConsumer,
        waveform_tx: WaveformProducer,
    ) -> Result<Self, EngineError> {
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let snapshot = super::runtime::config_to_snapshot(config)?;
        let mut graph = Self::from_snapshot(
            &snapshot,
            config.audio.sample_rate,
            config.audio.buffer_frames.max(1) as usize,
            cmd_rx,
            waveform_tx,
        )?;
        graph.howling_guard = HowlingGuard::new(&config.howling_guard, config.audio.sample_rate);
        graph.bgm_tracks.clone_from(&config.bgm_deck.tracks);
        graph.bgm_deck = new_bgm_deck(config);
        graph.foley_tracks.clone_from(&config.foley_loops.tracks);
        graph.foley_slots = new_foley_slots(&graph.foley_tracks);
        graph.deck_playback = Arc::new(DeckPlaybackTelemetry::new(
            &graph.bgm_tracks,
            &graph.foley_tracks,
        ));
        let norm = config.normalized();
        graph.config_input_ids = Some(norm.inputs.iter().map(|input| input.id.clone()).collect());
        let deck_input = |kind| norm.inputs.iter().position(|d| d.source_kind == kind);
        graph.bgm_deck_input_index = deck_input(InputSourceKind::BgmDeck);
        graph.foley_input_index = deck_input(InputSourceKind::FoleyLoops);
        graph.se_queues = norm
            .se_queues
            .iter()
            .map(|q| SeQueueSlot::new(q.max_queue_len))
            .collect();
        graph.se_queue_input_indices = norm
            .se_queues
            .iter()
            .map(|q| {
                norm.inputs
                    .iter()
                    .position(|d| d.id == q.id && d.source_kind == InputSourceKind::SeQueue)
            })
            .collect();
        graph.se_queue_telemetry = norm
            .se_queues
            .iter()
            .map(|_| Arc::new(SeQueueTelemetry::default()))
            .collect();
        graph.se_scratch_per_queue =
            vec![
                vec![[0.0, 0.0]; crate::config::MAX_BUFFER_FRAMES as usize];
                graph.se_queues.len()
            ];
        graph.se_clips = vec![None; norm.se_buttons.len().max(256)];
        for rule in compile_ducking_rules(&norm) {
            if graph.ducking_rules.len() < graph.ducking_rules.capacity() {
                graph.ducking_rules.push(rule);
            }
        }
        for (inp, cfg_in) in graph.inputs.iter_mut().zip(norm.inputs.iter()) {
            inp.eq
                .update_from_config(&cfg_in.eq, config.audio.sample_rate);
        }
        for (bus, cfg_out) in graph.buses.iter_mut().zip(norm.outputs.iter()) {
            bus.eq
                .update_from_config(&cfg_out.eq, config.audio.sample_rate);
            bus.master_eq
                .update_from_config(&norm.master_eq, config.audio.sample_rate);
        }
        if config.graph.is_some() {
            graph.compiled_graph = Some(CompiledAudioGraph::compile(
                config,
                config.audio.buffer_frames.max(1) as usize,
            )?);
        }
        Ok(graph)
    }

    /// Builds a preallocated [`AudioGraph`] from a validated [`MixerSnapshot`].
    pub fn from_snapshot(
        snapshot: &MixerSnapshot,
        sample_rate_hz: u32,
        max_block_frames: usize,
        cmd_rx: EngineCommandConsumer,
        waveform_tx: WaveformProducer,
    ) -> Result<Self, EngineError> {
        snapshot.validate()?;
        let max_block_frames = max_block_frames.clamp(
            crate::config::MIN_BUFFER_FRAMES as usize,
            crate::config::MAX_BUFFER_FRAMES as usize,
        );
        let alloc_frames = crate::config::MAX_BUFFER_FRAMES as usize;
        let ramp_samples = smoothing_samples_for_rate(sample_rate_hz);
        let max_delay_samples = ((500.0_f32 * sample_rate_hz as f32) / 1000.0).round() as usize;
        let ring_len = max_delay_samples + 1;

        let groups: Vec<GraphGroup> = snapshot
            .groups
            .iter()
            .map(|g| {
                let linear = db_to_linear(g.master_gain_db);
                GraphGroup {
                    id: g.id,
                    enabled: g.enabled,
                    muted: g.muted,
                    solo: g.solo,
                    monitor: g.monitor,
                    master_gain_linear: linear,
                    gain: SmoothedParam::new(if g.enabled && !g.muted { linear } else { 0.0 }),
                }
            })
            .collect();

        let num_groups = groups.len();

        let buses: Vec<GraphBus> = snapshot
            .buses
            .iter()
            .map(|b| {
                let master_gain_linear = db_to_linear(b.master_gain_db);
                GraphBus {
                    id: b.id,
                    group_idx: b
                        .group_id
                        .and_then(|gid| groups.iter().position(|g| g.id == gid)),
                    master_gain_linear,
                    master_gain: SmoothedParam::new(if b.muted { 0.0 } else { master_gain_linear }),
                    muted: b.muted,
                    monitor: b.monitor,
                    buffer: vec![[0.0, 0.0]; alloc_frames],
                    eq: ParametricEqProcessor::default(),
                    master_eq: ParametricEqProcessor::default(),
                }
            })
            .collect();

        let inputs: Vec<GraphInput> = snapshot
            .inputs
            .iter()
            .map(|input| {
                let (pl, pr) = pan_gains(input.pan);
                let delay_samples = ((input.delay_ms * sample_rate_hz as f32) / 1000.0)
                    .round()
                    .clamp(0.0, max_delay_samples as f32)
                    as usize;
                let group_idx = input
                    .group_id
                    .and_then(|gid| groups.iter().position(|g| g.id == gid));
                let sends = input
                    .sends
                    .values()
                    .filter_map(|s| {
                        buses
                            .iter()
                            .position(|b| b.id == s.bus_id)
                            .map(|bus_idx| GraphSend {
                                bus_idx,
                                bus_id: s.bus_id,
                                gain: SmoothedParam::new(db_to_linear(s.level_db)),
                                tap: s.tap,
                                enabled: true,
                            })
                    })
                    .collect();

                GraphInput {
                    id: input.id,
                    enabled: input.enabled,
                    muted: input.muted,
                    active_gain: SmoothedParam::new(if input.enabled && !input.muted {
                        1.0
                    } else {
                        0.0
                    }),
                    fader_gain: SmoothedParam::new(db_to_linear(input.gain_db)),
                    pan_left: SmoothedParam::new(pl),
                    pan_right: SmoothedParam::new(pr),
                    phase_sign: if input.phase_invert { -1.0 } else { 1.0 },
                    delay_samples,
                    delay_ring: vec![[0.0, 0.0]; ring_len],
                    delay_write_pos: 0,
                    conversion_bypass: input.conversion_bypass,
                    channel_mode: input.channel_mode,
                    solo: input.solo,
                    group_idx,
                    sends,
                    compiled_scratch: vec![[0.0, 0.0]; alloc_frames],
                    eq: ParametricEqProcessor::default(),
                    is_ending: false,
                }
            })
            .collect();

        let total_meter_channels = inputs.len() + buses.len();
        let num_inputs = inputs.len();
        let num_buses = buses.len();
        let bgm_deck = BgmDeckProcessor::new(sample_rate_hz, 1);
        let se_queues = Vec::new();
        let se_queue_input_indices = Vec::new();
        let se_queue_telemetry = Vec::new();
        let se_scratch_per_queue = Vec::new();
        let se_clips = vec![None; 256];
        Ok(Self {
            sample_rate_hz,
            max_block_frames,
            ramp_samples,
            master_bypass: false,
            inputs,
            config_input_ids: None,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_region: None,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_inputs: Vec::new(),
            foley_slots: Vec::new(),
            foley_tracks: Vec::new(),
            foley_input_index: None,
            foley_scratch: vec![[0.0, 0.0]; alloc_frames],
            file_scratch: vec![[0.0, 0.0]; alloc_frames],
            preview_slot: FilePlaybackSlot::default(),
            preview_cursor_frames: Arc::new(AtomicU64::new(0)),
            preview_playing: Arc::new(AtomicBool::new(false)),
            preview_load_seq: Arc::new(AtomicU64::new(0)),
            bgm_deck,
            bgm_tracks: Vec::new(),
            bgm_deck_input_index: None,
            bgm_scratch: vec![[0.0, 0.0]; alloc_frames],
            deck_playback: Arc::new(DeckPlaybackTelemetry::new(&[], &[])),
            applied_deck_commands: 0,
            se_queues,
            se_queue_input_indices,
            se_queue_telemetry,
            se_clips,
            se_scratch_per_queue,
            groups,
            buses,
            scratch: vec![[0.0, 0.0]; alloc_frames],
            monitor_buffer: vec![[0.0, 0.0]; alloc_frames],
            cmd_rx,
            waveform_tx,
            conversion_stage: None,
            metering_tap: Box::new(Bs1770MeteringTap::new(total_meter_channels)),
            compiled_graph: None,
            graph_return_tx: None,
            track_list_return_tx: None,
            #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
            stream_return_tx: None,
            stale_track_list_seq: 0,
            #[cfg(not(target_arch = "wasm32"))]
            input_topology_rx: None,
            #[cfg(not(target_arch = "wasm32"))]
            silence_seq: None,
            file_return_tx: None,
            recording_tx: None,
            recording_active: false,
            recording_tap: RecordingTap::MonitorOutput,
            recording_scratch: vec![[0.0, 0.0]; alloc_frames],
            howling_guard: HowlingGuard::new(&HowlingGuardConfig::default(), sample_rate_hz),
            ducking_rules: Vec::with_capacity(MAX_DUCKING_RULES),
            input_duck_gains: vec![vec![1.0_f32; alloc_frames]; num_inputs],
            output_duck_gains: vec![vec![1.0_f32; alloc_frames]; num_buses],
            group_gain_scratch: vec![vec![1.0_f32; alloc_frames]; num_groups],
            graph_swap_fade: SmoothedParam::new(1.0),
            stats: AudioGraphStats::default(),
        })
    }

    /// Rebuilds the graph structure (`inputs`, `buses`, `groups`, `metering_tap`,
    /// `compiled_graph`, `ducking_rules`, and `howling_guard`) from `config`
    /// while preserving existing lock-free channel endpoints and custom hooks.
    /// Must be called off the audio thread (for example while `AudioIoDriver` is stopped).
    pub fn rebuild_from_config(&mut self, config: &VoxidConfig) -> Result<(), EngineError> {
        let (_, dummy_cmd_rx) = super::queue::EngineCommandQueue::new(1);
        let (dummy_wf_tx, _) = crate::telemetry::WaveformRing::new(1);
        let mut rebuilt = Self::from_config(config, dummy_cmd_rx, dummy_wf_tx)?;
        #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
        if let (Some(region), Some(old_ids), Some(new_ids)) = (
            self.stream_region.as_ref(),
            self.config_input_ids.as_ref(),
            rebuilt.config_input_ids.as_ref(),
        ) {
            let matches: Vec<_> = self
                .stream_inputs
                .iter()
                .enumerate()
                .filter_map(|(old_index, binding)| {
                    let binding = binding.as_ref()?;
                    let input_id = old_ids.get(old_index)?;
                    new_ids
                        .iter()
                        .position(|id| id == input_id)
                        .map(|new_index| (new_index, binding.stream_index, binding.state))
                })
                .collect();
            if !matches.is_empty() {
                let bindings: Vec<_> = matches
                    .iter()
                    .map(|(input, stream, _)| (*input, *stream))
                    .collect();
                rebuilt.set_stream_inputs(Arc::clone(region), &bindings)?;
                for (new_index, _, state) in matches {
                    rebuilt.stream_inputs[new_index].as_mut().unwrap().state = state;
                }
            }
        }
        std::mem::swap(&mut self.cmd_rx, &mut rebuilt.cmd_rx);
        std::mem::swap(&mut self.waveform_tx, &mut rebuilt.waveform_tx);
        std::mem::swap(&mut self.conversion_stage, &mut rebuilt.conversion_stage);
        std::mem::swap(&mut self.graph_return_tx, &mut rebuilt.graph_return_tx);
        std::mem::swap(
            &mut self.track_list_return_tx,
            &mut rebuilt.track_list_return_tx,
        );
        #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
        std::mem::swap(&mut self.stream_return_tx, &mut rebuilt.stream_return_tx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            rebuilt.input_topology_rx = self.input_topology_rx.take();
        }
        std::mem::swap(&mut self.file_return_tx, &mut rebuilt.file_return_tx);
        std::mem::swap(&mut self.preview_slot, &mut rebuilt.preview_slot);
        std::mem::swap(
            &mut self.preview_cursor_frames,
            &mut rebuilt.preview_cursor_frames,
        );
        std::mem::swap(&mut self.preview_playing, &mut rebuilt.preview_playing);
        std::mem::swap(&mut self.preview_load_seq, &mut rebuilt.preview_load_seq);
        std::mem::swap(&mut self.recording_tx, &mut rebuilt.recording_tx);
        // Editing the track lists or the mixer must not interrupt tracks that are playing.
        if self.sample_rate_hz == rebuilt.sample_rate_hz {
            let mut new_index = TrackIndexMap::new(
                [&self.bgm_tracks, &self.foley_tracks],
                [&rebuilt.bgm_tracks, &rebuilt.foley_tracks],
            );
            // A deck without an enabled input stops: its play and stop commands are rejected.
            if !config.has_enabled_bgm_deck_input() {
                new_index.bgm.fill(None);
            }
            if !config.has_enabled_foley_loops_input() {
                new_index.foley.fill(None);
            }
            new_index.take_over_playback(
                (&mut self.bgm_deck, &mut self.foley_slots),
                (&mut rebuilt.bgm_deck, &mut rebuilt.foley_slots),
            );
        }
        rebuilt.stale_track_list_seq = self.stale_track_list_seq;
        // The command queue is kept, so the count continues. Publishing here keeps a reader from
        // seeing `Stopped` until the first block (root ADR 0238).
        rebuilt.applied_deck_commands = self.applied_deck_commands;
        rebuilt.publish_deck_playback();
        rebuilt.recording_active = self.recording_active;
        rebuilt.recording_tap = self.recording_tap;
        if let (RecordingTap::Input(InputId(old)), Some(old_ids), Some(new_ids)) = (
            self.recording_tap,
            &self.config_input_ids,
            &rebuilt.config_input_ids,
        ) {
            // The recording goes on with the input of the same id, or ends with it (root ADR 0279).
            let id = old_ids.get(old as usize);
            match id.and_then(|id| new_ids.iter().position(|new| new == id)) {
                Some(new) => rebuilt.recording_tap = RecordingTap::Input(InputId(new as u32)),
                None => rebuilt.recording_active = false,
            }
        }
        rebuilt.stats = self.stats;
        self.metering_tap
            .reset(rebuilt.inputs.len() + rebuilt.buses.len());
        std::mem::swap(&mut self.metering_tap, &mut rebuilt.metering_tap);
        *self = rebuilt;
        Ok(())
    }

    /// Returns whether input channel at `index` is currently enabled (lock-free RT read).
    #[must_use]
    pub fn is_input_enabled_at(&self, index: usize) -> Option<bool> {
        self.inputs.get(index).map(|input| input.enabled)
    }

    /// Installs stream-to-input bindings while the audio driver is stopped.
    /// Each tuple is `(graph input index, shared stream index)`; replacing the
    /// region also resets all stream reader state. A later config rebuild drops
    /// bindings from snapshot-only graphs, which have no persistent input IDs.
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub fn set_stream_inputs(
        &mut self,
        region: Arc<StreamRegion>,
        bindings: &[(usize, usize)],
    ) -> Result<(), EngineError> {
        let mut next: Vec<Option<GraphStreamInput>> = std::iter::repeat_with(|| None)
            .take(self.inputs.len())
            .collect();
        for &(input_index, stream_index) in bindings {
            if input_index >= next.len() || region.stream(stream_index).is_none() {
                return Err(EngineError::InvalidConfig(format!(
                    "invalid stream binding ({input_index}, {stream_index})"
                )));
            }
            if next[input_index].is_some() {
                return Err(EngineError::InvalidConfig(format!(
                    "duplicate stream binding for input {input_index}"
                )));
            }
            if next
                .iter()
                .flatten()
                .any(|binding| binding.stream_index == stream_index)
            {
                return Err(EngineError::InvalidConfig(format!(
                    "duplicate stream binding for stream {stream_index}"
                )));
            }
            next[input_index] = Some(GraphStreamInput::new(stream_index));
        }
        self.stream_inputs = next;
        self.stream_region = Some(region);
        Ok(())
    }

    /// Returns the cumulative algorithmic latency of active DSP nodes in frames (ADR 0108).
    #[must_use]
    pub fn latency_frames(&self) -> u32 {
        self.compiled_graph
            .as_ref()
            .map_or(0, |cg| cg.latency_frames())
    }

    /// Installs the SPSC return producer used to send replaced [`CompiledAudioGraph`]s
    /// back to the control thread for deallocation.
    pub fn set_graph_return_producer(&mut self, tx: GraphReturnProducer) {
        self.graph_return_tx = Some(tx);
    }

    /// Installs the queue that brings replaced stream bindings back to the control thread
    /// (root ADR 0262).
    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
    pub(super) fn set_stream_return_producer(
        &mut self,
        tx: GraphReturnProducer<Box<StreamBindings>>,
    ) {
        self.stream_return_tx = Some(tx);
    }

    /// Installs the SPSC return producer used to send replaced track lists
    /// back to the control thread for deallocation (root ADR 0252).
    pub fn set_track_list_return_producer(&mut self, tx: GraphReturnProducer<Box<TrackListState>>) {
        self.track_list_return_tx = Some(tx);
    }

    /// Makes the graph discard the swaps up to `seq`. They may still be in the command queue after
    /// a rebuild, and their lists are older than the rebuilt ones (root ADR 0252).
    pub(super) fn discard_track_lists_through(&mut self, seq: u64) {
        self.stale_track_list_seq = seq;
    }

    /// Exchanges the track lists for those in `lists`, keeping what plays. Neither allocates nor
    /// frees: `lists` leaves with the old state.
    fn swap_track_lists(&mut self, lists: &mut TrackListState) {
        lists.new_index.take_over_playback(
            (&mut self.bgm_deck, &mut self.foley_slots),
            (&mut lists.bgm_deck, &mut lists.foley_slots),
        );
        std::mem::swap(&mut self.bgm_deck, &mut lists.bgm_deck);
        std::mem::swap(&mut self.bgm_tracks, &mut lists.bgm_tracks);
        std::mem::swap(&mut self.foley_slots, &mut lists.foley_slots);
        std::mem::swap(&mut self.foley_tracks, &mut lists.foley_tracks);
        std::mem::swap(&mut self.deck_playback, &mut lists.deck_playback);
    }

    /// Installs the SPSC return producer used to send replaced file clips
    /// back to the control thread for deallocation.
    pub fn set_file_return_producer(&mut self, tx: FileClipReturnProducer) {
        self.file_return_tx = Some(tx);
    }

    /// Installs the SPSC recording producer used to send captured audio frames
    /// to the background WAV writer thread without allocations or locks (ADR 0026).
    pub fn set_recording_producer(&mut self, tx: RecordingProducer) {
        self.recording_tx = Some(tx);
    }

    /// Installs or clears the voice conversion stage hook (must be called off the audio thread).
    pub fn set_conversion_stage(
        &mut self,
        stage: Option<Box<dyn ConversionStage + Send>>,
    ) -> Option<Box<dyn ConversionStage + Send>> {
        std::mem::replace(&mut self.conversion_stage, stage)
    }

    /// Installs a custom [`MeteringTap`] (for example BS.1770-4 metering from ADR 0006).
    pub fn set_metering_tap(&mut self, mut tap: Box<dyn MeteringTap>) {
        tap.reset(self.inputs.len() + self.buses.len());
        self.metering_tap = tap;
    }

    /// Returns a shared handle to the lock-free howling guard telemetry.
    #[must_use]
    pub fn howling_telemetry(&self) -> Arc<HowlingGuardTelemetry> {
        self.howling_guard.telemetry()
    }

    /// Returns shared handles to lock-free SE queue telemetry counters (ADR 0041).
    #[must_use]
    pub fn se_queue_telemetry(&self) -> &[Arc<SeQueueTelemetry>] {
        &self.se_queue_telemetry
    }

    /// Returns the shared handle to the deck playback state (root ADR 0238).
    #[must_use]
    pub fn deck_playback(&self) -> Arc<DeckPlaybackTelemetry> {
        Arc::clone(&self.deck_playback)
    }

    fn publish_deck_playback(&self) {
        self.deck_playback.publish(
            &self.bgm_deck,
            &self.foley_slots,
            self.applied_deck_commands,
        );
    }

    /// Returns the resolved input channel index for each configured SE queue (ADR 0076).
    #[must_use]
    pub fn se_queue_input_indices(&self) -> &[Option<usize>] {
        &self.se_queue_input_indices
    }

    /// Returns the input channel index that carries the BGM deck (ADR 0223).
    #[must_use]
    pub const fn bgm_deck_input_index(&self) -> Option<usize> {
        self.bgm_deck_input_index
    }

    /// Returns the input channel index that carries the foley loops (ADR 0223).
    #[must_use]
    pub const fn foley_input_index(&self) -> Option<usize> {
        self.foley_input_index
    }

    /// Returns the post-fader samples of input `index` from the latest block when a node graph is
    /// configured (for diagnostics/tests).
    #[must_use]
    pub fn compiled_input_block(&self, index: usize, frames: usize) -> Option<&[StereoFrame]> {
        self.inputs.get(index)?.compiled_scratch.get(..frames)
    }

    /// Returns a reference to the BGM deck processor (for diagnostics/tests).
    #[must_use]
    pub const fn bgm_deck(&self) -> &BgmDeckProcessor {
        &self.bgm_deck
    }

    /// Returns a shared handle to the lock-free foley preview playhead cursor in frames (ADR 0063).
    #[must_use]
    pub fn preview_cursor_frames(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.preview_cursor_frames)
    }

    /// Returns a shared handle to the lock-free foley preview playing flag (ADR 0063).
    #[must_use]
    pub fn preview_playing(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.preview_playing)
    }

    /// Returns a shared handle to the count of `LoadPreviewClip` commands the audio thread has
    /// consumed. It advances after `preview_playing` is written (root ADR 0230).
    #[must_use]
    pub fn preview_load_seq(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.preview_load_seq)
    }

    /// Returns execution counters for processed blocks and xruns.
    #[must_use]
    pub const fn stats(&self) -> AudioGraphStats {
        self.stats
    }

    /// Returns the active maximum block size in frames.
    #[must_use]
    pub const fn max_block_frames(&self) -> usize {
        self.max_block_frames
    }

    /// Returns `(capacity, ptr_addr)` pairs for internal work buffers (for zero-realloc tests).
    #[must_use]
    pub fn work_buffer_capacities_and_ptrs(&self) -> Vec<(usize, usize)> {
        let mut out = vec![
            (
                self.file_scratch.capacity(),
                self.file_scratch.as_ptr() as usize,
            ),
            (
                self.foley_scratch.capacity(),
                self.foley_scratch.as_ptr() as usize,
            ),
            (
                self.bgm_scratch.capacity(),
                self.bgm_scratch.as_ptr() as usize,
            ),
            (self.scratch.capacity(), self.scratch.as_ptr() as usize),
            (
                self.monitor_buffer.capacity(),
                self.monitor_buffer.as_ptr() as usize,
            ),
            (
                self.recording_scratch.capacity(),
                self.recording_scratch.as_ptr() as usize,
            ),
        ];
        for buf in &self.se_scratch_per_queue {
            out.push((buf.capacity(), buf.as_ptr() as usize));
        }
        for inp in &self.inputs {
            out.push((
                inp.compiled_scratch.capacity(),
                inp.compiled_scratch.as_ptr() as usize,
            ));
        }
        for bus in &self.buses {
            out.push((bus.buffer.capacity(), bus.buffer.as_ptr() as usize));
        }
        for g in &self.input_duck_gains {
            out.push((g.capacity(), g.as_ptr() as usize));
        }
        for g in &self.output_duck_gains {
            out.push((g.capacity(), g.as_ptr() as usize));
        }
        if let Some(ref compiled) = self.compiled_graph {
            out.extend(compiled.work_buffer_capacities_and_ptrs());
        }
        out
    }

    fn min_work_buffer_len(&self) -> usize {
        let mut min_len = self
            .file_scratch
            .len()
            .min(self.foley_scratch.len())
            .min(self.bgm_scratch.len())
            .min(self.scratch.len())
            .min(self.monitor_buffer.len())
            .min(self.recording_scratch.len());
        for buf in &self.se_scratch_per_queue {
            min_len = min_len.min(buf.len());
        }
        for inp in &self.inputs {
            min_len = min_len.min(inp.compiled_scratch.len());
        }
        #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
        for stream in self.stream_inputs.iter().flatten() {
            min_len = min_len.min(stream.scratch.len());
        }
        for bus in &self.buses {
            min_len = min_len.min(bus.buffer.len());
        }
        for g in &self.input_duck_gains {
            min_len = min_len.min(g.len());
        }
        for g in &self.output_duck_gains {
            min_len = min_len.min(g.len());
        }
        if let Some(ref compiled) = self.compiled_graph {
            min_len = min_len.min(compiled.min_work_buffer_len());
        }
        min_len
    }

    /// Updates the active block upper bound without reallocating preallocated buffers (ADR 0087).
    pub fn set_max_block_frames(&mut self, max_block_frames: usize) {
        let min_len = self.min_work_buffer_len();
        let clamped = max_block_frames
            .clamp(
                crate::config::MIN_BUFFER_FRAMES as usize,
                crate::config::MAX_BUFFER_FRAMES as usize,
            )
            .min(min_len);
        self.max_block_frames = clamped;
        if let Some(ref mut compiled) = self.compiled_graph {
            compiled.set_max_block_frames(clamped);
        }
    }

    /// Returns `true` if master bypass is enabled.
    #[must_use]
    pub const fn master_bypass(&self) -> bool {
        self.master_bypass
    }

    /// Executes one real-time block in the fixed 6-stage order without allocating or locking.
    pub fn process_block(
        &mut self,
        inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        #[cfg(not(target_arch = "wasm32"))]
        self.begin_block(|_| {});
        #[cfg(target_arch = "wasm32")]
        self.begin_block();
        self.process_begun_block(inputs, outputs, monitor, frames)
    }

    /// Runs the queued commands.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin_block(&mut self) {
        self.run_commands_to_input_swap();
    }

    /// Like [`Self::process_block`], after [`Self::begin_block`] has run the queued commands.
    pub(crate) fn process_begun_block(
        &mut self,
        inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        let processed = self.render_block(inputs, outputs, monitor, frames);
        #[cfg(not(target_arch = "wasm32"))]
        self.report_silence();
        processed
    }

    fn render_block(
        &mut self,
        inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) -> usize {
        profile_scope!(SPAN_GRAPH_PROCESS_BLOCK);
        let n = frames.min(self.max_block_frames).min(monitor.len());

        // Stage 1, the queued commands, ran before the caller read the inputs.

        // Render the BGM deck, foley loops, and SE FIFO queues once per block (zero allocation).
        let (bgm_target_input, foley_target_input) = {
            profile_scope!(SPAN_DSP_BGM_SE_DECK);
            let bgm_active = self.bgm_deck.is_playing();
            if bgm_active {
                self.bgm_deck.fill_block(&mut self.bgm_scratch[..n]);
            } else {
                self.bgm_scratch[..n].fill([0.0, 0.0]);
            }
            let foley_active = self.foley_slots.iter().any(|slot| slot.playing);
            self.foley_scratch[..n].fill([0.0, 0.0]);
            for slot in self.foley_slots.iter_mut().filter(|slot| slot.playing) {
                slot.mix_into(&mut self.foley_scratch[..n]);
            }
            self.publish_deck_playback();

            for q in 0..self.se_queues.len() {
                let slot = &mut self.se_queues[q];
                let buf = &mut self.se_scratch_per_queue[q][..n];
                if slot.active_count() > 0 || slot.queued_count() > 0 {
                    slot.fill_block(buf, &self.se_clips);
                } else {
                    buf.fill([0.0, 0.0]);
                }
                if let Some(tel) = self.se_queue_telemetry.get(q) {
                    tel.active.store(slot.active_count(), Ordering::Relaxed);
                    tel.queued.store(slot.queued_count(), Ordering::Relaxed);
                }
            }
            (
                self.bgm_deck_input_index.filter(|_| bgm_active),
                self.foley_input_index.filter(|_| foley_active),
            )
        };

        #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
        if let Some(region) = self.stream_region.as_ref() {
            for binding in self.stream_inputs.iter_mut().flatten() {
                if let Some(stream) = region.stream(binding.stream_index) {
                    stream.read_block(&mut binding.scratch[..n], &mut binding.state);
                }
            }
        }

        if let Some(mut cg) = self.compiled_graph.take() {
            let san = |x: f32| if x.is_finite() { x } else { 0.0 };
            let any_solo = self.inputs.iter().any(|i| i.solo != SoloMode::Off)
                || self.groups.iter().any(|g| g.solo);
            let m_len = monitor.len().min(n);
            monitor[..m_len].fill([0.0, 0.0]);
            let count = self.inputs.len().min(32);
            for (gi, group) in self.groups.iter_mut().enumerate() {
                if let Some(buf) = self.group_gain_scratch.get_mut(gi) {
                    let len = n.min(buf.len());
                    for sample in &mut buf[..len] {
                        *sample = group.gain.next_sample();
                    }
                }
            }
            for i in 0..count {
                let raw_in = inputs.get(i).copied().unwrap_or(&[]);
                #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
                let stream_in = self.stream_inputs.get(i).and_then(Option::as_ref);
                let bgm_for_input = bgm_target_input == Some(i);
                let foley_for_input = foley_target_input == Some(i);
                let group_idx = self.inputs[i].group_idx;
                let group_solo = group_idx
                    .and_then(|gi| self.groups.get(gi))
                    .is_some_and(|g| g.solo);
                let group_gain_slice = group_idx
                    .and_then(|gi| self.group_gain_scratch.get(gi))
                    .map(|v| &v[..n.min(v.len())]);
                let input = &mut self.inputs[i];
                for f in 0..n {
                    let base = if f < raw_in.len() {
                        [san(raw_in[f][0]), san(raw_in[f][1])]
                    } else {
                        [0.0, 0.0]
                    };
                    let mut src = base;
                    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
                    if let Some(stream) = stream_in {
                        src[0] = san(src[0] + stream.scratch[f][0]);
                        src[1] = san(src[1] + stream.scratch[f][1]);
                    }
                    if bgm_for_input {
                        src[0] = san(src[0] + self.bgm_scratch[f][0]);
                        src[1] = san(src[1] + self.bgm_scratch[f][1]);
                    }
                    if foley_for_input {
                        src[0] = san(src[0] + self.foley_scratch[f][0]);
                        src[1] = san(src[1] + self.foley_scratch[f][1]);
                    }
                    for (q, target_idx) in self.se_queue_input_indices.iter().enumerate() {
                        if *target_idx == Some(i) {
                            src[0] = san(src[0] + self.se_scratch_per_queue[q][f][0]);
                            src[1] = san(src[1] + self.se_scratch_per_queue[q][f][1]);
                        }
                    }
                    let routed = input.channel_mode.route_frame(src);
                    let act = input.active_gain.next_sample();
                    let fad = input.fader_gain.next_sample();
                    let pl = input.pan_left.next_sample();
                    let pr = input.pan_right.next_sample();
                    let grp_gain = group_gain_slice
                        .and_then(|s| s.get(f).copied())
                        .unwrap_or(1.0);
                    let pre_l = san(routed[0] * act * input.phase_sign);
                    let pre_r = san(routed[1] * act * input.phase_sign);
                    let post_l = san(pre_l * fad * pl * grp_gain);
                    let post_r = san(pre_r * fad * pr * grp_gain);
                    input.compiled_scratch[f] = [post_l, post_r];
                    if f < monitor.len() {
                        if input.solo == SoloMode::Pfl {
                            monitor[f][0] += pre_l;
                            monitor[f][1] += pre_r;
                        } else if input.solo == SoloMode::Afl || group_solo {
                            monitor[f][0] += post_l;
                            monitor[f][1] += post_r;
                        }
                    }
                }
            }

            let mut input_refs: [&[StereoFrame]; 32] = [&[]; 32];
            for (dst, inp) in input_refs.iter_mut().zip(self.inputs.iter()).take(count) {
                *dst = &inp.compiled_scratch[..n];
            }
            let processed =
                cg.process_block_pre_routed_with_ducking(&input_refs[..count], inputs, outputs, n);
            self.compiled_graph = Some(cg);

            for (i, inp) in self.inputs.iter().enumerate().take(count) {
                self.metering_tap.process_channel(
                    i,
                    ChannelId(inp.id.0),
                    &inp.compiled_scratch[..processed],
                    self.sample_rate_hz,
                    &mut self.waveform_tx,
                );
            }
            for (i, out_buf) in outputs.iter_mut().enumerate().take(self.buses.len()) {
                let len = processed.min(out_buf.len());
                let group_idx = self.buses[i].group_idx;
                let group_monitor = group_idx
                    .and_then(|gi| self.groups.get(gi))
                    .is_some_and(|gr| gr.monitor);
                let group_gain_slice = group_idx
                    .and_then(|gi| self.group_gain_scratch.get(gi))
                    .map(|v| &v[..len.min(v.len())]);
                let bus = &mut self.buses[i];
                for f in 0..len {
                    let grp_gain = group_gain_slice
                        .and_then(|s| s.get(f).copied())
                        .unwrap_or(1.0);
                    let g = bus.master_gain.next_sample() * grp_gain;
                    let l = san(out_buf[f][0] * g);
                    let r = san(out_buf[f][1] * g);
                    out_buf[f] = [l, r];
                    if !any_solo && (bus.monitor || group_monitor) {
                        monitor[f][0] += l;
                        monitor[f][1] += r;
                    }
                }
                self.metering_tap.process_channel(
                    self.inputs.len() + i,
                    ChannelId(10_000 + bus.id.0),
                    &out_buf[..len],
                    self.sample_rate_hz,
                    &mut self.waveform_tx,
                );
            }
            self.howling_guard
                .process(outputs, monitor, processed, self.sample_rate_hz);
            self.apply_graph_swap_fade(outputs, monitor, processed);
            self.push_compiled_recording_tap(outputs, monitor, processed);
            self.mix_preview_to_monitor(monitor, processed);
            self.stats.processed_blocks = self.stats.processed_blocks.wrapping_add(1);
            self.stats.last_block_frames = processed as u32;
            return processed;
        }

        for bus in &mut self.buses {
            bus.buffer[..n].fill([0.0, 0.0]);
        }
        self.monitor_buffer[..n].fill([0.0, 0.0]);

        compute_ducking_gains(
            &mut self.ducking_rules,
            inputs,
            &mut self.input_duck_gains,
            &mut self.output_duck_gains,
            n,
        );

        let any_solo = self.inputs.iter().any(|i| i.solo != SoloMode::Off)
            || self.groups.iter().any(|g| g.solo);

        // Stages 2, 3, 4 (per-input) & 6 (input metering)
        for (idx, input) in self.inputs.iter_mut().enumerate() {
            // Stage 2: Capture input slice plus deck audio (missing/disabled/non-finite -> sanitized silence).
            let scratch = &mut self.scratch[..n];
            {
                profile_scope!(SPAN_GRAPH_STAGE2_INPUT);
                let src: &[StereoFrame] = inputs.get(idx).copied().unwrap_or(&[]);
                #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
                let stream_in = self.stream_inputs.get(idx).and_then(Option::as_ref);
                let ring_len = input.delay_ring.len();

                let bgm_for_input = bgm_target_input == Some(idx);
                let foley_for_input = foley_target_input == Some(idx);
                for (f, slot) in scratch.iter_mut().enumerate() {
                    let mut raw = if input.enabled {
                        src.get(f).copied().unwrap_or([0.0, 0.0])
                    } else {
                        [0.0, 0.0]
                    };
                    if input.enabled && bgm_for_input {
                        raw[0] += self.bgm_scratch[f][0];
                        raw[1] += self.bgm_scratch[f][1];
                    }
                    #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
                    if input.enabled
                        && let Some(stream) = stream_in
                    {
                        raw[0] += stream.scratch[f][0];
                        raw[1] += stream.scratch[f][1];
                    }
                    if input.enabled && foley_for_input {
                        raw[0] += self.foley_scratch[f][0];
                        raw[1] += self.foley_scratch[f][1];
                    }
                    if input.enabled {
                        for (q, target_idx) in self.se_queue_input_indices.iter().enumerate() {
                            if *target_idx == Some(idx) {
                                raw[0] += self.se_scratch_per_queue[q][f][0];
                                raw[1] += self.se_scratch_per_queue[q][f][1];
                            }
                        }
                    }
                    let routed = input.channel_mode.route_frame(raw);
                    let phased = [routed[0] * input.phase_sign, routed[1] * input.phase_sign];
                    input.delay_ring[input.delay_write_pos] = phased;
                    let read_pos =
                        (input.delay_write_pos + ring_len - input.delay_samples) % ring_len;
                    *slot = input.delay_ring[read_pos];
                    input.delay_write_pos = (input.delay_write_pos + 1) % ring_len;
                }
            }

            // Stage 3: Conversion bypass hook & per-input parametric EQ
            {
                profile_scope!(SPAN_GRAPH_STAGE3_CONVERSION);
                if !(input.conversion_bypass || self.master_bypass)
                    && let Some(stage) = self.conversion_stage.as_deref_mut()
                {
                    stage.process(input.id, scratch);
                }
                input.eq.process_block(scratch);
            }

            // Stage 6 (input metering tap)
            {
                profile_scope!(SPAN_GRAPH_STAGE6_METERING);
                self.metering_tap.process_channel(
                    idx,
                    ChannelId(input.id.0),
                    scratch,
                    self.sample_rate_hz,
                    &mut self.waveform_tx,
                );
            }
            if self.recording_active && self.recording_tap == RecordingTap::Input(input.id) {
                self.recording_scratch[..n].copy_from_slice(scratch);
            }

            let group_solo = input
                .group_idx
                .and_then(|gi| self.groups.get(gi))
                .is_some_and(|g| g.solo);
            let group_gain_target = input
                .group_idx
                .and_then(|gi| self.groups.get(gi))
                .map_or(1.0, |g| g.gain.current);

            // Stage 4: Mixer processing with per-sample smoothed parameters.
            {
                profile_scope!(SPAN_GRAPH_STAGE4_MIXER);
                for (f, &s) in scratch.iter().enumerate() {
                    let active_g = input.active_gain.next_sample();
                    let fader_g = input.fader_gain.next_sample();
                    let pan_l = input.pan_left.next_sample();
                    let pan_r = input.pan_right.next_sample();
                    let duck_g = self
                        .input_duck_gains
                        .get(idx)
                        .and_then(|v| v.get(f))
                        .copied()
                        .unwrap_or(1.0);
                    let pre_l = s[0] * active_g * duck_g;
                    let pre_r = s[1] * active_g * duck_g;
                    let post_l = pre_l * fader_g * group_gain_target * pan_l;
                    let post_r = pre_r * fader_g * group_gain_target * pan_r;

                    for send in &mut input.sends {
                        let sg = send.gain.next_sample();
                        if !send.enabled {
                            continue;
                        }
                        let dst = &mut self.buses[send.bus_idx].buffer[f];
                        match send.tap {
                            SendTap::PreFader => {
                                dst[0] += pre_l * sg;
                                dst[1] += pre_r * sg;
                            }
                            SendTap::PostFader => {
                                dst[0] += post_l * sg;
                                dst[1] += post_r * sg;
                            }
                        }
                    }

                    if input.solo == SoloMode::Pfl {
                        self.monitor_buffer[f][0] += pre_l;
                        self.monitor_buffer[f][1] += pre_r;
                    } else if input.solo == SoloMode::Afl || group_solo {
                        self.monitor_buffer[f][0] += post_l;
                        self.monitor_buffer[f][1] += post_r;
                    }
                }
            }
        }

        // Advance group gain smoothers once per sample per block
        for group in &mut self.groups {
            for _ in 0..n {
                let _ = group.gain.next_sample();
            }
        }

        // Stage 5 & 6: Bus master gain, output write, monitor mix, and bus metering
        let num_inputs = self.inputs.len();
        for bus_idx in 0..self.buses.len() {
            let (group_gain, group_monitor) = self.buses[bus_idx]
                .group_idx
                .and_then(|gi| self.groups.get(gi))
                .map_or((1.0, false), |gr| (gr.gain.current, gr.monitor));
            let bus = &mut self.buses[bus_idx];
            {
                profile_scope!(SPAN_GRAPH_STAGE5_OUTPUT);
                for f in 0..n {
                    let mg = bus.master_gain.next_sample();
                    let duck_g = self
                        .output_duck_gains
                        .get(bus_idx)
                        .and_then(|v| v.get(f))
                        .copied()
                        .unwrap_or(1.0);
                    let g = mg * duck_g * group_gain;
                    let l = bus.buffer[f][0] * g;
                    let r = bus.buffer[f][1] * g;
                    bus.buffer[f][0] = if l.is_finite() { l } else { 0.0 };
                    bus.buffer[f][1] = if r.is_finite() { r } else { 0.0 };
                }
                bus.eq.process_block(&mut bus.buffer[..n]);
                bus.master_eq.process_block(&mut bus.buffer[..n]);
                if !any_solo && (bus.monitor || group_monitor) {
                    for f in 0..n {
                        self.monitor_buffer[f][0] += bus.buffer[f][0];
                        self.monitor_buffer[f][1] += bus.buffer[f][1];
                    }
                }

                if let Some(out_slice) = outputs.get_mut(bus_idx) {
                    let copy_n = n.min(out_slice.len());
                    out_slice[..copy_n].copy_from_slice(&bus.buffer[..copy_n]);
                }
            }

            {
                profile_scope!(SPAN_GRAPH_STAGE6_METERING);
                self.metering_tap.process_channel(
                    num_inputs + bus_idx,
                    ChannelId(10_000 + bus.id.0),
                    &bus.buffer[..n],
                    self.sample_rate_hz,
                    &mut self.waveform_tx,
                );
            }
        }

        monitor[..n].copy_from_slice(&self.monitor_buffer[..n]);
        self.howling_guard
            .process(outputs, monitor, n, self.sample_rate_hz);
        self.apply_graph_swap_fade(outputs, monitor, n);
        self.push_standard_recording_tap(outputs, monitor, n);
        self.mix_preview_to_monitor(monitor, n);
        self.stats.processed_blocks = self.stats.processed_blocks.wrapping_add(1);
        self.stats.last_block_frames = n as u32;
        n
    }

    fn apply_graph_swap_fade(
        &mut self,
        outputs: &mut [&mut [StereoFrame]],
        monitor: &mut [StereoFrame],
        frames: usize,
    ) {
        if self.graph_swap_fade.is_settled() {
            return;
        }
        for f in 0..frames {
            let gain = self.graph_swap_fade.current;
            for out_buf in outputs.iter_mut() {
                if f < out_buf.len() {
                    out_buf[f][0] *= gain;
                    out_buf[f][1] *= gain;
                }
            }
            if f < monitor.len() {
                monitor[f][0] *= gain;
                monitor[f][1] *= gain;
            }
            let _ = self.graph_swap_fade.next_sample();
        }
    }

    /// Runs the queued commands, and returns whether it stopped behind one that swaps the inputs.
    fn run_commands_to_input_swap(&mut self) -> bool {
        profile_scope!(SPAN_GRAPH_STAGE1_COMMANDS);
        while let Some(cmd) = self.cmd_rx.pop() {
            let ramp = self.ramp_samples;
            if cmd.is_deck_playback() {
                self.applied_deck_commands = self.applied_deck_commands.wrapping_add(1);
            }
            match cmd {
                EngineCommand::SetMasterBypass(bypass) => {
                    self.master_bypass = bypass;
                }
                EngineCommand::SetInputEnabled { id, enabled } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        input.enabled = enabled;
                        let target = if input.enabled && !input.muted {
                            1.0
                        } else {
                            0.0
                        };
                        input.active_gain.set_target(target, ramp);
                    }
                }
                EngineCommand::SetInputGainDb { id, gain_db } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        input.fader_gain.set_target(db_to_linear(gain_db), ramp);
                    }
                }
                EngineCommand::SetInputPan { id, pan } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        let (pl, pr) = pan_gains(pan);
                        input.pan_left.set_target(pl, ramp);
                        input.pan_right.set_target(pr, ramp);
                    }
                }
                EngineCommand::SetInputMute { id, muted } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        input.muted = muted;
                        let target = if input.enabled && !input.muted {
                            1.0
                        } else {
                            0.0
                        };
                        input.active_gain.set_target(target, ramp);
                    }
                }
                EngineCommand::SetInputBypass { id, bypass } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        input.conversion_bypass = bypass;
                    }
                }
                EngineCommand::SetInputSolo { id, solo } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        input.solo = solo;
                    }
                }
                EngineCommand::SetInputPhaseInvert { id, phase_invert } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        input.phase_sign = if phase_invert { -1.0 } else { 1.0 };
                    }
                }
                EngineCommand::SetInputDelayMs { id, delay_ms } => {
                    let sr = self.sample_rate_hz as f32;
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        let max_delay = input.delay_ring.len().saturating_sub(1);
                        input.delay_samples = ((delay_ms * sr) / 1000.0)
                            .round()
                            .clamp(0.0, max_delay as f32)
                            as usize;
                    }
                }
                EngineCommand::SetInputChannelMode { id, channel_mode } => {
                    if let Some((idx, input)) =
                        self.inputs.iter_mut().enumerate().find(|(_, i)| i.id == id)
                    {
                        input.channel_mode = channel_mode;
                        if let Some(ref mut cg) = self.compiled_graph {
                            cg.set_input_channel_mode(idx, channel_mode);
                        }
                    }
                }
                EngineCommand::SetBusGainDb { id, gain_db } => {
                    if let Some(bus) = self.buses.iter_mut().find(|b| b.id == id) {
                        let linear = db_to_linear(gain_db);
                        bus.master_gain_linear = linear;
                        let target = if bus.muted { 0.0 } else { linear };
                        bus.master_gain.set_target(target, ramp);
                    }
                }
                EngineCommand::SetBusMute { id, muted } => {
                    if let Some(bus) = self.buses.iter_mut().find(|b| b.id == id) {
                        bus.muted = muted;
                        let target = if muted { 0.0 } else { bus.master_gain_linear };
                        bus.master_gain.set_target(target, ramp);
                    }
                }
                EngineCommand::SetBusMonitor { id, monitor } => {
                    if let Some(bus) = self.buses.iter_mut().find(|b| b.id == id) {
                        bus.monitor = monitor;
                    }
                }
                EngineCommand::SetSend {
                    input_id,
                    bus_id,
                    level_db,
                    tap,
                    enabled,
                } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == input_id)
                        && let Some(send) = input.sends.iter_mut().find(|s| s.bus_id == bus_id)
                    {
                        send.tap = tap;
                        send.enabled = enabled;
                        send.gain.set_target(db_to_linear(level_db), ramp);
                    }
                }
                EngineCommand::SetGroupGainDb { id, gain_db } => {
                    if let Some(group) = self.groups.iter_mut().find(|g| g.id == id) {
                        let linear = db_to_linear(gain_db);
                        group.master_gain_linear = linear;
                        let target = if group.enabled && !group.muted {
                            linear
                        } else {
                            0.0
                        };
                        group.gain.set_target(target, ramp);
                    }
                }
                EngineCommand::SetGroupMute { id, muted } => {
                    if let Some(group) = self.groups.iter_mut().find(|g| g.id == id) {
                        group.muted = muted;
                        let target = if group.enabled && !group.muted {
                            group.master_gain_linear
                        } else {
                            0.0
                        };
                        group.gain.set_target(target, ramp);
                    }
                }
                EngineCommand::SetGroupEnabled { id, enabled } => {
                    if let Some(group) = self.groups.iter_mut().find(|g| g.id == id) {
                        group.enabled = enabled;
                        let target = if group.enabled && !group.muted {
                            group.master_gain_linear
                        } else {
                            0.0
                        };
                        group.gain.set_target(target, ramp);
                    }
                }
                EngineCommand::SetGroupSolo { id, solo } => {
                    if let Some(group) = self.groups.iter_mut().find(|g| g.id == id) {
                        group.solo = solo;
                    }
                }
                EngineCommand::SetGroupMonitor { id, monitor } => {
                    if let Some(group) = self.groups.iter_mut().find(|g| g.id == id) {
                        group.monitor = monitor;
                    }
                }
                EngineCommand::SetMonitorDevice(_) => {}
                EngineCommand::SetMaxBlockFrames(frames) => {
                    self.set_max_block_frames(frames as usize);
                }
                EngineCommand::SetSmoothingMs(ms) => {
                    let clamped = if ms.is_finite() {
                        ms.clamp(0.0, crate::config::OBS_CROSSFADE_MS_MAX)
                    } else {
                        super::smoothing::DEFAULT_SMOOTHING_MS
                    };
                    let samples = if clamped == 0.0 {
                        0
                    } else {
                        ((self.sample_rate_hz as f32) * clamped / 1000.0)
                            .round()
                            .max(1.0) as usize
                    };
                    self.ramp_samples = samples;
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_ramp_samples(samples);
                    }
                }
                EngineCommand::ApplySnapshot(snapshot) => {
                    for snap_group in &snapshot.groups {
                        if let Some(group) = self.groups.iter_mut().find(|g| g.id == snap_group.id)
                        {
                            group.enabled = snap_group.enabled;
                            group.muted = snap_group.muted;
                            group.solo = snap_group.solo;
                            group.monitor = snap_group.monitor;
                            let linear = db_to_linear(snap_group.master_gain_db);
                            group.master_gain_linear = linear;
                            let target = if snap_group.enabled && !snap_group.muted {
                                linear
                            } else {
                                0.0
                            };
                            group.gain.set_target(target, ramp);
                        }
                    }
                    for snap_in in &snapshot.inputs {
                        if let Some((idx, input)) = self
                            .inputs
                            .iter_mut()
                            .enumerate()
                            .find(|(_, i)| i.id == snap_in.id)
                        {
                            input.enabled = snap_in.enabled;
                            input.muted = snap_in.muted;
                            input.conversion_bypass = snap_in.conversion_bypass;
                            input.channel_mode = snap_in.channel_mode;
                            input.solo = snap_in.solo;
                            input.group_idx = snap_in
                                .group_id
                                .and_then(|gid| self.groups.iter().position(|g| g.id == gid));
                            if let Some(ref mut cg) = self.compiled_graph {
                                cg.set_input_channel_mode(idx, snap_in.channel_mode);
                            }
                            let active_target = if snap_in.enabled && !snap_in.muted {
                                1.0
                            } else {
                                0.0
                            };
                            input.active_gain.set_target(active_target, ramp);
                            input
                                .fader_gain
                                .set_target(db_to_linear(snap_in.gain_db), ramp);
                            let (pl, pr) = pan_gains(snap_in.pan);
                            input.pan_left.set_target(pl, ramp);
                            input.pan_right.set_target(pr, ramp);
                            for snap_send in snap_in.sends.values() {
                                if let Some(send) = input
                                    .sends
                                    .iter_mut()
                                    .find(|s| s.bus_id == snap_send.bus_id)
                                {
                                    send.tap = snap_send.tap;
                                    send.gain.set_target(db_to_linear(snap_send.level_db), ramp);
                                }
                            }
                        }
                    }
                    for snap_bus in &snapshot.buses {
                        if let Some(bus) = self.buses.iter_mut().find(|b| b.id == snap_bus.id) {
                            bus.muted = snap_bus.muted;
                            bus.monitor = snap_bus.monitor;
                            let linear = db_to_linear(snap_bus.gain_db_or_zero());
                            bus.master_gain_linear = linear;
                            bus.group_idx = snap_bus
                                .group_id
                                .and_then(|gid| self.groups.iter().position(|g| g.id == gid));
                            let target = if snap_bus.muted { 0.0 } else { linear };
                            bus.master_gain.set_target(target, ramp);
                        }
                    }
                }
                EngineCommand::SwapCompiledGraph(new_graph) => {
                    if let Some(old_graph) = self.compiled_graph.replace(new_graph)
                        && let Some(tx) = &mut self.graph_return_tx
                    {
                        let _ = tx.push(old_graph);
                    }
                    self.graph_swap_fade = SmoothedParam::new(0.0);
                    self.graph_swap_fade.set_target(1.0, ramp);
                }
                EngineCommand::ClearCompiledGraph => {
                    if let Some(old_graph) = self.compiled_graph.take()
                        && let Some(tx) = &mut self.graph_return_tx
                    {
                        let _ = tx.push(old_graph);
                    }
                }
                EngineCommand::SwapTrackLists(mut lists) => {
                    if lists.seq > self.stale_track_list_seq {
                        self.swap_track_lists(&mut lists);
                    }
                    if let Some(tx) = &mut self.track_list_return_tx {
                        // Never full: the control thread limits the swaps on the way.
                        let _ = tx.push(lists);
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                EngineCommand::SilenceInput { id, seq } => {
                    if let Some(input) = self.inputs.iter_mut().find(|i| i.id == id) {
                        input.is_ending = true;
                        input.active_gain.set_target(0.0, ramp);
                    }
                    if seq.is_some() {
                        self.silence_seq = seq;
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                EngineCommand::SwapInputTopology => return true,
                #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
                EngineCommand::SwapStreamInputs(mut bindings) => {
                    bindings.swap_into(self);
                    if let Some(tx) = &mut self.stream_return_tx {
                        // Never full: the control thread limits the swaps on the way.
                        let _ = tx.push(bindings);
                    }
                }
                EngineCommand::SetGraphNodeEnabled {
                    node_index,
                    enabled,
                } => {
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_node_enabled(node_index, enabled);
                    }
                }
                EngineCommand::SetGraphNodeBypass { node_index, bypass } => {
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_node_bypass(node_index, bypass);
                    }
                }
                EngineCommand::SetGraphNodeGainPan {
                    node_index,
                    gain_db,
                    pan,
                } => {
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_node_gain_pan(node_index, gain_db, pan);
                    }
                }
                EngineCommand::SetGraphNodeDelayMs {
                    node_index,
                    delay_ms,
                } => {
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_node_delay_ms(node_index, delay_ms);
                    }
                }
                EngineCommand::SetGraphNodeParam {
                    node_index,
                    key,
                    value,
                } => {
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_node_param(node_index, key, value);
                    }
                }
                EngineCommand::SetNodeGroupEnabled {
                    group_index,
                    enabled,
                } => {
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_node_group_enabled(group_index, enabled);
                    }
                }
                EngineCommand::SetNodeGroupBypass {
                    group_index,
                    bypass,
                } => {
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_node_group_bypass(group_index, bypass);
                    }
                }
                EngineCommand::FoleyLoadClip { track_idx, clip } => {
                    let returned = match self.foley_slots.get_mut(track_idx) {
                        Some(slot) => slot.replace_clip_preserving_playback(slot.mode, clip),
                        None => Some(clip),
                    };
                    if let Some(old_clip) = returned
                        && let Some(tx) = &self.file_return_tx
                    {
                        let _ = tx.push(old_clip);
                    }
                }
                EngineCommand::FoleyLoopPlay { track_idx, playing } => {
                    if let Some(slot) = self.foley_slots.get_mut(track_idx) {
                        if !playing {
                            slot.stop();
                        } else if !slot.playing {
                            slot.trigger_one_shot();
                        }
                    }
                }
                EngineCommand::SetHowlingProtectionMode(mode) => {
                    self.howling_guard.set_mode(mode);
                }
                EngineCommand::ResetHowlingGuard => {
                    self.howling_guard.reset();
                }
                EngineCommand::StartRecording { tap } => {
                    self.recording_tap = tap;
                    self.recording_active = true;
                    if let Some(ref tx) = self.recording_tx {
                        tx.reset_counters();
                        tx.set_active(true);
                    }
                }
                EngineCommand::StopRecording => {
                    self.recording_active = false;
                    if let Some(ref tx) = self.recording_tx {
                        tx.set_active(false);
                    }
                }
                EngineCommand::ClearDuckingRules => {
                    self.ducking_rules.clear();
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.clear_ducking_rules();
                    }
                }
                EngineCommand::SetDuckingRule { index, rule } => {
                    if let Some(existing) = self.ducking_rules.get_mut(index) {
                        existing.update_live_from(&rule);
                    } else if index == self.ducking_rules.len()
                        && self.ducking_rules.len() < self.ducking_rules.capacity()
                    {
                        self.ducking_rules.push(rule);
                    }
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.update_ducking_rule(index, rule);
                    }
                }
                EngineCommand::SetDuckingRuleEnabled { index, enabled } => {
                    if let Some(rule) = self.ducking_rules.get_mut(index) {
                        rule.set_enabled(enabled);
                    }
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_ducking_rule_enabled(index, enabled);
                    }
                }
                EngineCommand::SetInputEq { id, eq } => {
                    if let Some((idx, inp)) =
                        self.inputs.iter_mut().enumerate().find(|(_, i)| i.id == id)
                    {
                        inp.eq.update_from_snapshot(&eq, self.sample_rate_hz);
                        if let Some(ref mut cg) = self.compiled_graph {
                            cg.set_input_eq(idx, &eq);
                        }
                    }
                }
                EngineCommand::SetBusEq { id, eq } => {
                    if let Some((idx, bus)) =
                        self.buses.iter_mut().enumerate().find(|(_, b)| b.id == id)
                    {
                        bus.eq.update_from_snapshot(&eq, self.sample_rate_hz);
                        if let Some(ref mut cg) = self.compiled_graph {
                            cg.set_output_eq(idx, &eq);
                        }
                    }
                }
                EngineCommand::SetMasterEq { eq } => {
                    for bus in &mut self.buses {
                        bus.master_eq.update_from_snapshot(&eq, self.sample_rate_hz);
                    }
                    if let Some(ref mut cg) = self.compiled_graph {
                        cg.set_master_eq(&eq);
                    }
                }
                EngineCommand::BgmLoadClip { track_idx, clip } => {
                    if let Some(old_clip) = self.bgm_deck.load_track_clip(track_idx, clip)
                        && let Some(tx) = &self.file_return_tx
                    {
                        let _ = tx.push(old_clip);
                    }
                }
                EngineCommand::BgmPlay {
                    track_idx,
                    mode,
                    fade_seconds,
                } => {
                    self.bgm_deck.play(track_idx, mode, fade_seconds);
                }
                EngineCommand::BgmStop { mode, fade_seconds } => {
                    self.bgm_deck.stop(mode, fade_seconds);
                }
                EngineCommand::BgmSwitch {
                    track_idx,
                    mode,
                    fade_seconds,
                } => {
                    self.bgm_deck.switch(track_idx, mode, fade_seconds);
                }
                EngineCommand::BgmSetFade { fade_seconds } => {
                    self.bgm_deck.set_default_fade_seconds(fade_seconds);
                }
                EngineCommand::SeLoadClip { clip_idx, clip } => {
                    if let Some(slot) = self.se_clips.get_mut(clip_idx)
                        && let Some(old_clip) = slot.replace(clip)
                        && let Some(tx) = &self.file_return_tx
                    {
                        let _ = tx.push(old_clip);
                    }
                }
                EngineCommand::SeClearClip { clip_idx } => {
                    if let Some(slot) = self.se_clips.get_mut(clip_idx)
                        && let Some(old_clip) = slot.take()
                        && let Some(tx) = &self.file_return_tx
                    {
                        let _ = tx.push(old_clip);
                    }
                }
                EngineCommand::SeEnqueue {
                    queue_idx,
                    clip_idx,
                } => {
                    if let Some(q) = self.se_queues.get_mut(queue_idx) {
                        if q.enqueue(clip_idx).is_err()
                            && let Some(tel) = self.se_queue_telemetry.get(queue_idx)
                        {
                            tel.rejected.fetch_add(1, Ordering::Relaxed);
                        }
                        if let Some(tel) = self.se_queue_telemetry.get(queue_idx) {
                            tel.active.store(q.active_count(), Ordering::Relaxed);
                            tel.queued.store(q.queued_count(), Ordering::Relaxed);
                        }
                    }
                }
                EngineCommand::SeClearQueue { queue_idx } => {
                    if let Some(q) = self.se_queues.get_mut(queue_idx) {
                        q.clear_queued();
                        if let Some(tel) = self.se_queue_telemetry.get(queue_idx) {
                            tel.queued.store(q.queued_count(), Ordering::Relaxed);
                        }
                    }
                }
                EngineCommand::LoadPreviewClip { clip, auto_play } => {
                    if let Some(old_clip) =
                        self.preview_slot
                            .load_clip(FilePlaybackMode::OneShot, clip, auto_play)
                        && let Some(tx) = &self.file_return_tx
                    {
                        let _ = tx.push(old_clip);
                    }
                    self.preview_cursor_frames
                        .store(self.preview_slot.cursor as u64, Ordering::Release);
                    self.preview_playing
                        .store(self.preview_slot.playing, Ordering::Release);
                    // Last, so a reader that sees the new count also sees the flag (root ADR 0230).
                    self.preview_load_seq.fetch_add(1, Ordering::Release);
                }
                EngineCommand::StopPreview => {
                    self.preview_slot.stop();
                    self.preview_cursor_frames.store(0, Ordering::Release);
                    self.preview_playing.store(false, Ordering::Release);
                }
            }
        }
        false
    }

    fn mix_preview_to_monitor(&mut self, monitor: &mut [StereoFrame], frames: usize) {
        if !self.preview_slot.playing {
            self.preview_playing.store(false, Ordering::Release);
            return;
        }
        let n = frames.min(monitor.len()).min(self.file_scratch.len());
        self.preview_slot.fill_block(&mut self.file_scratch[..n]);
        for (dst, src) in monitor[..n].iter_mut().zip(self.file_scratch[..n].iter()) {
            dst[0] += super::compiled_graph::sanitize_sample(src[0]);
            dst[1] += super::compiled_graph::sanitize_sample(src[1]);
        }
        self.preview_cursor_frames
            .store(self.preview_slot.cursor as u64, Ordering::Release);
        self.preview_playing
            .store(self.preview_slot.playing, Ordering::Release);
    }

    fn push_compiled_recording_tap(
        &mut self,
        outputs: &[&mut [StereoFrame]],
        monitor: &[StereoFrame],
        frames: usize,
    ) {
        if !self.recording_active {
            return;
        }
        let Some(ref mut tx) = self.recording_tx else {
            return;
        };
        match self.recording_tap {
            RecordingTap::MonitorOutput => {
                tx.push_frames(&monitor[..frames]);
            }
            RecordingTap::Input(target_id) => {
                if let Some(inp) = self.inputs.iter().find(|i| i.id == target_id) {
                    tx.push_frames(&inp.compiled_scratch[..frames]);
                }
            }
            RecordingTap::OutputBus(target_id) => {
                if let Some(bus_idx) = self.buses.iter().position(|b| b.id == target_id)
                    && let Some(out) = outputs.get(bus_idx)
                {
                    let len = frames.min(out.len());
                    tx.push_frames(&out[..len]);
                }
            }
        }
    }

    fn push_standard_recording_tap(
        &mut self,
        outputs: &[&mut [StereoFrame]],
        monitor: &[StereoFrame],
        frames: usize,
    ) {
        if !self.recording_active {
            return;
        }
        let Some(ref mut tx) = self.recording_tx else {
            return;
        };
        match self.recording_tap {
            RecordingTap::MonitorOutput => {
                tx.push_frames(&monitor[..frames]);
            }
            RecordingTap::Input(target_id) => {
                if self.inputs.iter().any(|i| i.id == target_id) {
                    tx.push_frames(&self.recording_scratch[..frames]);
                }
            }
            RecordingTap::OutputBus(target_id) => {
                if let Some(bus_idx) = self.buses.iter().position(|b| b.id == target_id) {
                    if let Some(out) = outputs.get(bus_idx)
                        && out.len() >= frames
                    {
                        tx.push_frames(&out[..frames]);
                    } else {
                        tx.push_frames(&self.buses[bus_idx].buffer[..frames]);
                    }
                }
            }
        }
    }
}

trait OutputBusExt {
    fn gain_db_or_zero(&self) -> f32;
}

impl OutputBusExt for crate::mixer::OutputBusConfig {
    fn gain_db_or_zero(&self) -> f32 {
        self.master_gain_db
    }
}

#[cfg(all(test, feature = "ipc", not(target_arch = "wasm32")))]
mod stream_input_tests {
    use super::*;
    use crate::config::{AudioGraphConfig, InputDevice, MixerSend, OutputDevice, SendTap};
    use crate::stream_shm::StreamRegion;
    use std::sync::atomic::Ordering;

    fn graph(muted: bool, compiled: bool) -> AudioGraph {
        let mut config = VoxidConfig::default();
        let mut input = InputDevice::new("stream", "Stream");
        input.mute = muted;
        config.inputs.push(input);
        config.outputs.push(OutputDevice::new("out", "Output"));
        config.sends.push(MixerSend {
            input_id: "stream".to_owned(),
            output_id: "out".to_owned(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
        if compiled {
            config.graph = Some(AudioGraphConfig::from_legacy_sends(&config));
        }
        let (_, commands) = super::super::queue::EngineCommandQueue::new(8);
        let (waveform, _) = crate::telemetry::WaveformRing::new(8);
        AudioGraph::from_config(&config.normalized(), commands, waveform).unwrap()
    }

    #[test]
    fn stream_binding_reads_while_input_is_muted() {
        let region = Arc::new(StreamRegion::create().unwrap());
        let stream = region.stream(0).unwrap();
        for frame in 0..128 {
            stream.store_frame(0, frame, [0.25, 0.25]);
        }
        stream.header.write_pos[0].store(128, Ordering::Release);
        stream.header.idle.store(false, Ordering::Release);
        let mut graph = graph(true, false);
        graph.set_stream_inputs(region.clone(), &[(0, 0)]).unwrap();
        let mut output = [[0.0; 2]; 128];
        let mut monitor = [[0.0; 2]; 128];
        graph.process_block(&[], &mut [&mut output], &mut monitor, 128);
        assert_eq!(stream.header.read_pos.load(Ordering::Acquire), 128);
        assert!(output.iter().all(|sample| *sample == [0.0, 0.0]));
    }

    #[test]
    fn stream_binding_feeds_the_graph_input() {
        for compiled in [false, true] {
            let region = Arc::new(StreamRegion::create().unwrap());
            let stream = region.stream(0).unwrap();
            for frame in 0..128 {
                stream.store_frame(0, frame, [0.25, 0.25]);
            }
            stream.header.write_pos[0].store(128, Ordering::Release);
            stream.header.idle.store(false, Ordering::Release);
            let mut graph = graph(false, compiled);
            graph.set_stream_inputs(region, &[(0, 0)]).unwrap();
            let mut output = [[0.0; 2]; 128];
            let mut monitor = [[0.0; 2]; 128];
            graph.process_block(&[], &mut [&mut output], &mut monitor, 128);
            assert!(
                output[127][0] > 0.0,
                "stream was not mixed into input, compiled={compiled}"
            );
        }
    }

    #[test]
    fn stream_binding_rejects_invalid_slot_without_changing_previous_binding() {
        let region = Arc::new(StreamRegion::create().unwrap());
        let mut graph = graph(false, false);
        graph.set_stream_inputs(region.clone(), &[(0, 0)]).unwrap();
        assert!(graph.set_stream_inputs(region, &[(1, 0)]).is_err());
        assert_eq!(graph.stream_inputs[0].as_ref().unwrap().stream_index, 0);
    }

    #[test]
    fn stream_binding_tracks_persistent_input_id_across_reorder_and_removal() {
        let mut config = VoxidConfig::default();
        config.inputs.push(InputDevice::new("first", "First"));
        config.inputs.push(InputDevice::new("second", "Second"));
        config.outputs.push(OutputDevice::new("out", "Output"));
        let (_, commands) = super::super::queue::EngineCommandQueue::new(8);
        let (waveform, _) = crate::telemetry::WaveformRing::new(8);
        let mut graph = AudioGraph::from_config(&config, commands, waveform).unwrap();
        let region = Arc::new(StreamRegion::create().unwrap());
        graph.set_stream_inputs(region, &[(0, 0)]).unwrap();

        config.inputs.swap(0, 1);
        graph.rebuild_from_config(&config).unwrap();
        // Normalization sorts input IDs, so swapping the raw array is stable.
        assert_eq!(graph.stream_inputs[0].as_ref().unwrap().stream_index, 0);

        // Inserting an earlier ID moves the bound input to the next graph slot.
        config.inputs.push(InputDevice::new("alpha", "Alpha"));
        graph.rebuild_from_config(&config).unwrap();
        assert!(graph.stream_inputs[0].is_none());
        assert_eq!(graph.stream_inputs[1].as_ref().unwrap().stream_index, 0);

        config.inputs.retain(|input| input.id != "first");
        graph.rebuild_from_config(&config).unwrap();
        assert!(graph.stream_inputs.iter().all(Option::is_none));
    }

    #[test]
    fn snapshot_only_graph_drops_binding_on_config_rebuild() {
        let mut config = VoxidConfig::default();
        config.inputs.push(InputDevice::new("first", "First"));
        config.outputs.push(OutputDevice::new("out", "Output"));
        let snapshot = super::super::runtime::config_to_snapshot(&config).unwrap();
        let (_, commands) = super::super::queue::EngineCommandQueue::new(8);
        let (waveform, _) = crate::telemetry::WaveformRing::new(8);
        let mut graph = AudioGraph::from_snapshot(
            &snapshot,
            config.audio.sample_rate,
            config.audio.buffer_frames as usize,
            commands,
            waveform,
        )
        .unwrap();
        graph
            .set_stream_inputs(Arc::new(StreamRegion::create().unwrap()), &[(0, 0)])
            .unwrap();
        graph.rebuild_from_config(&config).unwrap();
        assert!(graph.stream_region.is_none());
        assert!(graph.stream_inputs.is_empty());
    }
}
