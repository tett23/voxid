//! Snapshot validation and plain-text (TOML) conversion.

use std::collections::BTreeSet;

use super::types::{BusId, GroupId, InputId, MixerError, MixerSnapshot};

impl MixerSnapshot {
    /// Checks reference integrity and delay values.
    pub fn validate(&self) -> Result<(), MixerError> {
        if self.inputs.len() > crate::config::MAX_MIXER_INPUTS {
            return Err(MixerError::TooManyDevices {
                collection: crate::config::Collection::Inputs,
                count: self.inputs.len(),
                max: crate::config::MAX_MIXER_INPUTS,
            });
        }
        if self.buses.len() > crate::config::MAX_MIXER_OUTPUTS {
            return Err(MixerError::TooManyDevices {
                collection: crate::config::Collection::Outputs,
                count: self.buses.len(),
                max: crate::config::MAX_MIXER_OUTPUTS,
            });
        }
        let mut input_ids = BTreeSet::<InputId>::new();
        for input in &self.inputs {
            if !input_ids.insert(input.id) {
                return Err(MixerError::DuplicateInputId(input.id));
            }
        }

        let mut group_ids = BTreeSet::<GroupId>::new();
        for group in &self.groups {
            if !group_ids.insert(group.id) {
                return Err(MixerError::DuplicateGroupId(group.id));
            }
        }

        let mut bus_ids = BTreeSet::<BusId>::new();
        for bus in &self.buses {
            if !bus_ids.insert(bus.id) {
                return Err(MixerError::DuplicateBusId(bus.id));
            }
            if let Some(group_id) = bus.group_id
                && !group_ids.contains(&group_id)
            {
                return Err(MixerError::UnknownBusGroupReference {
                    bus_id: bus.id,
                    group_id,
                });
            }
        }

        for input in &self.inputs {
            if !input.delay_ms.is_finite() || input.delay_ms < 0.0 {
                return Err(MixerError::InvalidDelayMs(format!(
                    "input {} delay_ms {} must be finite and >= 0.0",
                    input.id.0, input.delay_ms
                )));
            }
            if let Some(group_id) = input.group_id
                && !group_ids.contains(&group_id)
            {
                return Err(MixerError::UnknownGroupReference {
                    input_id: input.id,
                    group_id,
                });
            }
            for (&key_bus_id, send) in &input.sends {
                if send.bus_id != key_bus_id || !bus_ids.contains(&send.bus_id) {
                    return Err(MixerError::UnknownBusReference {
                        input_id: input.id,
                        bus_id: send.bus_id,
                    });
                }
            }
        }

        Ok(())
    }

    /// Serializes the snapshot to TOML after validating it.
    pub fn to_plaintext(&self) -> Result<String, MixerError> {
        self.validate()?;
        toml::to_string(self).map_err(|err| MixerError::SerializationError(err.to_string()))
    }

    /// Parses TOML text and validates the result.
    pub fn from_plaintext(text: &str) -> Result<Self, MixerError> {
        let snapshot: Self =
            toml::from_str(text).map_err(|err| MixerError::SerializationError(err.to_string()))?;
        snapshot.validate()?;
        Ok(snapshot)
    }
}
