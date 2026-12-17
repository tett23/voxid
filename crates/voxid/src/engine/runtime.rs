//! Audio engine runtime, config-to-snapshot mapping, and validated hot reload.

use std::collections::BTreeMap;

use crate::config::{GroupKind, InputSoloMode, SendTap as ConfigSendTap, VoxidConfig};
use crate::mixer::{
    BusId, BusSendConfig, DcaGroupConfig, GroupId, InputChannelConfig, InputId, MixerSnapshot,
    OutputBusConfig, SendTap, SoloMode, StereoFrame,
};
use crate::ui_state::{AudioEngineStatus, WaveformBucket, WaveformConsumer, WaveformRing};

use super::compiled_graph::{
    CompiledAudioGraph, DEFAULT_GRAPH_RETURN_CAPACITY, GraphReturnConsumer, GraphReturnQueue,
};
use super::graph::AudioGraph;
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
    wf_rx: WaveformConsumer,
    graph: AudioGraph,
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
        let (wf_tx, wf_rx) = WaveformRing::new(4096);
        let mut graph = AudioGraph::from_config(&norm, cmd_rx, wf_tx)?;
        graph.set_graph_return_producer(return_tx);
        let (input_id_map, bus_id_map, group_id_map) = build_id_maps(&norm);
        let graph_node_index_map = build_graph_node_index_map(&norm);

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
            wf_rx,
            graph,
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

    /// Returns the current [`AudioEngineStatus`].
    #[must_use]
    pub fn status(&self) -> AudioEngineStatus {
        let sr = self.config.audio.sample_rate.max(1);
        let frames = self.config.audio.buffer_frames;
        AudioEngineStatus {
            running: self.running,
            sample_rate_hz: sr,
            block_size_frames: frames,
            estimated_latency_ms: (frames as f32) * 1000.0 / (sr as f32),
        }
    }

    /// Returns graph execution statistics.
    #[must_use]
    pub const fn stats(&self) -> AudioGraphStats {
        self.graph.stats()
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

    /// Enqueues a lock-free [`EngineCommand`] for the audio thread.
    pub fn send_command(&mut self, cmd: EngineCommand) -> Result<(), EngineError> {
        self.drain_returned_graphs();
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
        self.graph.process_block(inputs, outputs, monitor, frames)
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
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let snapshot = config_to_snapshot(&next)?;
        let norm = next.normalized();
        let next_node_map = build_graph_node_index_map(&norm);
        if norm.graph.is_some() {
            let compiled =
                CompiledAudioGraph::compile(&norm, norm.audio.buffer_frames.max(1) as usize)?;
            self.cmd_tx
                .push(EngineCommand::SwapCompiledGraph(compiled))?;
        } else {
            self.cmd_tx.push(EngineCommand::ClearCompiledGraph)?;
        }
        self.cmd_tx.push(EngineCommand::ApplySnapshot(snapshot))?;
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
