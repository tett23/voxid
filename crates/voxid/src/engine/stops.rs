//! Commands that stop sound, and the room that the command queue keeps for them, so that an OFF or
//! a mute is never refused, however long nobody empties the queue (root ADR 0287).

use std::collections::BTreeSet;

use super::queue::{DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandConsumer, EngineCommandProducer};
use super::{EngineCommand, EngineCommandQueue, EngineError, EngineReconciler};
use crate::config::{BgmTransitionMode, VoxidConfig};

/// Places in the command queue that only stops may take.
pub const STOP_COMMAND_RESERVE: usize = 512;

/// What a stop stops. A second stop of the same target changes nothing until a command that undoes
/// the first one is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StopTarget {
    InputOff(u32),
    InputMute(u32),
    OutputMute(u32),
    GroupOff(u32),
    GroupMute(u32),
    /// Graph node of an input or an output, which goes OFF together with the device.
    EndpointNode(usize),
    /// An instant stop still says something new after one that fades.
    Bgm {
        instant: bool,
    },
    FoleyTrack(usize),
    /// Sounds that wait in a queue of sound effects. The one that plays goes on.
    SeQueue(usize),
    Preview,
}

impl StopTarget {
    /// Returns the target of `cmd`, or `None` when it is no stop. `is_endpoint` tells whether a
    /// graph node belongs to an input or an output.
    pub(super) fn of(cmd: &EngineCommand, is_endpoint: impl FnOnce(usize) -> bool) -> Option<Self> {
        match *cmd {
            EngineCommand::SetInputEnabled { id, enabled: false } => Some(Self::InputOff(id.0)),
            EngineCommand::SetInputMute { id, muted: true } => Some(Self::InputMute(id.0)),
            EngineCommand::SetBusMute { id, muted: true } => Some(Self::OutputMute(id.0)),
            EngineCommand::SetGroupEnabled { id, enabled: false } => Some(Self::GroupOff(id.0)),
            EngineCommand::SetGroupMute { id, muted: true } => Some(Self::GroupMute(id.0)),
            EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled: false,
            } => is_endpoint(node_index).then_some(Self::EndpointNode(node_index)),
            EngineCommand::BgmStop { mode, .. } => Some(Self::Bgm {
                instant: mode == BgmTransitionMode::Instant,
            }),
            EngineCommand::FoleyLoopPlay {
                track_idx,
                playing: false,
            } => Some(Self::FoleyTrack(track_idx)),
            EngineCommand::SeClearQueue { queue_idx } => Some(Self::SeQueue(queue_idx)),
            EngineCommand::StopPreview => Some(Self::Preview),
            _ => None,
        }
    }
}

/// Control-thread end of the command queue, which refuses other commands before the places of the
/// stops are taken.
pub(super) struct CommandSender {
    tx: EngineCommandProducer,
    /// Stops queued since only the reserve is left. No command that undoes them was accepted.
    stops_in_reserve: BTreeSet<StopTarget>,
}

