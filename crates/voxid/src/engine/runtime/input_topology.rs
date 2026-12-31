//! Swap of the inputs while the other streams run, as the control thread does it (root ADR 0279).
//! The order of the steps is the one that root ADR 0286 checks.

use std::time::{Duration, Instant};

use super::{
    AudioEngineRuntime, apply_plan, build_graph_node_group_index_map, build_graph_node_index_map,
    build_id_maps,
};
use crate::config::VoxidConfig;
use crate::engine::graph::input_swap::InputTopologyState;
use crate::engine::{EngineCommand, EngineError, InputTopologyPlan};
use crate::io::ReconfigurableIo;
use crate::mixer::InputId;

/// How long the audio thread may take to end the inputs and to make the swap.
const SWAP_LIMIT: Duration = Duration::from_secs(1);
/// The same while the master output has lost its device, as AUHAL may stop the callbacks until it
/// has moved to another one.
const SWAP_LIMIT_WITHOUT_MASTER: Duration = Duration::from_secs(3);
/// A stream that has lost its device stays open for as long, so as not to disturb AUHAL.
const LOST_STREAM_STAYS_OPEN: Duration = Duration::from_secs(1);

/// Numbers of the inputs that `plan` ends, before the swap.
fn ending_inputs(plan: &InputTopologyPlan) -> impl Iterator<Item = usize> {
    (0..plan.recording.len()).filter(|old| !plan.inputs.contains(&Some(*old)))
}

/// Commands that the swap itself takes, without those of the rest.
pub(super) fn swap_command_count(plan: &InputTopologyPlan) -> usize {
    ending_inputs(plan).count() + 1
}

/// Applies `plan`, which leads to `norm`. Returns `false` when the audio thread does not answer in
/// time; the caller then has to stop it and open all devices again. The command queue must have room
/// for [`swap_command_count`] commands and for the rest.
pub(super) fn apply_topology(
    runtime: &mut AudioEngineRuntime,
    plan: &InputTopologyPlan,
    norm: &VoxidConfig,
    io: &mut dyn ReconfigurableIo,
) -> Result<bool, EngineError> {
    // Two steps, but one change.
    let revision = runtime.config_revision.wrapping_add(1);
    if !swap_inputs(runtime, plan, io)? {
        return Ok(false);
    }
    // Before the devices, whose opening may take long, so that an OFF does not wait for it.
    let rest = apply_plan(runtime, &plan.rest, norm.clone(), Some(&mut *io));
    open_new_inputs(plan, norm, io);
    runtime.config_revision = revision;
    rest.map(|()| true)
}

/// Swaps the inputs, which leads to the configuration in the middle of `plan`. Returns `false` when
/// the audio thread does not answer in time.
fn swap_inputs(
    runtime: &mut AudioEngineRuntime,
    plan: &InputTopologyPlan,
    io: &mut dyn ReconfigurableIo,
) -> Result<bool, EngineError> {
    let intermediate = &plan.intermediate;
    let mut stops = runtime.command_only_stops.clone();
    stops.retain_for(intermediate);
    let audible = stops.laid_over(intermediate);
    let (inputs, handles) = io.new_inputs(&audible, &plan.inputs);
    let state = Box::new(InputTopologyState::new(plan, &audible, inputs)?);

    let mut limit = SwapLimit::new(io);
    let ending: Vec<usize> = ending_inputs(plan).collect();
    if let Some(last) = ending.last() {
        let seq = runtime.input_topology.next_seq();
        for old in &ending {
            runtime.cmd_tx.push_other(EngineCommand::SilenceInput {
                id: InputId(*old as u32),
                seq: (old == last).then_some(seq),
            })?;
        }
        if !limit.wait_until(io, || runtime.input_topology.is_silent().then_some(())) {
            return Ok(false);
        }
    }

    runtime.input_topology.send(state)?;
    runtime
        .cmd_tx
        .push_other(EngineCommand::SwapInputTopology)?;
    let mut old_state = None;
    if !limit.wait_until(io, || {
        old_state = runtime.input_topology.receive();
        old_state.as_ref().map(|_| ())
    }) {
        return Ok(false);
    }
    // No other command was queued since the swap, so these numbers are in time.
    runtime.take_numbers_of(intermediate);
    runtime.command_only_stops = stops;
    runtime.config.clone_from(intermediate);

    io.adopt_inputs(intermediate, &plan.inputs, handles);
    if io.has_lost_ending_input() {
        let seen_at = io.now();
        while io.now().saturating_duration_since(seen_at) < LOST_STREAM_STAYS_OPEN {
            io.wait_a_moment();
        }
    }
    io.close_ending_inputs();
    drop(old_state);
    Ok(true)
}

/// Opens the new inputs that are ON. One that does not open is in the faulted devices of `io`.
fn open_new_inputs(plan: &InputTopologyPlan, desired: &VoxidConfig, io: &mut dyn ReconfigurableIo) {
    for (index, (old, input)) in plan.inputs.iter().zip(&desired.inputs).enumerate() {
        if old.is_none() && input.enabled {
            io.switch_devices(&[(index, true)], &[]);
        }
    }
}

/// One limit for all that a swap waits for.
struct SwapLimit {
    start: Instant,
    has_lost_master: bool,
}

impl SwapLimit {
    fn new(io: &dyn ReconfigurableIo) -> Self {
        Self {
            start: io.now(),
            has_lost_master: false,
        }
    }

