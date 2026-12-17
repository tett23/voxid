//! Audio engine runtime, config-to-snapshot mapping, and validated hot reload.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use crate::config::{
    GroupKind, InputSoloMode, InputSourceKind, RecordingTarget, SendTap as ConfigSendTap,
    VoxidConfig,
};
use crate::file_source::{
    AudioFileDecoder, DEFAULT_FILE_RETURN_CAPACITY, FileClipReturnConsumer, FileClipReturnQueue,
    FilePlaybackMode,
};
use crate::mixer::{
    BusId, BusSendConfig, DcaGroupConfig, GroupId, InputChannelConfig, InputId, MixerSnapshot,
    OutputBusConfig, SendTap, SoloMode, StereoFrame,
};
use crate::profile_scope;
use crate::profiler::span::{
    SPAN_ENGINE_PROCESS_BLOCK, SPAN_GRAPH_PROCESS_BLOCK, pop_global_sample,
};
use crate::profiler::{
    ProfilerAggregator, ProfilerReport, reset_global_profiler, set_enabled as set_profiler_flag,
};
use crate::recording::{
    DEFAULT_RECORDING_RING_FRAMES, RecordingConsumer, RecordingRing, RecordingTap,
    RecordingTelemetry,
};
#[cfg(feature = "fs")]
use crate::recording::{RecordingSummary, RecordingWriter};
use crate::ui_state::{AudioEngineStatus, WaveformBucket, WaveformConsumer, WaveformRing};

