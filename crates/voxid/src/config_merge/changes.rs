//! The items that a series of changes left with another value, also when that is the first value
//! again (root ADR 0287).

use std::collections::BTreeMap;

use toml::{Table, Value};

use super::{
    Keyed, MergeOutcome, comparable_tables, element_key, elements, merge_valid_keys, to_table,
    to_valid_config, union_keys,
};
use crate::config::{TomlError, VoxidConfig};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Key(String),
    /// An element of an array, by its [`element_key`].
    Element(String),
    /// The keys of all elements of an array in their order.
    Order,
}

/// The last value of each item that changed. `None` stands for an item that is gone.
#[derive(Debug, Clone, Default)]
pub struct ChangedValues(BTreeMap<Vec<Step>, Option<Value>>);

impl ChangedValues {
    /// Adds what differs between `before` and `after`.
    pub fn record(&mut self, before: &VoxidConfig, after: &VoxidConfig) -> Result<(), TomlError> {
        let (before, after) = (before.normalized(), after.normalized());
        if before == after {
            return Ok(());
        }
        let [before, after, _] = comparable_tables([&before, &after, &after])?;
        self.record_tables(&[], &before, &after);
        Ok(())
    }

    /// Whether the top-level `key` changed.
    pub fn has_key(&self, key: &str) -> bool {
        let is_key = |path: &Vec<Step>| matches!(path.first(), Some(Step::Key(k)) if k == key);
        self.0.keys().any(is_key)
    }

    /// Lays the values over `config`. A change inside an element that `config` does not have is
    /// left out.
    pub fn lay_over(&self, config: &VoxidConfig) -> Result<MergeOutcome, TomlError> {
        let config = config.normalized();
        if self.0.is_empty() {
            return Ok(MergeOutcome::complete(config));
        }
        let table = to_table(&config)?;
        let mut laid = Some(Value::Table(table.clone()));
        // A path comes before those of the items in it.
        for (path, value) in &self.0 {
            put(&mut laid, path, value.as_ref());
        }
        let Some(Value::Table(laid)) = laid else {
            return Ok(MergeOutcome::complete(config));
        };
        Ok(match to_valid_config(&laid) {
            Some(config) => MergeOutcome::complete(config),
            None => merge_valid_keys(config, table, &laid),
        })
    }

    fn record_tables(&mut self, path: &[Step], before: &Table, after: &Table) {
        for key in union_keys(before, after) {
            let path = join(path, Step::Key(key.clone()));
            self.record_values(path, before.get(key), after.get(key));
        }
    }

    fn record_values(&mut self, path: Vec<Step>, before: Option<&Value>, after: Option<&Value>) {
        if before == after {
            return;
        }
        match (before, after) {
            // As in a merge, a tagged table is one item.
            (Some(Value::Table(before)), Some(Value::Table(after)))
                if !before.contains_key("kind") && !after.contains_key("kind") =>
            {
                self.record_tables(&path, before, after);
            }
            (Some(Value::Array(_)), _) | (_, Some(Value::Array(_))) => {
                match (Keyed::new(elements(before)), Keyed::new(elements(after))) {
                    (Some(before), Some(after)) => self.record_elements(&path, &before, &after),
                    _ => self.set(path, after),
                }
            }
            _ => self.set(path, after),
        }
    }

    fn record_elements(&mut self, path: &[Step], before: &Keyed<'_>, after: &Keyed<'_>) {
        for key in &before.keys {
            let path = join(path, Step::Element(key.clone()));
            self.record_values(path, before.get(key), after.get(key));
        }
        for key in after.keys.iter().filter(|key| !before.contains(key)) {
            self.set(join(path, Step::Element(key.clone())), after.get(key));
        }
        if before.keys != after.keys {
            let keys = after.keys.iter().cloned().map(Value::String).collect();
            self.set(join(path, Step::Order), Some(&Value::Array(keys)));
        }
    }

    fn set(&mut self, path: Vec<Step>, value: Option<&Value>) {
        self.0.retain(|known, _| !known.starts_with(&path));
        self.0.insert(path, value.cloned());
    }
}

fn join(path: &[Step], step: Step) -> Vec<Step> {
    let mut path = path.to_vec();
    path.push(step);
    path
}

