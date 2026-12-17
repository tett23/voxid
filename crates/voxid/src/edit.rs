//! Pure editing operations on [`VoxidConfig`].
//!
//! Every operation returns a new, validated configuration and leaves the
//! input untouched, so callers write the result only on success.

use std::fmt;

use crate::config::{
    ChannelGroup, GroupKind, InputDevice, InputSoloMode, MixerSend, MixerSnapshot, OutputDevice,
    SendTap, ValidationError, VoxidConfig,
};

/// Input or output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Input,
    Output,
}

/// Failure of an editing operation.
#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    DeviceNotFound {
        kind: Option<DeviceKind>,
        id: String,
    },
    AmbiguousDevice {
        id: String,
    },
    InvalidGain {
        db: f32,
    },
    InputOnlyOperation {
        id: String,
    },
    InvalidPan {
        pan: f32,
    },
    InvalidDelayMs {
        ms: f32,
    },
    GroupNotFound {
        id: String,
    },
    MemberAlreadyInGroup {
        group_id: String,
        member_id: String,
    },
    MemberNotInGroup {
        group_id: String,
        member_id: String,
    },
    SendNotFound {
        input_id: String,
        output_id: String,
    },
    Invalid(ValidationError),
}

impl fmt::Display for DeviceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DeviceKind::Input => "input",
            DeviceKind::Output => "output",
        })
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::DeviceNotFound {
                kind: Some(kind),
                id,
            } => {
                write!(f, "no {kind} device with id `{id}`")
            }
            EditError::DeviceNotFound { kind: None, id } => {
                write!(f, "no device with id `{id}`")
            }
            EditError::AmbiguousDevice { id } => write!(
                f,
                "both an input and an output have id `{id}`; specify --kind"
            ),
            EditError::InvalidGain { db } => write!(f, "gain must be finite, got {db}"),
            EditError::InputOnlyOperation { id } => {
                write!(
                    f,
                    "device `{id}` is an output; this operation is input-only"
                )
            }
            EditError::InvalidPan { pan } => {
                write!(f, "pan must be finite and within -1.0..=1.0, got {pan}")
            }
            EditError::InvalidDelayMs { ms } => {
                write!(
                    f,
                    "delay_ms must be finite and within 0.0..=500.0, got {ms}"
                )
            }
            EditError::GroupNotFound { id } => write!(f, "no group with id `{id}`"),
            EditError::MemberAlreadyInGroup {
                group_id,
                member_id,
            } => write!(
                f,
                "device `{member_id}` is already a member of group `{group_id}`"
            ),
            EditError::MemberNotInGroup {
                group_id,
                member_id,
            } => write!(
                f,
                "device `{member_id}` is not a member of group `{group_id}`"
            ),
            EditError::SendNotFound {
                input_id,
                output_id,
            } => write!(f, "no send from `{input_id}` to `{output_id}`"),
            EditError::Invalid(error) => write!(f, "invalid configuration: {error}"),
        }
    }
}

impl std::error::Error for EditError {}

impl From<ValidationError> for EditError {
    fn from(error: ValidationError) -> Self {
        EditError::Invalid(error)
    }
}

/// Adds a device with neutral parameters.
/// Fails when the id is empty or already used in the same collection.
pub fn add_device(
    config: &VoxidConfig,
    kind: DeviceKind,
    id: &str,
    name: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    match kind {
        DeviceKind::Input => next.inputs.push(InputDevice::new(id, name)),
        DeviceKind::Output => next.outputs.push(OutputDevice::new(id, name)),
    }
    validated(next)
}

