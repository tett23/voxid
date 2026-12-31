//! Three-way merge of unsaved edits into an externally changed configuration (root ADR 0241).
//!
//! The merge compares TOML values, not named fields, so a new field needs no change here.

use std::collections::{BTreeSet, HashSet};

use serde::Deserialize;
use toml::{Table, Value};

use crate::config::{ConfigProfile, TomlError, VoxidConfig, merge_config_profile};

mod changes;

pub use changes::ChangedValues;

/// Fields that identify a table in an array; the first set that a table has in full applies.
const ELEMENT_KEYS: [&[&str]; 5] = [
    &["id"],
    &["input_id", "output_id"],
    &["from", "to"],
    &["scene_name"],
    &["path"],
];

/// Result of [`merge_unsaved`].
#[derive(Debug, Clone, PartialEq)]
pub struct MergeOutcome {
    pub config: VoxidConfig,
    /// Top-level keys put back to `theirs` because the merged value did not validate.
    pub dropped_keys: Vec<String>,
}

impl MergeOutcome {
    const fn complete(config: VoxidConfig) -> Self {
        Self {
            config,
            dropped_keys: Vec::new(),
        }
    }
}

/// Puts the items of `ours` that differ from `base` on top of `theirs`.
///
/// `theirs` must be valid; the result then is valid too. An element that either side removed
/// stays removed. When `theirs` switched the configuration profile, everything that a profile
/// holds comes from `theirs`.
pub fn merge_unsaved(
    base: &VoxidConfig,
    ours: &VoxidConfig,
    theirs: &VoxidConfig,
) -> Result<MergeOutcome, TomlError> {
    let base = base.normalized();
    let theirs = theirs.normalized();
    // When `ours` is in that profile too, its edits were made there and stay.
    let theirs_switched_profile = theirs.active_config_profile != base.active_config_profile
        && theirs.active_config_profile != ours.active_config_profile;
    let ours = if theirs_switched_profile {
        with_profile_of(ours, &theirs).normalized()
    } else {
        ours.normalized()
    };
    if ours == base || ours == theirs {
        return Ok(MergeOutcome::complete(theirs));
    }
    if theirs == base && ours.validate().is_ok() {
        return Ok(MergeOutcome::complete(ours));
    }

    let [base_table, ours_table, theirs_table] = comparable_tables([&base, &ours, &theirs])?;
    let merged = merge_tables(&base_table, &ours_table, &theirs_table);
    if let Some(config) = to_valid_config(&merged) {
        return Ok(MergeOutcome::complete(config));
    }
    Ok(merge_valid_keys(theirs, theirs_table, &merged))
}

/// `config` with everything that a configuration profile holds taken from `source`.
pub fn with_profile_of(config: &VoxidConfig, source: &VoxidConfig) -> VoxidConfig {
    let profile = ConfigProfile::from_config("", "", None, true, source);
    VoxidConfig {
        active_config_profile: source.active_config_profile.clone(),
        ..merge_config_profile(config, &profile)
    }
}

/// Applies the changed top-level keys of `merged` to `theirs` in name order, and keeps those
/// that leave the configuration valid.
fn merge_valid_keys(theirs: VoxidConfig, theirs_table: Table, merged: &Table) -> MergeOutcome {
    let changed: Vec<&String> = union_keys(merged, &theirs_table)
        .into_iter()
        .filter(|key| merged.get(*key) != theirs_table.get(*key))
        .collect();
    let mut accepted = theirs_table.clone();
    let mut outcome = MergeOutcome::complete(theirs);
    for key in changed {
        let mut candidate = accepted.clone();
        match merged.get(key) {
            Some(value) => candidate.insert(key.clone(), value.clone()),
            None => candidate.remove(key),
        };
        match to_valid_config(&candidate) {
            Some(config) => {
                accepted = candidate;
                outcome.config = config;
            }
            None => outcome.dropped_keys.push(key.clone()),
        }
    }
    outcome
}

fn to_table(config: &VoxidConfig) -> Result<Table, TomlError> {
    Table::try_from(config).map_err(|e| TomlError(e.to_string()))
}

fn to_config(table: &Table) -> Option<VoxidConfig> {
    let config = VoxidConfig::deserialize(table.clone()).ok()?;
    Some(config.normalized())
}

fn to_valid_config(table: &Table) -> Option<VoxidConfig> {
    to_config(table).filter(|config| config.validate().is_ok())
}

/// The normalized `configs` as tables. A top-level table that only one of them omits because it
/// is empty (`foley_loops`) is put back, so that its elements are still compared one by one.
fn comparable_tables(configs: [&VoxidConfig; 3]) -> Result<[Table; 3], TomlError> {
    let mut tables = [
        to_table(configs[0])?,
        to_table(configs[1])?,
        to_table(configs[2])?,
    ];
    let table_keys: BTreeSet<String> = tables
        .iter()
        .flatten()
        .filter(|(_, value)| value.is_table())
        .map(|(key, _)| key.clone())
        .collect();
    for (config, table) in configs.into_iter().zip(&mut tables) {
        for key in &table_keys {
            if table.contains_key(key) {
                continue;
            }
            let mut filled = table.clone();
            filled.insert(key.clone(), Value::Table(Table::new()));
            if to_config(&filled).as_ref() == Some(config) {
                *table = filled;
            }
        }
    }
    Ok(tables)
}