/// Puts `value` at `path` in `target`.
fn put(target: &mut Option<Value>, path: &[Step], value: Option<&Value>) {
    let Some((step, rest)) = path.split_first() else {
        *target = value.cloned();
        return;
    };
    match step {
        Step::Key(key) => {
            // An empty table may be omitted.
            if let Value::Table(table) = target.get_or_insert_with(|| Value::Table(Table::new())) {
                let mut item = table.remove(key);
                put(&mut item, rest, value);
                if let Some(item) = item {
                    table.insert(key.clone(), item);
                }
            }
        }
        Step::Element(key) => {
            let Value::Array(items) = target.get_or_insert_with(|| Value::Array(Vec::new())) else {
                return;
            };
            let at = items
                .iter()
                .position(|item| element_key(item).as_ref() == Some(key));
            match (at, value) {
                (Some(at), _) => {
                    let mut item = Some(items.remove(at));
                    put(&mut item, rest, value);
                    if let Some(item) = item {
                        items.insert(at, item);
                    }
                }
                (None, Some(value)) if rest.is_empty() => items.push(value.clone()),
                (None, _) => {}
            }
        }
        Step::Order => {
            if let (Some(Value::Array(items)), Some(Value::Array(keys))) = (target, value) {
                put_in_order(items, keys);
            }
        }
    }
}

/// Orders the `items` that `keys` names. The others keep their places.
fn put_in_order(items: &mut [Value], keys: &[Value]) {
    let rank = |item: &Value| {
        let key = element_key(item)?;
        keys.iter().position(|k| k.as_str() == Some(key.as_str()))
    };
    let places: Vec<usize> = (0..items.len())
        .filter(|at| rank(&items[*at]).is_some())
        .collect();
    let mut named: Vec<Value> = places.iter().map(|at| items[*at].clone()).collect();
    named.sort_by_key(rank);
    for (at, item) in places.into_iter().zip(named) {
        items[at] = item;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AudioTrackConfig, InputDevice};

    fn track(id: &str) -> AudioTrackConfig {
        AudioTrackConfig {
            id: id.to_string(),
            name: id.to_string(),
            path: format!("{id}.wav"),
            playback_mode: crate::config::FoleyPlaybackMode::default(),
        }
    }

    fn config() -> VoxidConfig {
        let mut cfg = VoxidConfig::default();
        for id in ["a", "b"] {
            cfg.inputs.push(InputDevice::new(id, id));
            cfg.foley_loops.tracks.push(track(id));
        }
        cfg.normalized()
    }

    /// The values of `steps`, one change after the other, laid over `target`.
    fn laid(steps: &[fn(&mut VoxidConfig)], target: &VoxidConfig) -> VoxidConfig {
        let mut changes = ChangedValues::default();
        let mut now = config();
        for step in steps {
            let mut next = now.clone();
            step(&mut next);
            let next = next.normalized();
            changes.record(&now, &next).unwrap();
            now = next;
        }
        changes.lay_over(target).unwrap().config
    }

    #[test]
    fn adr0287_i6_a_value_that_came_back_is_kept() {
        let mut target = config();
        target.inputs[0].gain_db = -20.0;
        target.inputs[1].gain_db = -20.0;
        let result = laid(
            &[
                |cfg| cfg.inputs[0].gain_db = -3.0,
                |cfg| cfg.inputs[0].gain_db = 0.0,
            ],
            &target,
        );
        assert_eq!(result.inputs[0].gain_db, 0.0);
        assert_eq!(result.inputs[1].gain_db, -20.0);
        assert_eq!(laid(&[], &target), target);
    }

    #[test]
    fn adr0287_i6_elements_come_go_and_move() {
        let target = config();
        let added = laid(
            &[
                |cfg| cfg.inputs.push(InputDevice::new("c", "c")),
                |cfg| cfg.inputs[2].gain_db = -3.0,
            ],
            &target,
        );
        assert_eq!(added.inputs.len(), 3);
        assert_eq!(added.inputs[2].gain_db, -3.0);

        let removed = laid(
            &[|cfg| {
                cfg.inputs.remove(0);
            }],
            &target,
        );
        assert_eq!(removed.inputs.len(), 1);
        assert_eq!(removed.inputs[0].id, "b");

        // An input that the target does not have does not come back.
        let mut without_a = config();
        without_a.inputs.remove(0);
        let result = laid(&[|cfg| cfg.inputs[0].mute = true], &without_a);
        assert_eq!(result, without_a);

        let mut longer = config();
        longer.foley_loops.tracks.insert(1, track("new"));
        let moved = laid(&[|cfg| cfg.foley_loops.tracks.reverse()], &longer);
        let ids: Vec<&str> = moved.foley_loops.tracks.iter().map(|t| &*t.id).collect();
        assert_eq!(ids, ["b", "new", "a"]);

        let mut empty = config();
        empty.foley_loops.tracks.clear();
        let result = laid(&[|cfg| cfg.foley_loops.tracks.push(track("c"))], &empty);
        assert_eq!(result.foley_loops.tracks.len(), 1);
    }
}