/// Removes a device and every send and group membership that refers to it.
pub fn remove_device(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
) -> Result<VoxidConfig, EditError> {
    let kind = resolve_kind(config, kind, id)?;
    let mut next = config.clone();
    match kind {
        DeviceKind::Input => {
            next.inputs.retain(|d| d.id != id);
            next.sends.retain(|s| s.input_id != id);
        }
        DeviceKind::Output => {
            next.outputs.retain(|d| d.id != id);
            next.sends.retain(|s| s.output_id != id);
        }
    }
    let still_referenced =
        next.inputs.iter().any(|d| d.id == id) || next.outputs.iter().any(|d| d.id == id);
    if !still_referenced {
        next.groups
            .iter_mut()
            .for_each(|g| g.member_ids.retain(|m| m != id));
    }
    validated(next)
}

/// Enables or disables a device.
pub fn set_enabled(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    enabled: bool,
) -> Result<VoxidConfig, EditError> {
    update_device(
        config,
        kind,
        id,
        |d| d.enabled = enabled,
        |d| d.enabled = enabled,
    )
}

/// Sets the gain of a device in dB. The value must be finite.
pub fn set_gain(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    db: f32,
) -> Result<VoxidConfig, EditError> {
    if !db.is_finite() {
        return Err(EditError::InvalidGain { db });
    }
    update_device(config, kind, id, |d| d.gain_db = db, |d| d.gain_db = db)
}

/// Mutes or unmutes a device.
pub fn set_mute(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    muted: bool,
) -> Result<VoxidConfig, EditError> {
    update_device(config, kind, id, |d| d.mute = muted, |d| d.mute = muted)
}

/// Sets the stereo pan of an input device (`-1.0..=1.0`).
pub fn set_input_pan(config: &VoxidConfig, id: &str, pan: f32) -> Result<VoxidConfig, EditError> {
    if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
        return Err(EditError::InvalidPan { pan });
    }
    update_input_only(config, id, |d| d.pan = pan)
}

/// Sets the solo monitor mode of an input device.
pub fn set_input_solo(
    config: &VoxidConfig,
    id: &str,
    solo: InputSoloMode,
) -> Result<VoxidConfig, EditError> {
    update_input_only(config, id, |d| d.solo = solo)
}

/// Sets phase inversion of an input device.
pub fn set_input_phase(
    config: &VoxidConfig,
    id: &str,
    phase_invert: bool,
) -> Result<VoxidConfig, EditError> {
    update_input_only(config, id, |d| d.phase_invert = phase_invert)
}

/// Sets delay compensation in milliseconds of an input device (`0.0..=500.0`).
pub fn set_input_delay(
    config: &VoxidConfig,
    id: &str,
    delay_ms: f32,
) -> Result<VoxidConfig, EditError> {
    if !delay_ms.is_finite() || !(0.0..=500.0).contains(&delay_ms) {
        return Err(EditError::InvalidDelayMs { ms: delay_ms });
    }
    update_input_only(config, id, |d| d.delay_ms = delay_ms)
}

/// Sets voice conversion bypass of an input device.
pub fn set_input_bypass(
    config: &VoxidConfig,
    id: &str,
    bypass: bool,
) -> Result<VoxidConfig, EditError> {
    update_input_only(config, id, |d| d.bypass = bypass)
}

/// Creates a new channel group with neutral parameters.
pub fn create_group(
    config: &VoxidConfig,
    id: &str,
    name: &str,
    kind: GroupKind,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    next.groups.push(ChannelGroup::new(id, name, kind));
    validated(next)
}

/// Deletes an existing channel group.
pub fn delete_group(config: &VoxidConfig, id: &str) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let before = next.groups.len();
    next.groups.retain(|g| g.id != id);
    if next.groups.len() == before {
        return Err(EditError::GroupNotFound { id: id.to_string() });
    }
    validated(next)
}

/// Adds a device member to a channel group.
pub fn add_group_member(
    config: &VoxidConfig,
    group_id: &str,
    member_id: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let group = next
        .groups
        .iter_mut()
        .find(|g| g.id == group_id)
        .ok_or_else(|| EditError::GroupNotFound {
            id: group_id.to_string(),
        })?;
    if group.member_ids.iter().any(|m| m == member_id) {
        return Err(EditError::MemberAlreadyInGroup {
            group_id: group_id.to_string(),
            member_id: member_id.to_string(),
        });
    }
    group.member_ids.push(member_id.to_string());
    validated(next)
}

