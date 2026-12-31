//! Exchange of the inputs of a running graph, in which the other inputs keep their state
//! (root ADR 0279).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::AudioGraph;
use crate::config::VoxidConfig;
use crate::engine::compiled_graph::{
    CompiledDuckingRule, GraphReturnConsumer, GraphReturnProducer, GraphReturnQueue,
};
use crate::engine::reconciler::InputTopologyPlan;
use crate::engine::{EngineCommandQueue, EngineError};
use crate::io::IoInputs;
use crate::mixer::InputId;
use crate::recording::RecordingTap;

/// Old number for each new number of what a swap may move. `None` for what is new.
#[derive(Debug, Clone)]
pub(in crate::engine) struct SwapMap {
    pub(in crate::engine) inputs: Vec<Option<usize>>,
    pub(in crate::engine) nodes: Vec<Option<usize>>,
    pub(in crate::engine) node_groups: Vec<Option<usize>>,
    pub(in crate::engine) ducking_rules: Vec<Option<usize>>,
    /// The inputs, and the outputs after them.
    meter_channels: Vec<Option<usize>>,
    /// New number for each old number of an input.
    recording: Vec<Option<usize>>,
}

/// New state on the way to the audio thread, and the old state on the way back. The control thread
/// makes it and drops it.
pub struct InputTopologyState {
    next: AudioGraph,
    map: SwapMap,
    io: IoInputs,
}

impl InputTopologyState {
    /// `audible` is the configuration in the middle of `plan`, with the stops that only commands
    /// brought laid over it.
    pub(in crate::engine) fn new(
        plan: &InputTopologyPlan,
        audible: &VoxidConfig,
        io: IoInputs,
    ) -> Result<Self, EngineError> {
        let (_, cmd_rx) = EngineCommandQueue::new(1);
        let (waveform_tx, _) = crate::telemetry::WaveformRing::new(1);
        let mut next = AudioGraph::from_config(audible, cmd_rx, waveform_tx)?;
        #[cfg(feature = "ipc")]
        next.stream_inputs
            .resize_with(crate::config::MAX_MIXER_INPUTS, || None);
        next.touch_memory();
        let old_inputs = plan.recording.len();
        let outputs = 0..audible.outputs.len();
        Ok(Self {
            map: SwapMap {
                inputs: plan.inputs.clone(),
                nodes: plan.nodes.clone(),
                node_groups: plan.node_groups.clone(),
                ducking_rules: plan.ducking_rules.clone(),
                meter_channels: plan
                    .inputs
                    .iter()
                    .copied()
                    .chain(outputs.map(|output| Some(old_inputs + output)))
                    .collect(),
                recording: plan.recording.clone(),
            },
            next,
            io,
        })
    }
}

/// Audio-thread ends of the queues that carry the state there and back.
pub(in crate::engine) struct InputTopologyRx {
    next: GraphReturnConsumer<Box<InputTopologyState>>,
    done: GraphReturnProducer<Box<InputTopologyState>>,
    silenced: Arc<AtomicU64>,
}

/// Control-thread ends of the queues of [`InputTopologyRx`]. At most one state is on its way.
pub(in crate::engine) struct InputTopologyTx {
    next: GraphReturnProducer<Box<InputTopologyState>>,
    done: GraphReturnConsumer<Box<InputTopologyState>>,
    silenced: Arc<AtomicU64>,
    /// Serial number of the last change.
    seq: u64,
    in_flight: usize,
}

impl InputTopologyTx {
    pub(in crate::engine) fn new() -> (Self, InputTopologyRx) {
        let (next_tx, next_rx) = GraphReturnQueue::new(1);
        let (done_tx, done_rx) = GraphReturnQueue::new(1);
        let silenced = Arc::new(AtomicU64::new(0));
        let rx = InputTopologyRx {
            next: next_rx,
            done: done_tx,
            silenced: Arc::clone(&silenced),
        };
        let tx = Self {
            next: next_tx,
            done: done_rx,
            silenced,
            seq: 0,
            in_flight: 0,
        };
        (tx, rx)
    }

    pub(in crate::engine) const fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Whether all inputs that the last change ends are silent.
    pub(in crate::engine) fn is_silent(&self) -> bool {
        self.silenced.load(Ordering::Acquire) == self.seq
    }

    /// Hands `state` over. The command that makes the audio thread take it comes after this.
    pub(in crate::engine) fn send(
        &mut self,
        state: Box<InputTopologyState>,
    ) -> Result<(), EngineError> {
        if self.in_flight > 0 || self.next.push(state).is_err() {
            return Err(EngineError::CommandQueueFull);
        }
        self.in_flight += 1;
        Ok(())
    }

    /// The old state, once the audio thread has made the swap.
    pub(in crate::engine) fn receive(&mut self) -> Option<Box<InputTopologyState>> {
        let state = self.done.pop()?;
        self.in_flight -= 1;
        Some(state)
    }

    /// Drops what came back, and forgets what was thrown away with the graph at hand.
    pub(in crate::engine) fn clear(&mut self) {
        self.done.drain_drop();
        self.in_flight = 0;
    }
}

impl AudioGraph {
    pub(in crate::engine) fn set_input_topology_rx(&mut self, rx: InputTopologyRx) {
        self.input_topology_rx = Some(rx);
    }