use super::compiled_graph::{
    CompiledAudioGraph, DEFAULT_GRAPH_RETURN_CAPACITY, GraphReturnConsumer, GraphReturnQueue,
};
use super::graph::AudioGraph;
use super::howling_guard::HowlingGuardTelemetry;
use super::queue::{DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandProducer, EngineCommandQueue};
use super::{AudioGraphStats, EngineCommand, EngineError, RuntimeMode};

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
        .filter(|g| g.kind == GroupKind::Dca)
        .map(|g| DcaGroupConfig {
            id: group_ids[&g.id],
            name: g.name.clone(),
            collapsed: false,
            enabled: g.enabled,
            muted: g.mute,
            solo: g.solo,
            master_gain_db: g.gain_db,
        })
        .collect();

    let buses: Vec<OutputBusConfig> = norm
        .outputs
        .iter()
        .map(|o| OutputBusConfig {
            id: bus_ids[&o.id],
            name: o.name.clone(),
            master_gain_db: o.gain_db,
            muted: o.mute || !o.enabled,
            monitor: o.monitor,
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

/// Platform-independent audio engine runtime coordinating the control plane and [`AudioGraph`].
pub struct AudioEngineRuntime {
    mode: RuntimeMode,
    running: bool,
    config: VoxidConfig,
    input_id_map: BTreeMap<String, InputId>,
    bus_id_map: BTreeMap<String, BusId>,
    group_id_map: BTreeMap<String, GroupId>,
    graph_node_index_map: BTreeMap<String, usize>,
    cmd_tx: EngineCommandProducer,
    graph_return_rx: GraphReturnConsumer,
    file_return_rx: FileClipReturnConsumer,
    wf_rx: WaveformConsumer,
    graph: Option<AudioGraph>,
    howling_telemetry: Arc<HowlingGuardTelemetry>,
    recording_telemetry: Arc<RecordingTelemetry>,
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    recording_consumer: Option<RecordingConsumer>,
    #[cfg(feature = "fs")]
    recording_writer: Option<RecordingWriter>,
    recording_output_path: Option<String>,
    profiler_aggregator: ProfilerAggregator,
}

impl AudioEngineRuntime {
    /// Creates an in-process [`AudioEngineRuntime`] from a validated [`VoxidConfig`].
    pub fn new_in_process(config: VoxidConfig, mode: RuntimeMode) -> Result<Self, EngineError> {
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = config.normalized();
        let (cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
        let (return_tx, graph_return_rx) = GraphReturnQueue::new(DEFAULT_GRAPH_RETURN_CAPACITY);
        let (file_return_tx, file_return_rx) =
            FileClipReturnQueue::new(DEFAULT_FILE_RETURN_CAPACITY);
        let (wf_tx, wf_rx) = WaveformRing::new(4096);
        let (rec_tx, rec_rx, recording_telemetry) =
            RecordingRing::new(DEFAULT_RECORDING_RING_FRAMES);
        let mut graph = AudioGraph::from_config(&norm, cmd_rx, wf_tx)?;
        graph.set_graph_return_producer(return_tx);
        graph.set_file_return_producer(file_return_tx);
        graph.set_recording_producer(rec_tx);
        let howling_telemetry = graph.howling_telemetry();
        let (input_id_map, bus_id_map, group_id_map) = build_id_maps(&norm);
        let graph_node_index_map = build_graph_node_index_map(&norm);
        let profiler_aggregator = ProfilerAggregator::for_audio(
            norm.audio.sample_rate.max(1),
            norm.audio.buffer_frames.max(1) as usize,
        );

        Ok(Self {
            mode,
            running: true,
            config: norm,
            input_id_map,
            bus_id_map,
            group_id_map,
            graph_node_index_map,
            cmd_tx,
            graph_return_rx,
            file_return_rx,
            wf_rx,
            graph: Some(graph),
            howling_telemetry,
            recording_telemetry,
            recording_consumer: Some(rec_rx),
            #[cfg(feature = "fs")]
            recording_writer: None,
            recording_output_path: None,
            profiler_aggregator,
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

    /// Updates `config.audio.buffer_frames` after validating the configuration (ADR 0023).
    pub fn update_buffer_frames(&mut self, buffer_frames: u32) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.audio.buffer_frames = buffer_frames;
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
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
        let latency_metrics = crate::ui_state::DeviceLatencyMetrics {
            actual_buffer_frames: frames,
            ..Default::default()
        };
        #[cfg(feature = "fs")]
        let writer_active = self.recording_writer.is_some();
        #[cfg(not(feature = "fs"))]
        let writer_active = false;
        let recording_active = self.recording_telemetry.is_active() || writer_active;
        let recording_elapsed_ms = self
            .recording_telemetry
            .recorded_frames()
            .saturating_mul(1000)
            / u64::from(sr);
        AudioEngineStatus {
            running: self.running,
            sample_rate_hz: sr,
            block_size_frames: frames,
            estimated_latency_ms: latency_metrics.total_latency_ms(sr),
            latency_metrics,
            clock_mode: crate::ui_state::IoClockMode::default(),
            howling_mode: self.howling_telemetry.mode(),
            howling_tripped: self.howling_telemetry.tripped(),
            current_attenuation_db: self.howling_telemetry.current_attenuation_db(),
            recording_active,
            recording_elapsed_ms,
            recording_dropped_frames: self.recording_telemetry.dropped_frames(),
            recording_output_path: self.recording_output_path.clone(),
        }
    }

    /// Returns graph execution statistics.
    #[must_use]
    pub fn stats(&self) -> AudioGraphStats {
        self.graph
            .as_ref()
            .map_or_else(AudioGraphStats::default, AudioGraph::stats)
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

    /// Reclaims and drops any old [`CompiledAudioGraph`]s returned by the audio thread.
    pub fn drain_returned_graphs(&mut self) -> usize {
        self.graph_return_rx.drain_drop()
    }

    /// Reclaims and drops any old [`DecodedAudioClip`]s returned by the audio thread.
    pub fn drain_returned_clips(&mut self) -> usize {
        self.file_return_rx.drain_drop()
    }

    /// Decodes all configured `LoopAudio` and `OneShotAudio` inputs on the control thread
    /// and dispatches [`EngineCommand::LoadFileClip`] to the audio thread.
    ///
    /// Returns a list of `(input_id, error)` pairs for any sources that failed to load;
    /// failed sources degrade to silence without stopping the engine.
    pub fn load_file_sources(
        &mut self,
        decoder: &dyn AudioFileDecoder,
    ) -> Vec<(String, EngineError)> {
        let mut failures = Vec::new();
        let inputs = self.config.inputs.clone();
        for input in inputs {
            let mode = match input.source_kind {
                InputSourceKind::LoopAudio => FilePlaybackMode::Loop,
                InputSourceKind::OneShotAudio => FilePlaybackMode::OneShot,
                _ => continue,
            };
            let Some(ref file_cfg) = input.audio_file else {
                failures.push((
                    input.id.clone(),
                    EngineError::InvalidConfig("missing audio_file config".to_string()),
                ));
                continue;
            };
            let Some(input_id) = self.input_id(&input.id) else {
                continue;
            };
            match decoder.decode_stereo_48khz(Path::new(&file_cfg.path)) {
                Ok(clip) => {
                    if let Err(err) = self.send_command(EngineCommand::LoadFileClip {
                        id: input_id,
                        mode,
                        clip,
                        auto_play: file_cfg.auto_play,
                    }) {
                        failures.push((input.id, err));
                    }
                }
                Err(err) => {
                    failures.push((input.id, err));
                }
            }
        }
        failures
    }

    /// Enqueues a lock-free [`EngineCommand`] for the audio thread.
    pub fn send_command(&mut self, cmd: EngineCommand) -> Result<(), EngineError> {
        self.drain_returned_graphs();
        self.drain_returned_clips();
        self.cmd_tx.push(cmd)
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
        while let Some(sample) = pop_global_sample() {
            if sample.span_id == SPAN_GRAPH_PROCESS_BLOCK
                || sample.span_id == SPAN_ENGINE_PROCESS_BLOCK
            {
                self.profiler_aggregator
                    .record_block_duration(sample.duration_ns);
            }
            self.profiler_aggregator.record_sample(sample);
        }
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

    /// Drains all available [`WaveformBucket`]s from the SPSC telemetry ring.
    pub fn drain_waveform_buckets(&mut self, f: impl FnMut(WaveformBucket)) {
        self.wf_rx.drain_into(f);
    }

    /// Validates a new TOML configuration string and hot-reloads it if valid.
    ///
    /// On any parse or validation error, the previous valid state is preserved untouched.
    pub fn reload_config_str(&mut self, toml_str: &str) -> Result<(), EngineError> {
        let next = VoxidConfig::from_toml_str(toml_str)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.reload_config(next)
    }

    /// Validates `next` and applies it to the running graph without dropping previous state on error.
    pub fn reload_config(&mut self, next: VoxidConfig) -> Result<(), EngineError> {
        self.drain_returned_graphs();
        self.drain_returned_clips();
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let snapshot = config_to_snapshot(&next)?;
        let norm = next.normalized();
        let next_node_map = build_graph_node_index_map(&norm);
        if let Some(ref mut g) = self.graph {
            g.rebuild_from_config(&norm)?;
        } else {
            if norm.graph.is_some() {
                let compiled =
                    CompiledAudioGraph::compile(&norm, norm.audio.buffer_frames.max(1) as usize)?;
                self.cmd_tx
                    .push(EngineCommand::SwapCompiledGraph(compiled))?;
            } else {
                self.cmd_tx.push(EngineCommand::ClearCompiledGraph)?;
            }
            self.cmd_tx.push(EngineCommand::ApplySnapshot(snapshot))?;
            self.cmd_tx.push(EngineCommand::ClearDuckingRules)?;
            for (index, rule) in super::compile_ducking_rules(&norm).into_iter().enumerate() {
                self.cmd_tx
                    .push(EngineCommand::SetDuckingRule { index, rule })?;
            }
        }
        let (input_id_map, bus_id_map, group_id_map) = build_id_maps(&norm);
        self.input_id_map = input_id_map;
        self.bus_id_map = bus_id_map;
        self.group_id_map = group_id_map;
        self.graph_node_index_map = next_node_map;
        self.config = norm;
        Ok(())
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
        if let Some(dev) = self.config.inputs.iter_mut().find(|d| d.id == id) {
            dev.eq = norm_eq.clone();
        }
        let snap = super::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.send_command(EngineCommand::SetInputEq {
            id: input_id,
            eq: snap,
        })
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
        if let Some(dev) = self.config.outputs.iter_mut().find(|d| d.id == id) {
            dev.eq = norm_eq.clone();
        }
        let snap = super::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.send_command(EngineCommand::SetBusEq {
            id: bus_id,
            eq: snap,
        })
    }

    /// Updates the master parametric EQ and pushes a zero-alloc update command (ADR 0040).
    pub fn set_master_eq(
        &mut self,
        eq: crate::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        self.config.master_eq = norm_eq.clone();
        let snap = super::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.send_command(EngineCommand::SetMasterEq { eq: snap })
    }

    /// Resolves a [`RecordingTarget`] to an audio-thread [`RecordingTap`].
    pub fn resolve_recording_tap(
        &self,
        target: &RecordingTarget,
    ) -> Result<RecordingTap, EngineError> {
        match target {
            RecordingTarget::MonitorOutput => Ok(RecordingTap::MonitorOutput),
            RecordingTarget::Input { id } => {
                self.input_id(id).map(RecordingTap::Input).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("unknown recording input `{id}`"))
                })
            }
            RecordingTarget::OutputBus { id } => {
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
        let target = target_override.unwrap_or_else(|| self.config.recording.target.clone());
        let tap = self.resolve_recording_tap(&target)?;
        let output_dir = crate::fs::resolve_recording_dir(
            config_path,
            self.config.recording.output_dir.as_deref(),
        );
        let consumer = self.recording_consumer.take().ok_or_else(|| {
            EngineError::InvalidConfig("recording consumer is unavailable".to_string())
        })?;
        let writer = RecordingWriter::start(consumer, &output_dir)?;
        let path_str = writer.path().display().to_string();
        if let Err(err) = self.send_command(EngineCommand::StartRecording { tap }) {
            if let Ok((restored, _)) = writer.stop() {
                self.recording_consumer = Some(restored);
            }
            return Err(err);
        }
        self.recording_writer = Some(writer);
        self.recording_output_path = Some(path_str.clone());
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
        let writer = self
            .recording_writer
            .take()
            .ok_or_else(|| EngineError::InvalidConfig("no active recording".to_string()))?;
        let _ = self.send_command(EngineCommand::StopRecording);
        let (consumer, summary) = writer.stop()?;
        self.recording_consumer = Some(consumer);
        self.recording_output_path = Some(summary.path.display().to_string());
        Ok(summary)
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
    let Ok(sorted) = graph.validate_and_sort(&config.inputs, &config.outputs) else {
        return BTreeMap::new();
    };
    sorted
        .into_iter()
        .enumerate()
        .map(|(idx, id)| (id, idx))
        .collect()
}