/// Removes a device member from a channel group.
pub fn remove_group_member(
    config: &VoxidConfig,
    group_id: &str,
    member_id: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let group = next
        .groups
        .iter_mut()
        .find(|g| g.id == group_id)
        .ok_or_else(|| EditError::GroupNotFound {
            id: group_id.to_string(),
        })?;
    let before = group.member_ids.len();
    group.member_ids.retain(|m| m != member_id);
    if group.member_ids.len() == before {
        return Err(EditError::MemberNotInGroup {
            group_id: group_id.to_string(),
            member_id: member_id.to_string(),
        });
    }
    validated(next)
}

/// Enables or disables a channel group.
pub fn set_group_enabled(
    config: &VoxidConfig,
    id: &str,
    enabled: bool,
) -> Result<VoxidConfig, EditError> {
    update_group(config, id, |g| g.enabled = enabled)
}

/// Sets the master gain of a channel group in dB. The value must be finite.
pub fn set_group_gain(config: &VoxidConfig, id: &str, db: f32) -> Result<VoxidConfig, EditError> {
    if !db.is_finite() {
        return Err(EditError::InvalidGain { db });
    }
    update_group(config, id, |g| g.gain_db = db)
}

/// Enables or disables solo on a channel group.
pub fn set_group_solo(
    config: &VoxidConfig,
    id: &str,
    solo: bool,
) -> Result<VoxidConfig, EditError> {
    update_group(config, id, |g| g.solo = solo)
}

/// Creates or updates a send from an input to an output bus.
/// When `tap` is `None`, preserves the existing tap or defaults to `PostFader` for new sends.
pub fn set_send(
    config: &VoxidConfig,
    input_id: &str,
    output_id: &str,
    level_db: f32,
    tap: Option<SendTap>,
) -> Result<VoxidConfig, EditError> {
    if !level_db.is_finite() {
        return Err(EditError::InvalidGain { db: level_db });
    }
    let mut next = config.clone();
    if let Some(existing) = next
        .sends
        .iter_mut()
        .find(|s| s.input_id == input_id && s.output_id == output_id)
    {
        existing.level_db = level_db;
        existing.enabled = true;
        if let Some(tap) = tap {
            existing.tap = tap;
        }
    } else {
        next.sends.push(MixerSend {
            input_id: input_id.to_string(),
            output_id: output_id.to_string(),
            level_db,
            tap: tap.unwrap_or(SendTap::PostFader),
            enabled: true,
        });
    }
    validated(next)
}

/// Removes a send between an input and an output bus.
pub fn remove_send(
    config: &VoxidConfig,
    input_id: &str,
    output_id: &str,
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let before = next.sends.len();
    next.sends
        .retain(|s| !(s.input_id == input_id && s.output_id == output_id));
    if next.sends.len() == before {
        return Err(EditError::SendNotFound {
            input_id: input_id.to_string(),
            output_id: output_id.to_string(),
        });
    }
    validated(next)
}

/// Sets the master gain of an output bus in dB. The value must be finite.
pub fn set_bus_gain(config: &VoxidConfig, id: &str, db: f32) -> Result<VoxidConfig, EditError> {
    if !db.is_finite() {
        return Err(EditError::InvalidGain { db });
    }
    update_device(
        config,
        Some(DeviceKind::Output),
        id,
        |_| {},
        |o| o.gain_db = db,
    )
}

/// Mutes or unmutes an output bus.
pub fn set_bus_mute(config: &VoxidConfig, id: &str, muted: bool) -> Result<VoxidConfig, EditError> {
    update_device(
        config,
        Some(DeviceKind::Output),
        id,
        |_| {},
        |o| o.mute = muted,
    )
}