    /// Returns whether `done` came in time.
    fn wait_until(
        &mut self,
        io: &mut dyn ReconfigurableIo,
        mut done: impl FnMut() -> Option<()>,
    ) -> bool {
        loop {
            if done().is_some() {
                return true;
            }
            self.has_lost_master |= io.has_lost_master();
            let limit = if self.has_lost_master {
                SWAP_LIMIT_WITHOUT_MASTER
            } else {
                SWAP_LIMIT
            };
            if io.now().saturating_duration_since(self.start) >= limit {
                return false;
            }
            io.wait_a_moment();
        }
    }
}

impl AudioEngineRuntime {
    /// Lets later commands use the numbers of `config`.
    fn take_numbers_of(&mut self, config: &VoxidConfig) {
        (self.input_id_map, self.bus_id_map, self.group_id_map) = build_id_maps(config);
        self.graph_node_index_map = build_graph_node_index_map(config);
        self.graph_node_group_index_map = build_graph_node_group_index_map(config);
        self.cmd_tx.renumber();
    }

    /// Leaves no command for the graph at hand, whose numbers are about to change, and drops a swap
    /// that nobody waits for any more. A graph that did not come back may still make that swap.
    pub(super) fn finish_commands_of_stopped_graph(&mut self) {
        if let Some(graph) = &mut self.graph {
            graph.finish_commands();
            self.input_topology.clear();
        }
        self.drain_returned_graphs();
        self.drain_returned_clips();
    }
}

#[cfg(test)]
#[path = "../../../tests/common/fake_io.rs"]
mod fake_io;

#[cfg(test)]
mod tests {
    use super::fake_io::{FakeIo, add_input, config_with, input_mut, mic};
    use super::*;
    use crate::engine::{EngineReconciler, ReconcilePlan, RuntimeMode};
    use crate::io::IoInputs;

    /// No configuration that passes the checks makes the rest fail, so the test hands in one that
    /// does not.
    #[test]
    fn adr0279_i7_failure_of_the_rest_leaves_what_was_applied() {
        let mut runtime = AudioEngineRuntime::new_in_process(
            config_with(vec![mic("in-1", "mic 1")]),
            RuntimeMode::HeadlessDaemon,
        )
        .unwrap();
        let mut io = FakeIo::started(&mut runtime);
        let mut next = runtime.config().clone();
        add_input(&mut next, mic("in-10", "mic 10"));
        let plan = EngineReconciler::diff(runtime.config(), &next).unwrap();
        let ReconcilePlan::InputTopology(mut plan) = plan else {
            panic!("{plan:?}");
        };
        plan.rest = ReconcilePlan::Structural {
            requires_stream_rebuild: false,
            output_driver_toggles: Vec::new(),
            input_driver_toggles: Vec::new(),
        };
        let mut invalid = next.clone().normalized();
        input_mut(&mut invalid, "in-1").gain_db = f32::NAN;
        let revision = runtime.config_revision();
        apply_topology(&mut runtime, &plan, &invalid, &mut io).unwrap_err();
        assert_eq!(io.log, ["open in-10"]);
        assert_eq!(*runtime.config(), next.normalized());
        assert_eq!(runtime.config_revision(), revision + 1);
    }

    /// The variants `v19` and `v20` of the model of root ADR 0286.
    #[test]
    fn adr0279_i2_only_the_whole_change_counts_as_silent() {
        let config = config_with(vec![mic("in-1", "mic 1"), mic("in-2", "mic 2")]);
        let mut runtime =
            AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();
        let mut io = FakeIo::started(&mut runtime);
        io.run_blocks(20);
        let seq = runtime.input_topology.next_seq();
        let silence = |runtime: &mut AudioEngineRuntime, id, seq| {
            let command = EngineCommand::SilenceInput {
                id: InputId(id),
                seq,
            };
            runtime.cmd_tx.push_other(command).unwrap();
        };
        // The first is silent before the audio thread sees the second.
        silence(&mut runtime, 0, None);
        io.run_blocks(20);
        assert!(!runtime.input_topology.is_silent());
        silence(&mut runtime, 1, Some(seq));
        io.run_blocks(1);
        assert!(!runtime.input_topology.is_silent());
        io.run_blocks(20);
        assert!(runtime.input_topology.is_silent());
        // The answer to that change is none to the next one.
        runtime.input_topology.next_seq();
        assert!(!runtime.input_topology.is_silent());
    }

    #[test]
    fn adr0279_i3_only_one_swap_is_on_its_way() {
        let config = config_with(vec![mic("in-1", "mic 1")]);
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                .unwrap();
        let mut io = FakeIo::started(&mut runtime);
        let mut next = config.clone();
        add_input(&mut next, mic("in-10", "mic 10"));
        let plan = EngineReconciler::diff(&config, &next).unwrap();
        let ReconcilePlan::InputTopology(plan) = plan else {
            panic!("{plan:?}");
        };
        let state = || {
            let (inputs, _) = IoInputs::new(&plan.intermediate, &plan.inputs, 128, 128);
            Box::new(InputTopologyState::new(&plan, &plan.intermediate, inputs).unwrap())
        };
        runtime.input_topology.send(state()).unwrap();
        let refused = Err(EngineError::CommandQueueFull);
        assert_eq!(runtime.input_topology.send(state()), refused);
        // After a stop that failed, the graph still makes the swap.
        runtime.finish_commands_of_stopped_graph();
        let swap = EngineCommand::SwapInputTopology;
        runtime.cmd_tx.push_other(swap).unwrap();
        io.run_blocks(1);
        assert_eq!(runtime.input_topology.send(state()), refused);
        assert!(runtime.input_topology.receive().is_some());
        runtime.input_topology.send(state()).unwrap();
    }
}
