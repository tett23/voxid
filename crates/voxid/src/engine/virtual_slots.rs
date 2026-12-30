//! Which shared memory slot each virtual device has
//! (docs/adr/0288-pin-virtual-device-shared-memory-slots.md).
//!
//! The backend that publishes the devices and the I/O driver that moves their sound both take the
//! slot from here. A device keeps its slot until another one needs it after all others ran out.

#[cfg(feature = "fs")]
mod file;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::backend::{DeviceDirection, SHM_ARENA_INPUT_SLOTS, SHM_ARENA_OUTPUT_SLOTS};
use crate::config::{InputSourceKind, OutputTargetKind, VoxidConfig};

#[cfg(feature = "fs")]
pub use file::{VirtualSlotFile, read_virtual_slots, virtual_slots_path};

/// Slots of virtual devices by their direction and configuration ID, as an index of the arena
/// (`0..SHM_ARENA_TOTAL_SLOTS`, the inputs first).
pub type VirtualSlotMap = BTreeMap<(DeviceDirection, String), usize>;

const FILE_VERSION: i64 = 1;

/// The slot of each virtual device that there is, and of those that there were.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VirtualSlotTable {
    inputs: Vec<SlotRecord>,
    outputs: Vec<SlotRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SlotRecord {
    id: String,
    /// Number within the direction.
    slot: u8,
    /// `None` while the device is in the configuration. The lower, the earlier it left.
    released: Option<u64>,
}

impl VirtualSlotTable {
    /// Gives a slot to each virtual device of `config`, and returns those slots. Devices beyond
    /// the number of slots are not in there.
    pub fn assign(&mut self, config: &VoxidConfig) -> VirtualSlotMap {
        let inputs: BTreeSet<&str> = config
            .inputs
            .iter()
            .filter(|input| input.source_kind == InputSourceKind::Virtual)
            .map(|input| input.id.as_str())
            .collect();
        let outputs: BTreeSet<&str> = config
            .outputs
            .iter()
            .filter(|output| output.target_kind == OutputTargetKind::Virtual)
            .map(|output| output.id.as_str())
            .collect();
        let mut next_release = self
            .inputs
            .iter()
            .chain(&self.outputs)
            .filter_map(|record| record.released)
            .max()
            .map_or(1, |last| last.saturating_add(1));
        // Before any new device looks for a slot, so that it cannot take one that is wanted again.
        mark_released(&mut self.inputs, &inputs, &mut next_release);
        mark_released(&mut self.outputs, &outputs, &mut next_release);

        let mut slots = VirtualSlotMap::new();
        for (direction, records, ids) in [
            (DeviceDirection::Input, &mut self.inputs, inputs),
            (DeviceDirection::Output, &mut self.outputs, outputs),
        ] {
            let first = first_slot(direction);
            slots.extend(ids.into_iter().filter_map(|id| {
                let slot = take_slot(records, id, slot_count(direction))?;
                Some(((direction, id.to_string()), first + usize::from(slot)))
            }));
        }
        slots
    }

    /// Text of `virtual-slots.toml`.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        let records = |records: &[SlotRecord]| {
            records
                .iter()
                .map(|record| FileRecord {
                    id: record.id.clone(),
                    slot: i64::from(record.slot),
                    released: record.released.and_then(|order| i64::try_from(order).ok()),
                })
                .collect()
        };
        toml::to_string(&SlotFile {
            version: FILE_VERSION,
            input: records(&self.inputs),
            output: records(&self.outputs),
        })
    }

    /// Reads what [`Self::to_toml`] wrote.
    #[must_use]
    pub fn from_toml(text: &str) -> ParsedSlots {
        let table: toml::Table = match text.parse() {
            Ok(table) => table,
            Err(err) => return ParsedSlots::Unreadable(err.to_string()),
        };
        if let Some(version) = table.get("version").and_then(toml::Value::as_integer)
            && version != FILE_VERSION
        {
            return ParsedSlots::OtherVersion(version);
        }
        let file: SlotFile = match table.try_into() {
            Ok(file) => file,
            Err(err) => return ParsedSlots::Unreadable(err.to_string()),
        };
        let mut dropped = Vec::new();
        let table = Self {
            inputs: valid_records(file.input, DeviceDirection::Input, &mut dropped),
            outputs: valid_records(file.output, DeviceDirection::Output, &mut dropped),
        };
        ParsedSlots::Read { table, dropped }
    }
}

/// What `virtual-slots.toml` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedSlots {
    Read {
        table: VirtualSlotTable,
        /// Why each record that is not in `table` was left out.
        dropped: Vec<String>,
    },
    /// Another version of voxid wrote it.
    OtherVersion(i64),
    Unreadable(String),
}

const fn first_slot(direction: DeviceDirection) -> usize {
    match direction {
        DeviceDirection::Input => 0,
        DeviceDirection::Output => SHM_ARENA_INPUT_SLOTS,
    }
}

const fn slot_count(direction: DeviceDirection) -> u8 {
    match direction {
        DeviceDirection::Input => SHM_ARENA_INPUT_SLOTS as u8,
        DeviceDirection::Output => SHM_ARENA_OUTPUT_SLOTS as u8,
    }
}

/// Marks the records of the devices that left, and clears the mark of those that are back.
fn mark_released(records: &mut [SlotRecord], ids: &BTreeSet<&str>, next_release: &mut u64) {
    for record in records {
        if ids.contains(record.id.as_str()) {
            record.released = None;
        } else if record.released.is_none() {
            record.released = Some(*next_release);
            *next_release = next_release.saturating_add(1);
        }
    }
}

fn take_slot(records: &mut Vec<SlotRecord>, id: &str, count: u8) -> Option<u8> {
    if let Some(record) = records.iter().find(|record| record.id == id) {
        return Some(record.slot);
    }
    let never_used = (0..count).find(|slot| records.iter().all(|record| record.slot != *slot));
    let slot = never_used.or_else(|| {
        let (index, _) = records
            .iter()
            .enumerate()
            .filter_map(|(index, record)| Some((index, (record.released?, record.slot))))
            .min_by_key(|(_, order)| *order)?;
        Some(records.remove(index).slot)
    })?;
    records.push(SlotRecord {
        id: id.to_string(),
        slot,
        released: None,
    });
    Some(slot)
}

#[derive(Serialize, Deserialize)]
struct SlotFile {
    version: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    input: Vec<FileRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    output: Vec<FileRecord>,
}

#[derive(Serialize, Deserialize)]
struct FileRecord {
    id: String,
    slot: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    released: Option<i64>,
}

fn valid_records(
    records: Vec<FileRecord>,
    direction: DeviceDirection,
    dropped: &mut Vec<String>,
) -> Vec<SlotRecord> {
    let mut valid: Vec<SlotRecord> = Vec::new();
    for FileRecord { id, slot, released } in records {
        let in_range = u8::try_from(slot)
            .ok()
            .filter(|slot| *slot < slot_count(direction));
        let fault = match in_range {
            None => "its slot number is out of range",
            Some(slot) if valid.iter().any(|other| other.slot == slot) => {
                "an earlier record has its slot"
            }
            Some(_) if valid.iter().any(|other| other.id == id) => "an earlier record has its ID",
            Some(slot) => {
                valid.push(SlotRecord {
                    id,
                    slot,
                    // A negative number is not from us; it only decides who loses its slot first.
                    released: released.map(|order| u64::try_from(order).unwrap_or(0)),
                });
                continue;
            }
        };
        dropped.push(format!("{direction:?} `{id}` slot {slot}: {fault}"));
    }
    valid
}
