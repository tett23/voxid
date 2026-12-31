//! The OFF and mutes that the daemon has to remember while a change waits (root ADR 0287).

use std::collections::BTreeMap;

use crate::config::{GraphNodeKind, VoxidConfig};
use crate::engine::{ChannelKind, IpcRequest, StopValue, stop_changes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum StopKind {
    Off,
    Mute,
}

/// The OFF or the mute of one input, output, or group.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct StopItem {
    channel: ChannelKind,
    id: String,
    kind: StopKind,
}

/// Whether each item is stopped.
pub(super) type StopValues = BTreeMap<StopItem, bool>;

impl StopItem {
    fn new(channel: ChannelKind, id: &str, kind: StopKind) -> Self {
        Self {
            channel,
            id: id.to_string(),
            kind,
        }
    }

    /// Sets the item in `cfg`, unless that does not have the channel. A device that goes ON or OFF
    /// takes its graph nodes along.
    pub(super) fn set(&self, cfg: &mut VoxidConfig, is_stopped: bool) {
        let node_kind = match self.channel {
            ChannelKind::Input => {
                for input in cfg.inputs.iter_mut().filter(|input| input.id == self.id) {
                    match self.kind {
                        StopKind::Off => input.enabled = !is_stopped,
                        StopKind::Mute => input.mute = is_stopped,
                    }
                }
                GraphNodeKind::Input
            }
            ChannelKind::Output => {
                for output in cfg.outputs.iter_mut().filter(|output| output.id == self.id) {
                    match self.kind {
                        StopKind::Off => output.enabled = !is_stopped,
                        StopKind::Mute => output.mute = is_stopped,
                    }
                }
                GraphNodeKind::Output
            }
            ChannelKind::Group => {
                for group in cfg.groups.iter_mut().filter(|group| group.id == self.id) {
                    match self.kind {
                        StopKind::Off => group.enabled = !is_stopped,
                        StopKind::Mute => group.mute = is_stopped,
                    }
                }
                return;
            }
        };
        if self.kind == StopKind::Off
            && let Some(graph) = &mut cfg.graph
        {
            let nodes = graph.nodes.iter_mut();
            for node in nodes.filter(|node| {
                node.kind == node_kind && node.device_id.as_deref() == Some(self.id.as_str())
            }) {
                node.enabled = !is_stopped;
            }
        }
    }
}

pub(super) fn stop_values(cfg: &VoxidConfig) -> StopValues {
    let item = |channel, id: &str, is_off, is_muted| {
        [
            (StopItem::new(channel, id, StopKind::Off), is_off),
            (StopItem::new(channel, id, StopKind::Mute), is_muted),
        ]
    };
    let inputs = cfg.inputs.iter();
    let outputs = cfg.outputs.iter();
    let groups = cfg.groups.iter();
    inputs
        .flat_map(|i| item(ChannelKind::Input, &i.id, !i.enabled, i.mute))
        .chain(outputs.flat_map(|o| item(ChannelKind::Output, &o.id, !o.enabled, o.mute)))
        .chain(groups.flat_map(|g| item(ChannelKind::Group, &g.id, !g.enabled, g.mute)))
        .collect()
}

/// The devices of `before` that `after` does not have, which counts as their OFF.
fn removed_devices(before: &StopValues, after: &StopValues) -> StopValues {
    let is_removed = |item: &&StopItem| {
        item.channel != ChannelKind::Group
            && item.kind == StopKind::Off
            && !after.contains_key(*item)
    };
    let removed = before.keys().filter(is_removed);
    removed.map(|item| (item.clone(), true)).collect()
}

/// What a change from `before` to `after` stopped or undid.
pub(super) fn changed_stops(before: &VoxidConfig, after: &VoxidConfig) -> StopValues {
    let (before, after) = (stop_values(before), stop_values(after));
    let mut changed = removed_devices(&before, &after);
    changed.extend(
        after
            .into_iter()
            .filter(|(item, is_stopped)| before.get(item).copied().unwrap_or(false) != *is_stopped),
    );
    changed
}