/// Captures the current mixer state as a validated [`MixerSnapshot`].
pub fn capture_snapshot(
    config: &VoxidConfig,
    id: &str,
    name: &str,
) -> Result<MixerSnapshot, EditError> {
    let snapshot = MixerSnapshot {
        schema_version: config.schema_version,
        id: id.to_string(),
        name: name.to_string(),
        inputs: config.inputs.clone(),
        outputs: config.outputs.clone(),
        groups: config.groups.clone(),
        sends: config.sends.clone(),
    }
    .normalized();
    snapshot.validate()?;
    Ok(snapshot)
}

/// Replaces the mixer state (inputs, outputs, groups, and sends) with a
/// snapshot and records it as `active_snapshot`.
pub fn apply_snapshot(
    config: &VoxidConfig,
    snapshot: &MixerSnapshot,
) -> Result<VoxidConfig, EditError> {
    snapshot.validate()?;
    validated(VoxidConfig {
        active_snapshot: Some(snapshot.id.clone()),
        inputs: snapshot.inputs.clone(),
        outputs: snapshot.outputs.clone(),
        groups: snapshot.groups.clone(),
        sends: snapshot.sends.clone(),
        ..config.clone()
    })
}

fn validated(config: VoxidConfig) -> Result<VoxidConfig, EditError> {
    config.validate()?;
    Ok(config.normalized())
}

/// Finds which collection holds `id`, honoring an explicit `kind`.
fn resolve_kind(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
) -> Result<DeviceKind, EditError> {
    let in_inputs = config.inputs.iter().any(|d| d.id == id);
    let in_outputs = config.outputs.iter().any(|d| d.id == id);
    match (kind, in_inputs, in_outputs) {
        (Some(DeviceKind::Input), true, _) => Ok(DeviceKind::Input),
        (Some(DeviceKind::Output), _, true) => Ok(DeviceKind::Output),
        (None, true, false) => Ok(DeviceKind::Input),
        (None, false, true) => Ok(DeviceKind::Output),
        (None, true, true) => Err(EditError::AmbiguousDevice { id: id.to_string() }),
        _ => Err(EditError::DeviceNotFound {
            kind,
            id: id.to_string(),
        }),
    }
}

fn update_device(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    on_input: impl Fn(&mut InputDevice),
    on_output: impl Fn(&mut OutputDevice),
) -> Result<VoxidConfig, EditError> {
    let kind = resolve_kind(config, kind, id)?;
    let mut next = config.clone();
    match kind {
        DeviceKind::Input => next
            .inputs
            .iter_mut()
            .filter(|d| d.id == id)
            .for_each(on_input),
        DeviceKind::Output => next
            .outputs
            .iter_mut()
            .filter(|d| d.id == id)
            .for_each(on_output),
    }
    validated(next)
}

fn update_input_only(
    config: &VoxidConfig,
    id: &str,
    on_input: impl Fn(&mut InputDevice),
) -> Result<VoxidConfig, EditError> {
    let in_inputs = config.inputs.iter().any(|d| d.id == id);
    if !in_inputs {
        if config.outputs.iter().any(|d| d.id == id) {
            return Err(EditError::InputOnlyOperation { id: id.to_string() });
        }
        return Err(EditError::DeviceNotFound {
            kind: Some(DeviceKind::Input),
            id: id.to_string(),
        });
    }
    let mut next = config.clone();
    next.inputs
        .iter_mut()
        .filter(|d| d.id == id)
        .for_each(on_input);
    validated(next)
}

fn update_group(
    config: &VoxidConfig,
    id: &str,
    on_group: impl Fn(&mut ChannelGroup),
) -> Result<VoxidConfig, EditError> {
    let mut next = config.clone();
    let group = next
        .groups
        .iter_mut()
        .find(|g| g.id == id)
        .ok_or_else(|| EditError::GroupNotFound { id: id.to_string() })?;
    on_group(group);
    validated(next)
}
