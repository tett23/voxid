use super::*;
use crate::backend::SHM_ARENA_TOTAL_SLOTS;
use crate::config::{InputDevice, OutputDevice};

fn outputs(ids: &[&str]) -> VoxidConfig {
    let outputs = ids.iter().map(|id| {
        let mut output = OutputDevice::new(*id, *id);
        output.target_kind = OutputTargetKind::Virtual;
        output
    });
    VoxidConfig {
        outputs: outputs.collect(),
        ..Default::default()
    }
}

/// Slot numbers within the outputs.
fn assign(table: &mut VirtualSlotTable, ids: &[&str]) -> BTreeMap<String, usize> {
    table
        .assign(&outputs(ids))
        .into_iter()
        .map(|((_, id), slot)| (id, slot - SHM_ARENA_INPUT_SLOTS))
        .collect()
}

fn slots(expected: &[(&str, usize)]) -> BTreeMap<String, usize> {
    expected
        .iter()
        .map(|(id, slot)| ((*id).to_string(), *slot))
        .collect()
}

#[test]
fn adr0288_i2_i4_only_virtual_devices_get_slots_in_the_order_of_their_ids() {
    let mut config = outputs(&["out-2", "out-10", "speaker"]);
    config.outputs[2].target_kind = OutputTargetKind::PhysicalDevice;
    let mut mic = InputDevice::new("mic", "Mic");
    mic.source_kind = InputSourceKind::PhysicalDevice;
    let mut source = InputDevice::new("out-2", "the ID of an output");
    source.source_kind = InputSourceKind::Virtual;
    config.inputs = vec![mic, source];

    let map = VirtualSlotTable::default().assign(&config);
    let output = |id: &str| map.get(&(DeviceDirection::Output, id.to_string())).copied();
    assert_eq!(output("out-10"), Some(SHM_ARENA_INPUT_SLOTS));
    assert_eq!(output("out-2"), Some(SHM_ARENA_INPUT_SLOTS + 1));
    assert_eq!(
        map.get(&(DeviceDirection::Input, "out-2".to_string())),
        Some(&0)
    );
    assert_eq!(map.len(), 3);
}

#[test]
fn adr0288_i4_i5_replacing_all_devices_at_once_uses_new_slots() {
    let mut table = VirtualSlotTable::default();
    assign(&mut table, &["a", "b"]);
    assert_eq!(
        assign(&mut table, &["c", "d"]),
        slots(&[("c", 2), ("d", 3)])
    );
    assert_eq!(assign(&mut table, &["b"]), slots(&[("b", 1)]));
}

#[test]
fn adr0288_i4_i5_the_device_that_left_first_loses_its_slot() {
    let ids: Vec<String> = (0..32).map(|n| format!("out-{n:02}")).collect();
    let mut all: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut table = VirtualSlotTable::default();
    assign(&mut table, &all);
    all.retain(|id| *id != "out-20");
    assign(&mut table, &all);
    all.retain(|id| *id != "out-05");
    assign(&mut table, &all);

    all.push("x");
    assert_eq!(assign(&mut table, &all)["x"], 20);
    all.push("y");
    assert_eq!(assign(&mut table, &all)["y"], 5);
    all.push("z");
    let with_z = assign(&mut table, &all);
    assert_eq!(with_z.len(), 32);
    assert!(!with_z.contains_key("z"));
}

#[test]
fn adr0288_i4_a_returning_device_keeps_its_slot_from_a_new_one() {
    let ids: Vec<String> = (0..32).map(|n| format!("out-{n:02}")).collect();
    let all: Vec<&str> = ids.iter().map(String::as_str).collect();
    let without = |gone: &[&str]| -> Vec<&str> {
        let is_kept = |id: &&str| !gone.contains(id);
        all.iter().copied().filter(is_kept).collect()
    };
    let mut table = VirtualSlotTable::default();
    assign(&mut table, &all);
    assign(&mut table, &without(&["out-05"]));
    assign(&mut table, &without(&["out-05", "out-20"]));

    let mut next = without(&["out-20"]);
    next.push("new");
    let slots = assign(&mut table, &next);
    assert_eq!((slots["out-05"], slots["new"]), (5, 20));
}

