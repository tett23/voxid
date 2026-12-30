//! `virtual-slots.toml`, which keeps the slots over a start of the daemon.

use std::io;
use std::path::{Path, PathBuf};

use super::{ParsedSlots, VirtualSlotTable};
use crate::fs::{base_dir, write_atomic};

/// Path of `virtual-slots.toml`, next to `config.toml`.
#[must_use]
pub fn virtual_slots_path(config_path: &Path) -> PathBuf {
    base_dir(config_path).join("virtual-slots.toml")
}

/// Reads the slots next to `config_path` without changing any file, for a runtime that does not
/// own them. Also returns warnings.
#[must_use]
pub fn read_virtual_slots(config_path: &Path) -> (VirtualSlotTable, Vec<String>) {
    let path = virtual_slots_path(config_path);
    match read(&path) {
        Ok(None) => (VirtualSlotTable::default(), Vec::new()),
        Ok(Some(ParsedSlots::Read { table, dropped })) => (table, dropped_warnings(&path, dropped)),
        Ok(Some(ParsedSlots::OtherVersion(version))) => (
            VirtualSlotTable::default(),
            vec![other_version_warning(&path, version)],
        ),
        Ok(Some(ParsedSlots::Unreadable(reason))) => (
            VirtualSlotTable::default(),
            vec![format!("{} is unreadable: {reason}", path.display())],
        ),
        Err(err) => (
            VirtualSlotTable::default(),
            vec![format!("{} cannot be read: {err}", path.display())],
        ),
    }
}

/// `virtual-slots.toml` as the daemon keeps it.
#[derive(Debug)]
pub struct VirtualSlotFile {
    path: PathBuf,
    is_writable: bool,
    /// The slots of the last write, also of a failed one, so that a failure is reported once.
    /// `None` when the file holds something else.
    last: Option<VirtualSlotTable>,
}

impl VirtualSlotFile {
    /// Opens the file next to `config_path`, and returns its slots and warnings. A file
    /// whose text is not that of slots is put aside.
    #[must_use]
    pub fn open(config_path: &Path) -> (Self, VirtualSlotTable, Vec<String>) {
        let path = virtual_slots_path(config_path);
        let empty = VirtualSlotTable::default();
        let (is_writable, last, table, warnings) = match read(&path) {
            Ok(None) => (true, Some(empty.clone()), empty, Vec::new()),
            Ok(Some(ParsedSlots::Read { table, dropped })) => {
                let last = dropped.is_empty().then(|| table.clone());
                (true, last, table, dropped_warnings(&path, dropped))
            }
            Ok(Some(ParsedSlots::OtherVersion(version))) => {
                let warning = other_version_warning(&path, version);
                (false, None, empty, vec![warning])
            }
            // Its slots may be fine, so it stays for the next start.
            Err(err) => {
                let warning = format!(
                    "{} cannot be read: {err}; it stays as it is, and the slots are not saved",
                    path.display()
                );
                (false, None, empty, vec![warning])
            }
            Ok(Some(ParsedSlots::Unreadable(reason))) => {
                let (is_aside, outcome) = put_aside(&path);
                let warning = format!("{} is unreadable: {reason}; {outcome}", path.display());
                (is_aside, Some(empty.clone()), empty, vec![warning])
            }
        };
        let file = Self {
            path,
            is_writable,
            last,
        };
        (file, table, warnings)
    }

    /// Writes `table` when it is not what the file holds.
    pub fn save_if_changed(&mut self, table: &VirtualSlotTable) -> io::Result<()> {
        if !self.is_writable || self.last.as_ref() == Some(table) {
            return Ok(());
        }
        self.last = Some(table.clone());
        let text = table.to_toml().map_err(io::Error::other)?;
        write_atomic(&self.path, text.as_bytes())
            .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", self.path.display())))
    }
}

/// `None` when there is no file.
fn read(path: &Path) -> io::Result<Option<ParsedSlots>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(match std::str::from_utf8(&bytes) {
            Ok(text) => VirtualSlotTable::from_toml(text),
            Err(err) => ParsedSlots::Unreadable(err.to_string()),
        })),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn put_aside(path: &Path) -> (bool, String) {
    let aside = path.with_extension("toml.invalid");
    match std::fs::rename(path, &aside) {
        Ok(()) => (true, format!("kept as {}", aside.display())),
        Err(err) => (
            false,
            format!("it cannot be renamed ({err}), so the slots are not saved"),
        ),
    }
}

fn dropped_warnings(path: &Path, dropped: Vec<String>) -> Vec<String> {
    dropped
        .into_iter()
        .map(|reason| format!("{}: left out {reason}", path.display()))
        .collect()
}

fn other_version_warning(path: &Path, version: i64) -> String {
    format!(
        "{} has version {version}; it stays as it is, and the slots are not saved",
        path.display()
    )
}
