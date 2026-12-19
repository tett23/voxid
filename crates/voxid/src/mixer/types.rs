//! Identifiers, configuration types, and errors of the mixer
//! (docs/adr/0003-stereo-mixer-routing-and-snapshots.md).

use std::collections::BTreeMap;
use std::fmt;

use crate::config::InputChannelMode;
use serde::{Deserialize, Serialize};

/// Recommended minimum number of input channels and output buses.
pub const MIN_MIXER_CHANNELS: usize = 10;

/// The version written by [`MixerSnapshot::new`].
pub const MIXER_SNAPSHOT_VERSION: u32 = 1;

/// One stereo frame (left, right).
pub type StereoFrame = [f32; 2];

/// Identifier of an input channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InputId(pub u32);

/// Identifier of a DCA group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupId(pub u32);

/// Identifier of an output bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BusId(pub u32);

/// Tap position of the solo monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoloMode {
    #[default]
    Off,
    /// Pre-Fader Listen: the signal before the fader and the pan.
    Pfl,
    /// After-Fader Listen: the signal after the fader and the pan.
    Afl,
}

/// Tap position of a send to an output bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendTap {
    PreFader,
    #[default]
    PostFader,
}

/// A send from an input to one output bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusSendConfig {
    pub bus_id: BusId,
    pub level_db: f32,
    pub tap: SendTap,
}

/// Settings of an input channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputChannelConfig {
    pub id: InputId,
    pub name: String,
    pub gain_db: f32,
    pub enabled: bool,
    pub muted: bool,
    pub solo: SoloMode,
    pub phase_invert: bool,
    pub delay_ms: f32,
    pub conversion_bypass: bool,
    #[serde(default, skip_serializing_if = "InputChannelMode::is_default")]
    pub channel_mode: InputChannelMode,
    /// Linear stereo balance position (-100.0 is hard left `(1.0, 0.0)`,
    /// 0.0 is center `(1.0, 1.0)`, +100.0 is hard right `(0.0, 1.0)`).
    pub pan: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<GroupId>,
    /// Sends keyed by bus. Stored in the plain text as an array of tables.
    #[serde(default, with = "sends_as_array")]
    pub sends: BTreeMap<BusId, BusSendConfig>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// An OBS-style collapsible DCA group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DcaGroupConfig {
    pub id: GroupId,
    pub name: String,
    pub collapsed: bool,
    pub enabled: bool,
    pub muted: bool,
    pub solo: bool,
    pub master_gain_db: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub monitor: bool,
}

/// Settings of an output bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputBusConfig {
    pub id: BusId,
    pub name: String,
    pub master_gain_db: f32,
    pub muted: bool,
    /// Whether the bus is heard on the monitor output while no solo is active.
    pub monitor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<GroupId>,
}

/// The whole mixer state, stored and restored as plain text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerSnapshot {
    pub version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_device: Option<String>,
    #[serde(default)]
    pub inputs: Vec<InputChannelConfig>,
    #[serde(default)]
    pub groups: Vec<DcaGroupConfig>,
    #[serde(default)]
    pub buses: Vec<OutputBusConfig>,
}

/// Errors of snapshot validation and mixer processing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MixerError {
    DuplicateInputId(InputId),
    DuplicateGroupId(GroupId),
    DuplicateBusId(BusId),
    TooManyDevices {
        collection: crate::config::Collection,
        count: usize,
        max: usize,
    },
    UnknownGroupReference {
        input_id: InputId,
        group_id: GroupId,
    },
    UnknownBusReference {
        input_id: InputId,
        bus_id: BusId,
    },
    UnknownBusGroupReference {
        bus_id: BusId,
        group_id: GroupId,
    },
    InvalidSampleRate(u32),
    InvalidDelayMs(String),
    SerializationError(String),
}