/// Keys of both tables in name order.
fn union_keys<'a>(a: &'a Table, b: &'a Table) -> Vec<&'a String> {
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn merge_tables(base: &Table, ours: &Table, theirs: &Table) -> Table {
    union_keys(ours, theirs)
        .into_iter()
        .filter_map(|key| {
            merge_values(base.get(key), ours.get(key), theirs.get(key))
                .map(|value| (key.clone(), value))
        })
        .collect()
}

/// Merges the value of one key. `None` means that the key is absent.
fn merge_values(
    base: Option<&Value>,
    ours: Option<&Value>,
    theirs: Option<&Value>,
) -> Option<Value> {
    if ours == base {
        return theirs.cloned();
    }
    if theirs == base {
        return ours.cloned();
    }
    let merged = match (ours, theirs) {
        // A tagged table is one item, so that `kind` and `id` never come from different sides.
        (Some(Value::Table(ours)), Some(Value::Table(theirs)))
            if !ours.contains_key("kind") && !theirs.contains_key("kind") =>
        {
            Some(Value::Table(merge_tables(
                base.and_then(Value::as_table).unwrap_or(&Table::new()),
                ours,
                theirs,
            )))
        }
        (Some(Value::Array(_)), _) | (_, Some(Value::Array(_))) => {
            merge_arrays(elements(base), elements(ours), elements(theirs)).map(Value::Array)
        }
        _ => None,
    };
    merged.or_else(|| ours.cloned())
}

/// Elements of an array. Empty arrays may be omitted from the TOML, so an absent one is empty.
fn elements(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// An array whose elements can be told apart.
struct Keyed<'a> {
    keys: Vec<String>,
    values: &'a [Value],
}

impl<'a> Keyed<'a> {
    /// `None` when an element has no key or two elements share one.
    fn new(values: &'a [Value]) -> Option<Self> {
        let keys: Vec<String> = values.iter().map(element_key).collect::<Option<_>>()?;
        let unique = keys.iter().collect::<HashSet<_>>().len() == keys.len();
        unique.then_some(Self { keys, values })
    }

    fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|k| k == key)
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        let index = self.keys.iter().position(|k| k == key)?;
        self.values.get(index)
    }

    /// Keys that `other` has too, in the order of `self`.
    fn keys_in<'s>(&'s self, other: &Self) -> Vec<&'s str> {
        self.keys
            .iter()
            .map(String::as_str)
            .filter(|k| other.contains(k))
            .collect()
    }

    /// Whether the elements that both have are in a different order.
    fn reorders(&self, other: &Self) -> bool {
        self.keys_in(other) != other.keys_in(self)
    }
}

fn element_key(element: &Value) -> Option<String> {
    match element {
        Value::String(text) => Some(text.clone()),
        Value::Table(table) => ELEMENT_KEYS.iter().find_map(|names| {
            let values: Option<Vec<&Value>> = names.iter().map(|name| table.get(*name)).collect();
            values.map(|values| format!("{names:?}{values:?}"))
        }),
        _ => None,
    }
}

/// Merges arrays element by element, or returns `None` when the array is a single item.
fn merge_arrays(base: &[Value], ours: &[Value], theirs: &[Value]) -> Option<Vec<Value>> {
    let (base, ours, theirs) = (Keyed::new(base)?, Keyed::new(ours)?, Keyed::new(theirs)?);
    let survives = |key: &str| !base.contains(key) || (ours.contains(key) && theirs.contains(key));
    let order = merge_order(&base, &ours, &theirs);
    Some(
        order
            .into_iter()
            .filter(|key| survives(key))
            .filter_map(|key| merge_elements(base.get(key), ours.get(key), theirs.get(key)))
            .collect(),
    )
}

fn merge_elements(
    base: Option<&Value>,
    ours: Option<&Value>,
    theirs: Option<&Value>,
) -> Option<Value> {
    match (ours, theirs) {
        (Some(Value::Table(ours)), Some(Value::Table(theirs))) => Some(Value::Table(merge_tables(
            base.and_then(Value::as_table).unwrap_or(&Table::new()),
            ours,
            theirs,
        ))),
        _ => ours.or(theirs).cloned(),
    }
}

/// Keys of `ours` and `theirs` in the order of the side that changed it, `ours` first. Each key
/// that this side lacks follows its predecessor on the other side.
fn merge_order<'a>(base: &Keyed, ours: &'a Keyed, theirs: &'a Keyed) -> Vec<&'a str> {
    // Elements that both sides added are in no order of `base`; `ours` decides those as well.
    let ours_decides = ours.reorders(base) || (ours.reorders(theirs) && !theirs.reorders(base));
    let (lead, other) = if ours_decides {
        (ours, theirs)
    } else {
        (theirs, ours)
    };
    let mut order: Vec<&str> = lead.keys.iter().map(String::as_str).collect();
    let mut next = 0;
    for key in &other.keys {
        match order.iter().position(|k| k == key) {
            Some(index) => next = index + 1,
            None => {
                order.insert(next, key);
                next += 1;
            }
        }
    }
    order
}
