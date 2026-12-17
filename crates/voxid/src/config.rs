//! Configuration model stored as plain-text TOML.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

/// The only supported value of `schema_version`.
pub const SCHEMA_VERSION: u32 = 1;

/// Root of `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoxidConfig {
    pub schema_version: u32,
    pub audio: AudioSettings,
    #[serde(default)]
    pub active_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_device: Option<String>,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
}

/// Basic audio processing settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSettings {
    pub sample_rate: u32,
    pub buffer_frames: u32,
}

/// An input device with its mixer parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub gain_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub phase_invert: bool,
    pub delay_ms: f32,
    pub bypass: bool,
}

/// An output bus or output device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub gain_db: f32,
    pub mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub monitor: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Kind of a channel group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Dca,
    Link,
}

/// A group that bundles several channels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelGroup {
    pub id: String,
    pub name: String,
    pub kind: GroupKind,
    #[serde(default)]
    pub member_ids: Vec<String>,
    pub gain_db: f32,
    pub mute: bool,
}

/// Fader position of a send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendTap {
    PreFader,
    PostFader,
}

/// A send from an input to an output bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerSend {
    pub input_id: String,
    pub output_id: String,
    pub level_db: f32,
    pub tap: SendTap,
    pub enabled: bool,
}

/// A snapshot that switches the mixer state at once (`snapshots/<id>.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerSnapshot {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
}

/// A voice conversion profile (`profiles/<id>.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub stages: Vec<PipelineStageConfig>,
}

/// A processing stage in a pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineStageConfig {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
}

/// Which collection an id belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Collection {
    Inputs,
    Outputs,
    Groups,
}

impl fmt::Display for Collection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Collection::Inputs => "inputs",
            Collection::Outputs => "outputs",
            Collection::Groups => "groups",
        })
    }
}

/// A violation of the configuration invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationError {
    UnsupportedSchemaVersion { found: u32 },
    EmptySnapshotId,
    EmptyId { collection: Collection },
    DuplicateId { collection: Collection, id: String },
    DanglingSendInput { input_id: String },
    DanglingSendOutput { output_id: String },
    DanglingGroupMember { group_id: String, member_id: String },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidationError::UnsupportedSchemaVersion { found } => write!(
                f,
                "unsupported schema_version {found} (expected {SCHEMA_VERSION})"
            ),
            ValidationError::EmptySnapshotId => f.write_str("snapshot has an empty id"),
            ValidationError::EmptyId { collection } => {
                write!(f, "an entry in `{collection}` has an empty id")
            }
            ValidationError::DuplicateId { collection, id } => {
                write!(f, "duplicate id `{id}` in `{collection}`")
            }
            ValidationError::DanglingSendInput { input_id } => {
                write!(f, "send refers to unknown input `{input_id}`")
            }
            ValidationError::DanglingSendOutput { output_id } => {
                write!(f, "send refers to unknown output `{output_id}`")
            }
            ValidationError::DanglingGroupMember {
                group_id,
                member_id,
            } => write!(
                f,
                "group `{group_id}` refers to unknown device `{member_id}`"
            ),
        }
    }
}

impl std::error::Error for ValidationError {}

/// A TOML parse or serialization failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlError(pub String);

impl fmt::Display for TomlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TomlError {}

impl InputDevice {
    /// Creates an enabled input with neutral mixer parameters.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        InputDevice {
            id: id.into(),
            name: name.into(),
            enabled: true,
            driver_device: None,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            phase_invert: false,
            delay_ms: 0.0,
            bypass: false,
        }
    }
}

impl OutputDevice {
    /// Creates an enabled output with neutral parameters.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        OutputDevice {
            id: id.into(),
            name: name.into(),
            enabled: true,
            driver_device: None,
            gain_db: 0.0,
            mute: false,
            monitor: false,
        }
    }
}

impl Default for AudioSettings {
    /// 48 kHz stereo with a 256 frame buffer.
    fn default() -> Self {
        AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 256,
        }
    }
}

impl Default for VoxidConfig {
    /// An empty configuration with `schema_version = 1`.
    fn default() -> Self {
        VoxidConfig {
            schema_version: SCHEMA_VERSION,
            audio: AudioSettings::default(),
            active_snapshot: None,
            active_profile: None,
            monitor_device: None,
            inputs: Vec::new(),
            outputs: Vec::new(),
            groups: Vec::new(),
            sends: Vec::new(),
        }
    }
}

impl VoxidConfig {
    /// Parses TOML text without validating it.
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        parse(text)
    }

    /// Serializes to TOML in canonical order (see [`VoxidConfig::normalized`]).
    /// The same logical state always yields byte-identical text.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(&self.normalized())
    }

    /// Returns a copy with every collection sorted by its stable id:
    /// devices and groups by `id`, group members by id, and sends by
    /// `(input_id, output_id)`.
    pub fn normalized(&self) -> Self {
        VoxidConfig {
            inputs: sorted_by_key(&self.inputs, |d| d.id.clone()),
            outputs: sorted_by_key(&self.outputs, |d| d.id.clone()),
            groups: normalize_groups(&self.groups),
            sends: normalize_sends(&self.sends),
            ..self.clone()
        }
    }

    /// Checks `schema_version` and the invariants I3, I4, and I5 of ADR 0001.
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_schema_version(self.schema_version)?;
        check_mixer_state(&self.inputs, &self.outputs, &self.groups, &self.sends)
    }
}

