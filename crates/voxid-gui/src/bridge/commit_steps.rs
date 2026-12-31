//! Splits the changes that wait for the daemon into commits: what silences something goes first
//! (docs/adr/0278-apply-device-changes-off-ui-thread.md, section 3).

use voxid::config::{ChannelGroup, InputDevice, OutputDevice, VoxidConfig};
use voxid::edit::DeviceKind;
use voxid::engine::{EngineCommand, EngineReconciler};
use voxid::mixer::{BusId, GroupId, InputId};

/// Kind of a commit, in the order in which they are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// Only mutes, which open or close no device.
    Mute,
    /// Only devices that are turned off.
    TurnOff,
    Rest,
}

/// What an edit silenced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Silence {
    MuteInput(String),
    MuteOutput(String),
    MuteGroup(String),
    TurnOffInput(String),
    TurnOffOutput(String),
}

impl Silence {
    const fn step(&self) -> Step {
        match self {
            Self::MuteInput(_) | Self::MuteOutput(_) | Self::MuteGroup(_) => Step::Mute,
            Self::TurnOffInput(_) | Self::TurnOffOutput(_) => Step::TurnOff,
        }
    }

    /// Whether this is about the device `id`.
    pub(super) fn is_of(&self, kind: DeviceKind, id: &str) -> bool {
        match (self, kind) {
            (Self::MuteInput(own) | Self::TurnOffInput(own), DeviceKind::Input)
            | (Self::MuteOutput(own) | Self::TurnOffOutput(own), DeviceKind::Output) => own == id,
            _ => false,
        }
    }

    fn set(&self, cfg: &mut VoxidConfig, is_silent: bool) {
        match self {
            Self::MuteInput(id) => {
                if let Some(input) = cfg.inputs.iter_mut().find(|input| input.id == *id) {
                    input.mute = is_silent;
                }
            }
            Self::MuteOutput(id) => {
                if let Some(output) = cfg.outputs.iter_mut().find(|output| output.id == *id) {
                    output.mute = is_silent;
                }
            }
            Self::MuteGroup(id) => {
                if let Some(group) = cfg.groups.iter_mut().find(|group| group.id == *id) {
                    group.mute = is_silent;
                }
            }
            Self::TurnOffInput(id) => {
                if let Some(input) = cfg.inputs.iter_mut().find(|input| input.id == *id) {
                    input.enabled = !is_silent;
                }
            }
            Self::TurnOffOutput(id) => {
                if let Some(output) = cfg.outputs.iter_mut().find(|output| output.id == *id) {
                    output.enabled = !is_silent;
                }
            }
        }
    }
}

pub(super) fn input<'a>(cfg: &'a VoxidConfig, id: &str) -> Option<&'a InputDevice> {
    cfg.inputs.iter().find(|input| input.id == id)
}

pub(super) fn output<'a>(cfg: &'a VoxidConfig, id: &str) -> Option<&'a OutputDevice> {
    cfg.outputs.iter().find(|output| output.id == id)
}

fn group<'a>(cfg: &'a VoxidConfig, id: &str) -> Option<&'a ChannelGroup> {
    cfg.groups.iter().find(|group| group.id == id)
}

/// What `next` silences that is not silent in `daemon`.
pub(super) fn silences(daemon: &VoxidConfig, next: &VoxidConfig) -> Vec<Silence> {
    let mut found = Vec::new();
    for known in &daemon.inputs {
        let Some(wanted) = input(next, &known.id) else {
            continue;
        };
        if wanted.mute && !known.mute {
            found.push(Silence::MuteInput(known.id.clone()));
        }
        if !wanted.enabled && known.enabled {
            found.push(Silence::TurnOffInput(known.id.clone()));
        }
    }
    for known in &daemon.outputs {
        let Some(wanted) = output(next, &known.id) else {
            continue;
        };
        if wanted.mute && !known.mute {
            found.push(Silence::MuteOutput(known.id.clone()));
        }
        if !wanted.enabled && known.enabled {
            found.push(Silence::TurnOffOutput(known.id.clone()));
        }
    }
    for known in &daemon.groups {
        if group(next, &known.id).is_some_and(|wanted| wanted.mute && !known.mute) {
            found.push(Silence::MuteGroup(known.id.clone()));
        }
    }
    found
}

/// Applies `changes` to `cfg`, and to the graph nodes of the devices.
fn with(cfg: &VoxidConfig, changes: &[Silence], is_silent: bool) -> Option<VoxidConfig> {
    let mut changed = cfg.clone();
    for change in changes {
        change.set(&mut changed, is_silent);
    }
    let changed = EngineReconciler::sync_endpoints(cfg, &changed).ok()?;
    changed.validate().is_ok().then_some(changed)
}

/// Returns `cfg` with `kept`, as far as it has the devices.
pub(super) fn keep_silences(cfg: VoxidConfig, kept: &[Silence]) -> VoxidConfig {
    with(&cfg, kept, true).unwrap_or(cfg)
}

/// The next commit on the way from `daemon` to `next`. The daemon did not take `refused`, so that
/// is left out. `None` when nothing else is missing.
pub(super) fn next_step(
    daemon: &VoxidConfig,
    next: &VoxidConfig,
    refused: &[Silence],
) -> Option<(Step, VoxidConfig)> {
    let missing = silences(daemon, next);
    let (left_out, missing): (Vec<_>, Vec<_>) = missing
        .into_iter()
        .partition(|silence| refused.contains(silence));
    for step in [Step::Mute, Step::TurnOff] {
        let mut now = missing.clone();
        now.retain(|silence| silence.step() == step);
        if !now.is_empty()
            && let Some(target) = with(daemon, &now, true)
            && target != *daemon
        {
            return Some((step, target));
        }
    }
    let rest = if left_out.is_empty() {
        next.clone()
    } else {
        with(next, &left_out, false).unwrap_or_else(|| next.clone())
    };
    (rest != *daemon).then_some((Step::Rest, rest))
}