/// What `scene` stops, whether or not it is stopped in `running` already.
pub(super) fn stops_of_scene<E>(
    running: &VoxidConfig,
    scene: impl FnOnce(&VoxidConfig) -> Result<Option<VoxidConfig>, E>,
) -> StopValues {
    let mut audible = running.clone();
    let known = stop_values(running);
    for item in known.keys() {
        item.set(&mut audible, false);
    }
    // What is stopped now comes from the scene.
    let Ok(Some(after)) = scene(&audible) else {
        return StopValues::new();
    };
    let after = stop_values(&after.normalized());
    let mut stops = removed_devices(&known, &after);
    stops.extend(after.into_iter().filter(|(_, is_stopped)| *is_stopped));
    stops
}

/// What the commands of `request` stop or undo, also when that changes nothing.
pub(super) fn commanded_stops(request: &IpcRequest, cfg: &VoxidConfig) -> StopValues {
    let (commands, inputs, outputs) = match request {
        IpcRequest::SendCommand(command) => (std::slice::from_ref(command), &[][..], &[][..]),
        IpcRequest::LiveCommit(live) => (
            live.commands.as_slice(),
            live.input_driver_toggles.as_slice(),
            live.output_driver_toggles.as_slice(),
        ),
        _ => return StopValues::new(),
    };
    let id_of = |channel, index: u32| {
        let index = index as usize;
        match channel {
            ChannelKind::Input => cfg.inputs.get(index).map(|input| input.id.as_str()),
            ChannelKind::Output => cfg.outputs.get(index).map(|output| output.id.as_str()),
            ChannelKind::Group => cfg.groups.get(index).map(|group| group.id.as_str()),
        }
    };
    let mut stops = StopValues::new();
    for change in commands.iter().flat_map(stop_changes) {
        let (kind, is_stopped) = match change.value {
            StopValue::Off(is_off) => (StopKind::Off, is_off),
            StopValue::Muted(is_muted) => (StopKind::Mute, is_muted),
        };
        if let Some(id) = id_of(change.kind, change.index) {
            stops.insert(StopItem::new(change.kind, id, kind), is_stopped);
        }
    }
    for (channel, toggles) in [(ChannelKind::Input, inputs), (ChannelKind::Output, outputs)] {
        for &(index, enabled) in toggles {
            if let Some(id) = id_of(channel, index) {
                stops.insert(StopItem::new(channel, id, StopKind::Off), !enabled);
            }
        }
    }
    stops
}

/// The OFF and mutes that were accepted while a changed `config.toml` waits, and that it must not
/// undo.
#[derive(Debug, Default)]
pub(super) struct StopsOverFile {
    /// Whether a client sent the item as a change of the configuration. That is an unsaved edit.
    items: BTreeMap<StopItem, bool>,
}

impl StopsOverFile {
    /// Takes over accepted `values`: a stop is kept, and what undoes it ends that.
    pub(super) fn receive(&mut self, values: &StopValues, is_client_edit: bool) {
        for (item, is_stopped) in values {
            if *is_stopped {
                self.items.insert(item.clone(), is_client_edit);
            } else {
                self.items.remove(item);
            }
        }
    }

    /// Only drops the stops that `values` undo.
    pub(super) fn receive_undone(&mut self, values: &StopValues) {
        self.items
            .retain(|item, _| values.get(item) != Some(&false));
    }

    /// Whether `values` undo any of the stops.
    pub(super) fn is_undone_by(&self, values: &StopValues) -> bool {
        self.items
            .keys()
            .any(|item| values.get(item) == Some(&false))
    }

    pub(super) fn lay_over(&self, cfg: &mut VoxidConfig) {
        for item in self.items.keys() {
            item.set(cfg, true);
        }
    }

    /// Same as [`Self::lay_over`], without what is an unsaved edit.
    pub(super) fn lay_over_without_edits(&self, cfg: &mut VoxidConfig) {
        for item in self.items.iter().filter(|(_, is_edit)| !**is_edit) {
            item.0.set(cfg, true);
        }
    }

    pub(super) fn clear(&mut self) {
        self.items.clear();
    }
}