impl MixerSnapshot {
    /// Parses TOML text without validating it.
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        parse(text)
    }

    /// Serializes to TOML in canonical order.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(&self.normalized())
    }

    /// Returns a copy with every collection sorted by its stable id.
    pub fn normalized(&self) -> Self {
        MixerSnapshot {
            inputs: sorted_by_key(&self.inputs, |d| d.id.clone()),
            outputs: sorted_by_key(&self.outputs, |d| d.id.clone()),
            groups: normalize_groups(&self.groups),
            sends: normalize_sends(&self.sends),
            ..self.clone()
        }
    }

    /// Checks `schema_version`, a non-empty `id`, and the same reference
    /// invariants as [`VoxidConfig::validate`].
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_schema_version(self.schema_version)?;
        if self.id.is_empty() {
            return Err(ValidationError::EmptySnapshotId);
        }
        check_mixer_state(&self.inputs, &self.outputs, &self.groups, &self.sends)
    }
}

impl VoiceProfile {
    /// Parses TOML text without validating it.
    pub fn from_toml_str(text: &str) -> Result<Self, TomlError> {
        parse(text)
    }

    /// Serializes to TOML. Stages keep their order because it is the
    /// processing order; `params` are sorted by key.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        serialize(self)
    }
}

fn parse<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, TomlError> {
    toml::from_str(text).map_err(|e| TomlError(e.to_string()))
}

fn serialize<T: Serialize>(value: &T) -> Result<String, TomlError> {
    toml::to_string(value).map_err(|e| TomlError(e.to_string()))
}

fn sorted_by_key<T: Clone, K: Ord>(items: &[T], key: impl Fn(&T) -> K) -> Vec<T> {
    let mut sorted = items.to_vec();
    sorted.sort_by_key(key);
    sorted
}

fn normalize_groups(groups: &[ChannelGroup]) -> Vec<ChannelGroup> {
    let groups: Vec<ChannelGroup> = groups
        .iter()
        .map(|g| ChannelGroup {
            member_ids: sorted_by_key(&g.member_ids, |m| m.clone()),
            ..g.clone()
        })
        .collect();
    sorted_by_key(&groups, |g| g.id.clone())
}

fn normalize_sends(sends: &[MixerSend]) -> Vec<MixerSend> {
    let mut sorted = sends.to_vec();
    sorted.sort_by(|a, b| {
        (&a.input_id, &a.output_id, a.tap as u8, a.enabled)
            .cmp(&(&b.input_id, &b.output_id, b.tap as u8, b.enabled))
            .then(a.level_db.total_cmp(&b.level_db))
    });
    sorted
}

fn check_schema_version(found: u32) -> Result<(), ValidationError> {
    if found == SCHEMA_VERSION {
        Ok(())
    } else {
        Err(ValidationError::UnsupportedSchemaVersion { found })
    }
}

fn check_ids<'a>(
    collection: Collection,
    ids: impl Iterator<Item = &'a str>,
) -> Result<BTreeSet<&'a str>, ValidationError> {
    ids.into_iter().try_fold(BTreeSet::new(), |mut seen, id| {
        if id.is_empty() {
            Err(ValidationError::EmptyId { collection })
        } else if !seen.insert(id) {
            Err(ValidationError::DuplicateId {
                collection,
                id: id.to_string(),
            })
        } else {
            Ok(seen)
        }
    })
}

fn check_mixer_state(
    inputs: &[InputDevice],
    outputs: &[OutputDevice],
    groups: &[ChannelGroup],
    sends: &[MixerSend],
) -> Result<(), ValidationError> {
    let input_ids = check_ids(Collection::Inputs, inputs.iter().map(|d| d.id.as_str()))?;
    let output_ids = check_ids(Collection::Outputs, outputs.iter().map(|d| d.id.as_str()))?;
    check_ids(Collection::Groups, groups.iter().map(|g| g.id.as_str()))?;

    sends.iter().try_for_each(|send| {
        if !input_ids.contains(send.input_id.as_str()) {
            Err(ValidationError::DanglingSendInput {
                input_id: send.input_id.clone(),
            })
        } else if !output_ids.contains(send.output_id.as_str()) {
            Err(ValidationError::DanglingSendOutput {
                output_id: send.output_id.clone(),
            })
        } else {
            Ok(())
        }
    })?;

    groups.iter().try_for_each(|group| {
        group
            .member_ids
            .iter()
            .find(|m| !input_ids.contains(m.as_str()) && !output_ids.contains(m.as_str()))
            .map_or(Ok(()), |member| {
                Err(ValidationError::DanglingGroupMember {
                    group_id: group.id.clone(),
                    member_id: member.clone(),
                })
            })
    })
}