    /// Runs the queued commands. A swap of the inputs calls `swap_io` for the inputs of the caller.
    pub(crate) fn begin_block(&mut self, mut swap_io: impl FnMut(&mut IoInputs)) {
        while self.run_commands_to_input_swap() {
            let rx = self.input_topology_rx.as_mut();
            let Some(mut state) = rx.and_then(|rx| rx.next.pop()) else {
                continue;
            };
            self.swap_inputs(&mut state.next, &state.map);
            swap_io(&mut state.io);
            if let Some(rx) = &mut self.input_topology_rx {
                // Never full: only one state is on its way.
                let _ = rx.done.push(state);
            }
        }
    }

    /// Runs the queued commands of a stopped graph in their order, so that none of them meets the
    /// numbers of the next configuration, and drops the swaps of inputs (root ADR 0279). Must not be
    /// called on the audio thread.
    pub(in crate::engine) fn finish_commands(&mut self) {
        while self.run_commands_to_input_swap() {}
        if let Some(rx) = &mut self.input_topology_rx {
            rx.next.drain_drop();
        }
    }

    /// Exchanges what depends on the inputs. Neither allocates nor frees: the old state stays in
    /// `next`.
    fn swap_inputs(&mut self, next: &mut Self, map: &SwapMap) {
        use std::mem::swap;

        for (new, old) in map.inputs.iter().enumerate() {
            let Some(old) = *old else { continue };
            let (Some(input), Some(kept)) = (next.inputs.get_mut(new), self.inputs.get_mut(old))
            else {
                continue;
            };
            swap(input, kept);
            // The number and the place of the group belong to the new list.
            swap(&mut input.id, &mut kept.id);
            swap(&mut input.group_idx, &mut kept.group_idx);
            #[cfg(feature = "ipc")]
            if let (Some(stream), Some(kept)) = (
                next.stream_inputs.get_mut(new),
                self.stream_inputs.get_mut(old),
            ) {
                swap(stream, kept);
            }
        }
        swap(&mut self.inputs, &mut next.inputs);
        swap(&mut self.config_input_ids, &mut next.config_input_ids);
        #[cfg(feature = "ipc")]
        swap(&mut self.stream_inputs, &mut next.stream_inputs);
        self.bgm_deck_input_index = next.bgm_deck_input_index;
        self.foley_input_index = next.foley_input_index;
        swap(
            &mut self.se_queue_input_indices,
            &mut next.se_queue_input_indices,
        );
        swap(&mut self.input_duck_gains, &mut next.input_duck_gains);
        take_over_ducking(
            &mut next.ducking_rules,
            &self.ducking_rules,
            &map.ducking_rules,
        );
        swap(&mut self.ducking_rules, &mut next.ducking_rules);
        if let (Some(graph), Some(kept)) = (&mut next.compiled_graph, &mut self.compiled_graph) {
            graph.take_over(kept, map);
        }
        swap(&mut self.compiled_graph, &mut next.compiled_graph);
        self.metering_tap.move_channels(&map.meter_channels);
        if let RecordingTap::Input(InputId(old)) = self.recording_tap {
            match map.recording.get(old as usize).copied().flatten() {
                Some(new) => self.recording_tap = RecordingTap::Input(InputId(new as u32)),
                // The input is gone. The recording ends with what it has.
                None => self.recording_active = false,
            }
        }
    }

    /// Tells the control thread when every input that it silences is silent.
    pub(super) fn report_silence(&mut self) {
        let Some(seq) = self.silence_seq else { return };
        let is_silent = self.inputs.iter().all(|input| {
            !input.is_ending || (input.active_gain.is_settled() && input.active_gain.current <= 0.0)
        });
        if is_silent {
            self.silence_seq = None;
            if let Some(rx) = &self.input_topology_rx {
                rx.silenced.store(seq, Ordering::Release);
            }
        }
    }

    /// Writes to the memory of the inputs, so that the audio thread does not wait for its pages.
    fn touch_memory(&mut self) {
        for input in &mut self.inputs {
            touch(&mut input.delay_ring);
            touch(&mut input.compiled_scratch);
        }
        for gains in &mut self.input_duck_gains {
            touch(gains);
        }
        if let Some(graph) = &mut self.compiled_graph {
            graph.touch_memory();
        }
    }
}

/// Writes `buffer` back to itself. Memory that was only reserved gets its pages here.
pub(crate) fn touch<T: Copy>(buffer: &mut [T]) {
    for value in buffer {
        *value = std::hint::black_box(*value);
    }
}

/// Moves the state of the kept rules to their new numbers. What a rule listens to and turns down
/// belongs to the new list.
pub(in crate::engine) fn take_over_ducking(
    next: &mut [CompiledDuckingRule],
    kept: &[CompiledDuckingRule],
    from: &[Option<usize>],
) {
    for (rule, old) in next.iter_mut().zip(from) {
        if let Some(old) = old.and_then(|old| kept.get(old)) {
            *rule = CompiledDuckingRule {
                trigger_input_index: rule.trigger_input_index,
                target_kind: rule.target_kind,
                ..*old
            };
        }
    }
}