impl fmt::Display for MixerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MixerError::DuplicateInputId(id) => write!(f, "duplicate input id {}", id.0),
            MixerError::DuplicateGroupId(id) => write!(f, "duplicate group id {}", id.0),
            MixerError::DuplicateBusId(id) => write!(f, "duplicate bus id {}", id.0),
            MixerError::TooManyDevices {
                collection,
                count,
                max,
            } => write!(
                f,
                "`{collection}` has {count} entries, exceeding the maximum of {max}"
            ),
            MixerError::UnknownGroupReference { input_id, group_id } => write!(
                f,
                "input {} refers to unknown group {}",
                input_id.0, group_id.0
            ),
            MixerError::UnknownBusReference { input_id, bus_id } => {
                write!(f, "input {} sends to unknown bus {}", input_id.0, bus_id.0)
            }
            MixerError::UnknownBusGroupReference { bus_id, group_id } => {
                write!(f, "bus {} refers to unknown group {}", bus_id.0, group_id.0)
            }
            MixerError::InvalidSampleRate(rate) => write!(f, "invalid sample rate {rate}"),
            MixerError::InvalidDelayMs(detail) => write!(f, "invalid delay: {detail}"),
            MixerError::SerializationError(detail) => {
                write!(f, "snapshot serialization failed: {detail}")
            }
        }
    }
}

impl std::error::Error for MixerError {}

impl MixerSnapshot {
    /// Creates an empty snapshot with the current version.
    pub fn new(name: impl Into<String>) -> Self {
        MixerSnapshot {
            version: MIXER_SNAPSHOT_VERSION,
            name: name.into(),
            monitor_device: None,
            inputs: Vec::new(),
            groups: Vec::new(),
            buses: Vec::new(),
        }
    }
}

impl InputChannelConfig {
    /// Creates an enabled, unmuted, centered input at unity gain without sends.
    pub fn new(id: InputId, name: impl Into<String>) -> Self {
        InputChannelConfig {
            id,
            name: name.into(),
            gain_db: 0.0,
            enabled: true,
            muted: false,
            solo: SoloMode::Off,
            phase_invert: false,
            delay_ms: 0.0,
            conversion_bypass: false,
            channel_mode: InputChannelMode::Stereo,
            pan: 0.0,
            group_id: None,
            sends: BTreeMap::new(),
        }
    }
}

impl DcaGroupConfig {
    /// Creates an expanded, enabled, unmuted group at unity gain.
    pub fn new(id: GroupId, name: impl Into<String>) -> Self {
        DcaGroupConfig {
            id,
            name: name.into(),
            collapsed: false,
            enabled: true,
            muted: false,
            solo: false,
            master_gain_db: 0.0,
            monitor: false,
        }
    }
}

impl OutputBusConfig {
    /// Creates an unmuted bus at unity gain that is not monitored.
    pub fn new(id: BusId, name: impl Into<String>) -> Self {
        OutputBusConfig {
            id,
            name: name.into(),
            master_gain_db: 0.0,
            muted: false,
            monitor: false,
            group_id: None,
        }
    }
}

/// Stores `BTreeMap<BusId, BusSendConfig>` as an array of tables, because
/// TOML keys must be strings. The map key is taken from `bus_id`.
mod sends_as_array {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{BusId, BusSendConfig};

    pub fn serialize<S: Serializer>(
        sends: &BTreeMap<BusId, BusSendConfig>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let list: Vec<&BusSendConfig> = sends.values().collect();
        list.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<BusId, BusSendConfig>, D::Error> {
        let list = Vec::<BusSendConfig>::deserialize(deserializer)?;
        list.into_iter()
            .try_fold(BTreeMap::new(), |mut map, send| {
                let bus_id = send.bus_id;
                match map.insert(bus_id, send) {
                    None => Ok(map),
                    Some(_) => Err(bus_id),
                }
            })
            .map_err(|bus_id| {
                serde::de::Error::custom(format!("duplicate send to bus {}", bus_id.0))
            })
    }
}