impl CommandSender {
    /// Makes the queue between the control thread and the audio thread.
    pub(super) fn with_queue() -> (Self, EngineCommandConsumer) {
        let (tx, rx) =
            EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY + STOP_COMMAND_RESERVE);
        let sender = Self {
            tx,
            stops_in_reserve: BTreeSet::new(),
        };
        (sender, rx)
    }

    /// Whether the audio graph is gone together with its end of the queue, as after a panic of the
    /// thread that opens the devices. Commands are then dropped, and there is always room: only the
    /// configuration counts for the next graph (root ADR 0287).
    pub(super) fn has_lost_graph(&self) -> bool {
        self.tx.is_abandoned()
    }

    /// Whether `count` commands fit without the places of the stops.
    pub(super) fn has_room_for(&self, count: usize) -> bool {
        self.has_lost_graph() || self.tx.free() >= count + STOP_COMMAND_RESERVE
    }

    pub(super) fn free(&self) -> usize {
        self.tx.free()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.has_lost_graph() || self.tx.is_empty()
    }

    /// Queues `cmd`, and returns whether it did. A stop that is on its way already is not queued
    /// twice into the reserve, so the stops of all targets fit in there.
    pub(super) fn push(
        &mut self,
        cmd: EngineCommand,
        stop: Option<StopTarget>,
    ) -> Result<bool, EngineError> {
        if self.has_lost_graph() {
            return Ok(false);
        }
        if self.has_room_for(1) {
            self.stops_in_reserve.clear();
        } else {
            let target = stop.ok_or(EngineError::CommandQueueFull)?;
            if self.stops_in_reserve.contains(&target) {
                return Ok(false);
            }
            self.tx.push(cmd)?;
            self.stops_in_reserve.insert(target);
            return Ok(true);
        }
        self.tx.push(cmd).map(|()| true)
    }

    /// Queues a command that is no stop.
    pub(super) fn push_other(&mut self, cmd: EngineCommand) -> Result<(), EngineError> {
        self.push(cmd, None).map(|_| ())
    }

    /// The numbers of the targets change, so the stops queued so far say nothing about new ones.
    pub(super) fn renumber(&mut self) {
        self.stops_in_reserve.clear();
    }
}

/// Returns `running` with every OFF and mute that `desired` adds. An input or output that `desired`
/// does not have is OFF.
pub fn with_stops_of(
    running: &VoxidConfig,
    desired: &VoxidConfig,
) -> Result<VoxidConfig, EngineError> {
    // The OFF of a device may be only in its graph node, and has to reach that node as well.
    let desired = EngineReconciler::sync_endpoints(running, desired)?;
    let mut stopped = running.normalized();
    for input in &mut stopped.inputs {
        let wanted = desired.inputs.iter().find(|d| d.id == input.id);
        input.enabled &= wanted.is_some_and(|d| d.enabled);
        input.mute |= wanted.is_some_and(|d| d.mute);
    }
    for output in &mut stopped.outputs {
        let wanted = desired.outputs.iter().find(|d| d.id == output.id);
        output.enabled &= wanted.is_some_and(|d| d.enabled);
        output.mute |= wanted.is_some_and(|d| d.mute);
    }
    for group in &mut stopped.groups {
        if let Some(wanted) = desired.groups.iter().find(|g| g.id == group.id) {
            group.enabled &= wanted.enabled;
            group.mute |= wanted.mute;
        }
    }
    EngineReconciler::sync_endpoints(running, &stopped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0287_i5_queue_without_a_graph_takes_everything() {
        let (mut sender, rx) = CommandSender::with_queue();
        let other = || EngineCommand::SetMasterBypass(false);
        while sender.push_other(other()).is_ok() {}
        assert!(!sender.has_lost_graph() && !sender.has_room_for(1) && !sender.is_empty());
        drop(rx);
        assert!(sender.has_lost_graph() && sender.has_room_for(1000) && sender.is_empty());
        let free = sender.free();
        assert_eq!(sender.push(other(), None), Ok(false), "not queued");
        assert_eq!(sender.free(), free);
    }

    #[test]
    fn adr0300_i3_second_clearing_of_a_queue_takes_no_place() {
        let (mut sender, _rx) = CommandSender::with_queue();
        while sender
            .push_other(EngineCommand::SetMasterBypass(false))
            .is_ok()
        {}
        let mut clear = |queue_idx| {
            let cmd = EngineCommand::SeClearQueue { queue_idx };
            let stop = StopTarget::of(&cmd, |_| false);
            sender.push(cmd, stop)
        };
        assert_eq!(clear(0), Ok(true));
        assert_eq!(clear(0), Ok(false));
        assert_eq!(clear(1), Ok(true));
        assert_eq!(sender.tx.free(), STOP_COMMAND_RESERVE - 2);
    }
}