/// Whether `next` does not have a device that is ON in `daemon`.
pub(super) fn removes_an_active_device(daemon: &VoxidConfig, next: &VoxidConfig) -> bool {
    let mut inputs = daemon.inputs.iter();
    let mut outputs = daemon.outputs.iter();
    inputs.any(|known| {
        known.enabled && !known.source_kind.is_deck() && input(next, &known.id).is_none()
    }) || outputs.any(|known| known.enabled && output(next, &known.id).is_none())
}

/// Names of the devices of `daemon` that `next` no longer has.
pub(super) fn removed_devices<'a>(
    daemon: &'a VoxidConfig,
    next: &'a VoxidConfig,
) -> impl Iterator<Item = &'a str> {
    let inputs = daemon
        .inputs
        .iter()
        .filter(|known| !known.source_kind.is_deck() && input(next, &known.id).is_none())
        .map(|known| known.name.as_str());
    let outputs = daemon
        .outputs
        .iter()
        .filter(|known| output(next, &known.id).is_none())
        .map(|known| known.name.as_str());
    inputs.chain(outputs)
}

/// Small requests that silence what `next` silences or removes and what a daemon that runs `sent`
/// plays. With `older`, it may still run that configuration instead, so what plays there counts too.
pub(super) fn silencing_commands(
    sent: &VoxidConfig,
    older: Option<&VoxidConfig>,
    next: &VoxidConfig,
) -> Vec<EngineCommand> {
    let index = |at: usize| u32::try_from(at).ok();
    let mut commands = Vec::new();
    for (at, known) in sent.inputs.iter().enumerate() {
        let plays = |input: &InputDevice| input.enabled && !input.mute;
        let may_play = plays(known)
            || older
                .and_then(|cfg| input(cfg, &known.id))
                .is_some_and(plays);
        if may_play && !input(next, &known.id).is_some_and(plays) {
            commands.extend(index(at).map(|at| EngineCommand::SetInputEnabled {
                id: InputId(at),
                enabled: false,
            }));
        }
    }
    for (at, known) in sent.outputs.iter().enumerate() {
        let plays = |output: &OutputDevice| output.enabled && !output.mute;
        let may_play = plays(known)
            || older
                .and_then(|cfg| output(cfg, &known.id))
                .is_some_and(plays);
        if may_play && !output(next, &known.id).is_some_and(plays) {
            commands.extend(index(at).map(|at| EngineCommand::SetBusMute {
                id: BusId(at),
                muted: true,
            }));
        }
    }
    for (at, known) in sent.groups.iter().enumerate() {
        let may_play = !known.mute
            || older
                .and_then(|cfg| group(cfg, &known.id))
                .is_some_and(|group| !group.mute);
        if may_play && group(next, &known.id).is_some_and(|group| group.mute) {
            commands.extend(index(at).map(|at| EngineCommand::SetGroupMute {
                id: GroupId(at),
                muted: true,
            }));
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> VoxidConfig {
        VoxidConfig {
            inputs: vec![
                InputDevice::new("a", "A"),
                InputDevice::new("b", "B"),
                InputDevice::new("c", "C"),
            ],
            outputs: vec![OutputDevice::new("out", "Out")],
            ..VoxidConfig::default()
        }
        .normalized()
    }

    fn steps(daemon: &VoxidConfig, next: &VoxidConfig, refused: &[Silence]) -> Vec<Step> {
        let mut known = daemon.clone();
        let mut steps = Vec::new();
        while let Some((step, target)) = next_step(&known, next, refused) {
            steps.push(step);
            known = target;
        }
        steps
    }

    #[test]
    fn root_adr0278_i6_silences_go_first() {
        let mut daemon = config();
        daemon.inputs[0].enabled = false;
        let daemon = daemon.normalized();
        let mut next = daemon.clone();
        next.inputs[0].enabled = true;
        next.inputs[1].enabled = false;
        next.inputs[2].mute = true;
        assert_eq!(
            steps(&daemon, &next, &[]),
            [Step::Mute, Step::TurnOff, Step::Rest]
        );
        let refused = [Silence::TurnOffInput("b".to_string())];
        assert_eq!(steps(&daemon, &next, &refused), [Step::Mute, Step::Rest]);
    }

    #[test]
    fn root_adr0278_a_refused_silence_alone_is_not_sent_again() {
        let daemon = config();
        let mut next = daemon.clone();
        next.outputs[0].mute = true;
        let refused = silences(&daemon, &next);
        assert_eq!(refused, [Silence::MuteOutput("out".to_string())]);
        assert_eq!(next_step(&daemon, &next, &refused), None);
        assert_eq!(steps(&daemon, &daemon, &refused), []);
    }

    #[test]
    fn root_adr0278_i10_commands_use_the_places_of_what_was_sent() {
        let sent = config();
        let mut next = sent.clone();
        next.inputs.remove(0);
        next.inputs[1].mute = true;
        next.outputs[0].enabled = false;
        let input = |id| EngineCommand::SetInputEnabled {
            id: InputId(id),
            enabled: false,
        };
        let bus = EngineCommand::SetBusMute {
            id: BusId(0),
            muted: true,
        };
        assert_eq!(
            silencing_commands(&sent, None, &next),
            [input(0), input(2), bus]
        );
        assert_eq!(silencing_commands(&next, None, &next), []);
        assert_eq!(silencing_commands(&next, Some(&sent), &next).len(), 2);
    }
}
