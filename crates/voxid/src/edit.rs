//! Pure editing operations on [`VoxidConfig`].
//!
//! Every operation returns a new, validated configuration and leaves the
//! input untouched, so callers write the result only on success.

use std::fmt;

use crate::config::{InputDevice, MixerSnapshot, OutputDevice, ValidationError, VoxidConfig};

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