/// Changes the set of virtual inputs and outputs over and over, and looks at every step.
#[test]
fn adr0288_i2_i4_i5_hold_over_random_additions_and_removals() {
    for seed in 1..=20_u64 {
        let mut state = seed;
        // xorshift64
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        let mut table = VirtualSlotTable::default();
        let mut present: [BTreeSet<usize>; 2] = Default::default();
        let mut before = VirtualSlotMap::new();
        for step in 0..300 {
            for ids in &mut present {
                for _ in 0..=random(6) {
                    let id = random(48);
                    // Grows for a while and shrinks for a while, over the 32 slots and back.
                    if (step / 40) % 2 == 0 || random(4) == 0 {
                        ids.insert(id);
                    } else {
                        ids.remove(&id);
                    }
                }
            }
            let mut config = VoxidConfig::default();
            for n in &present[0] {
                let mut input = InputDevice::new(format!("d-{n}"), "");
                input.source_kind = InputSourceKind::Virtual;
                config.inputs.push(input);
            }
            for n in &present[1] {
                let mut output = OutputDevice::new(format!("d-{n}"), "");
                output.target_kind = OutputTargetKind::Virtual;
                config.outputs.push(output);
            }
            let earlier = table.clone();
            let after = table.assign(&config);
            let context = format!("seed {seed} step {step}");

            for (device, slot) in &before {
                let is_kept = present[usize::from(device.0 == DeviceDirection::Output)]
                    .iter()
                    .any(|n| format!("d-{n}") == device.1);
                if is_kept {
                    assert_eq!(after.get(device), Some(slot), "I2 {context} {device:?}");
                }
            }
            for ((direction, id), slot) in &after {
                let (records, first) = match direction {
                    DeviceDirection::Input => (&earlier.inputs, 0),
                    DeviceDirection::Output => (&earlier.outputs, SHM_ARENA_INPUT_SLOTS),
                };
                if let Some(record) = records.iter().find(|record| record.id == *id) {
                    assert_eq!(first + usize::from(record.slot), *slot, "{context} {id}");
                }
            }
            let used: BTreeSet<usize> = after.values().copied().collect();
            assert_eq!(used.len(), after.len(), "I5 {context}");
            assert!(used.iter().all(|slot| *slot < SHM_ARENA_TOTAL_SLOTS));
            for (direction, old, new, wanted) in [
                (
                    DeviceDirection::Input,
                    &earlier.inputs,
                    &table.inputs,
                    &present[0],
                ),
                (
                    DeviceDirection::Output,
                    &earlier.outputs,
                    &table.outputs,
                    &present[1],
                ),
            ] {
                let given = after.keys().filter(|(dir, _)| *dir == direction).count();
                assert_eq!(given, wanted.len().min(32), "{context}");
                let distinct: BTreeSet<u8> = new.iter().map(|record| record.slot).collect();
                assert_eq!(distinct.len(), new.len(), "I5 {context}");
                let is_forgotten = old
                    .iter()
                    .any(|record| new.iter().all(|other| other.id != record.id));
                assert!(!is_forgotten || new.len() == 32, "I4 {context}");
            }
            before = after;
        }
    }
}

#[test]
fn adr0288_i3_text_keeps_the_slots_and_the_order_of_removal() {
    let mut table = VirtualSlotTable::default();
    assign(&mut table, &["a", "b", "c"]);
    assign(&mut table, &["b"]);
    let text = table.to_toml().unwrap();
    assert_eq!(
        VirtualSlotTable::from_toml(&text),
        ParsedSlots::Read {
            table,
            dropped: Vec::new()
        }
    );
    assert_eq!(
        text,
        "version = 1\n\n[[output]]\nid = \"a\"\nslot = 0\nreleased = 1\n\n\
         [[output]]\nid = \"b\"\nslot = 1\n\n\
         [[output]]\nid = \"c\"\nslot = 2\nreleased = 2\n"
    );
}

#[test]
fn adr0288_i5_i8_records_that_do_not_fit_are_left_out() {
    let text = "version = 1
        output = [
            { id = \"a\", slot = 1 },
            { id = \"b\", slot = 1 },
            { id = \"a\", slot = 2 },
            { id = \"c\", slot = 32 },
            { id = \"d\", slot = -1 },
            { id = \"e\", slot = 31, released = 7 },
        ]
        input = [{ id = \"a\", slot = 1 }]";
    let ParsedSlots::Read { mut table, dropped } = VirtualSlotTable::from_toml(text) else {
        panic!("unreadable");
    };
    assert_eq!(dropped.len(), 4, "{dropped:?}");
    assert_eq!(
        assign(&mut table, &["a", "b", "c", "d", "e"]),
        slots(&[("a", 1), ("b", 0), ("c", 2), ("d", 3), ("e", 31)])
    );
}

#[test]
fn adr0288_i8_text_of_another_kind_is_told_apart() {
    assert_eq!(
        VirtualSlotTable::from_toml("version = 2\noutput = 3"),
        ParsedSlots::OtherVersion(2)
    );
    for text in [
        "",
        "not TOML [",
        "version = 1\noutput = 3",
        "version = \"1\"",
    ] {
        assert!(
            matches!(
                VirtualSlotTable::from_toml(text),
                ParsedSlots::Unreadable(_)
            ),
            "{text:?}"
        );
    }
}

#[cfg(feature = "fs")]
mod file {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct Dir(PathBuf);

    impl Dir {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("vx288f-{test}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn config(&self) -> PathBuf {
            self.0.join("config.toml")
        }

        fn text(&self) -> Option<String> {
            fs::read_to_string(virtual_slots_path(&self.config())).ok()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn adr0288_i3_a_new_file_appears_with_the_first_device() {
        let dir = Dir::new("new");
        let (mut file, mut table, warnings) = VirtualSlotFile::open(&dir.config());
        assert!(warnings.is_empty());
        file.save_if_changed(&table).unwrap();
        assert_eq!(dir.text(), None);
        assign(&mut table, &["a", "b"]);
        assign(&mut table, &["b"]);
        file.save_if_changed(&table).unwrap();
        let (_, read, warnings) = VirtualSlotFile::open(&dir.config());
        assert_eq!((read, warnings), (table.clone(), Vec::new()));
        assert_eq!(read_virtual_slots(&dir.config()), (table, Vec::new()));
    }

    #[test]
    fn adr0288_i5_i8_a_record_that_does_not_fit_is_gone_after_the_next_save() {
        let dir = Dir::new("overlap");
        let text = "version = 1\noutput = [{ id = \"a\", slot = 0 }, { id = \"b\", slot = 0 }]";
        fs::write(virtual_slots_path(&dir.config()), text).unwrap();
        let (mut file, table, warnings) = VirtualSlotFile::open(&dir.config());
        assert_eq!(warnings.len(), 1);
        file.save_if_changed(&table).unwrap();
        assert!(VirtualSlotFile::open(&dir.config()).2.is_empty());
    }

    #[test]
    fn adr0288_i8_unreadable_file_is_kept_aside_and_replaced() {
        let dir = Dir::new("unreadable");
        let path = virtual_slots_path(&dir.config());
        let aside = dir.0.join("virtual-slots.toml.invalid");
        fs::write(&aside, "older").unwrap();
        fs::write(&path, "not TOML [").unwrap();

        assert_eq!(read_virtual_slots(&dir.config()).1.len(), 1);
        assert!(path.exists(), "only the daemon renames it");

        let (mut file, mut table, warnings) = VirtualSlotFile::open(&dir.config());
        assert_eq!(warnings.len(), 1);
        assert_eq!(table, VirtualSlotTable::default());
        assert_eq!(fs::read_to_string(&aside).unwrap(), "not TOML [");
        assign(&mut table, &["a"]);
        file.save_if_changed(&table).unwrap();
        assert_eq!(VirtualSlotFile::open(&dir.config()).1, table);
    }

    #[test]
    fn adr0288_i8_text_that_is_not_utf8_is_kept_aside() {
        let dir = Dir::new("not-utf8");
        fs::write(virtual_slots_path(&dir.config()), [0xff, 0xfe]).unwrap();
        assert_eq!(VirtualSlotFile::open(&dir.config()).2.len(), 1);
        let aside = dir.0.join("virtual-slots.toml.invalid");
        assert_eq!(fs::read(aside).unwrap(), [0xff, 0xfe]);
    }

    #[test]
    fn adr0288_i8_a_failed_read_leaves_the_file_alone() {
        let dir = Dir::new("failed-read");
        let path = virtual_slots_path(&dir.config());
        // Reading a directory fails on every OS, and for every user.
        fs::create_dir(&path).unwrap();
        let (mut file, mut table, warnings) = VirtualSlotFile::open(&dir.config());
        assert_eq!(warnings.len(), 1);
        assert!(path.is_dir(), "it was renamed: {warnings:?}");
        assert_eq!(assign(&mut table, &["a"]), slots(&[("a", 0)]));
        file.save_if_changed(&table).unwrap();
        assert!(path.is_dir());
    }

    #[test]
    fn adr0288_i8_file_of_another_version_is_never_written() {
        let dir = Dir::new("version");
        let text = "version = 2\nslots = \"in another form\"\n";
        fs::write(virtual_slots_path(&dir.config()), text).unwrap();
        let (mut file, mut table, warnings) = VirtualSlotFile::open(&dir.config());
        assert_eq!(warnings.len(), 1);
        assert_eq!(assign(&mut table, &["a"]), slots(&[("a", 0)]));
        file.save_if_changed(&table).unwrap();
        assert_eq!(dir.text().as_deref(), Some(text));
    }

    #[test]
    fn adr0288_i8_a_failed_write_is_reported_once_and_tried_again_after_a_change() {
        let dir = Dir::new("no-directory");
        let (mut file, mut table, _) = VirtualSlotFile::open(&dir.config());
        fs::remove_dir_all(&dir.0).unwrap();
        assign(&mut table, &["a"]);
        assert!(file.save_if_changed(&table).is_err());
        assert!(file.save_if_changed(&table).is_ok());
        fs::create_dir_all(&dir.0).unwrap();
        assign(&mut table, &["a", "b"]);
        file.save_if_changed(&table).unwrap();
        assert_eq!(VirtualSlotFile::open(&dir.config()).1, table);
    }
}
