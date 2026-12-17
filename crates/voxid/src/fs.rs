//! Filesystem helpers: loading files and atomic writes.
//! Enabled with the `fs` feature; not used on wasm targets.
//!
//! Layout next to `config.toml`: `snapshots/<id>.toml` and
//! `profiles/<id>.toml`.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::config::{MixerSnapshot, TomlError, ValidationError, VoxidConfig};

/// Failure while reading or writing configuration files.
#[derive(Debug)]
pub enum FsError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Toml {
        path: PathBuf,
        source: TomlError,
    },
    Invalid {
        path: PathBuf,
        source: ValidationError,
    },
    SnapshotNotFound {
        id: String,
        path: PathBuf,
    },
    SnapshotIdMismatch {
        expected: String,
        found: String,
    },
    InvalidId {
        id: String,
    },
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FsError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            FsError::Toml { path, source } => write!(f, "{}: {source}", path.display()),
            FsError::Invalid { path, source } => write!(f, "{}: {source}", path.display()),
            FsError::SnapshotNotFound { id, path } => {
                write!(f, "snapshot `{id}` not found at {}", path.display())
            }
            FsError::SnapshotIdMismatch { expected, found } => {
                write!(f, "snapshot file `{expected}` declares id `{found}`")
            }
            FsError::InvalidId { id } => write!(
                f,
                "invalid id `{id}`: use letters, digits, `-`, `_`, and `.` without a leading `.`"
            ),
        }
    }
}

impl std::error::Error for FsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FsError::Io { source, .. } => Some(source),
            FsError::Toml { source, .. } => Some(source),
            FsError::Invalid { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Reads and validates `config.toml`.
/// Returns `Ok(None)` when the file does not exist.
pub fn load_config(path: &Path) -> Result<Option<VoxidConfig>, FsError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(FsError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let config = VoxidConfig::from_toml_str(&text).map_err(|source| FsError::Toml {
        path: path.to_path_buf(),
        source,
    })?;
    config.validate().map_err(|source| FsError::Invalid {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(Some(config))
}

/// Validates and writes `config.toml` atomically: the canonical TOML is
/// written to a temporary file in the same directory, synced, and renamed
/// over the target.
pub fn save_config(path: &Path, config: &VoxidConfig) -> Result<(), FsError> {
    config.validate().map_err(|source| FsError::Invalid {
        path: path.to_path_buf(),
        source,
    })?;
    let text = config.to_toml_string().map_err(|source| FsError::Toml {
        path: path.to_path_buf(),
        source,
    })?;
    write_atomic(path, text.as_bytes()).map_err(|source| FsError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Path of `snapshots/<id>.toml` next to `config_path`.
pub fn snapshot_path(config_path: &Path, id: &str) -> Result<PathBuf, FsError> {
    entity_path(config_path, "snapshots", id)
}

/// Path of `profiles/<id>.toml` next to `config_path`.
pub fn profile_path(config_path: &Path, id: &str) -> Result<PathBuf, FsError> {
    entity_path(config_path, "profiles", id)
}

/// Reads and validates `snapshots/<id>.toml` next to `config_path`.
pub fn load_snapshot(config_path: &Path, id: &str) -> Result<MixerSnapshot, FsError> {
    let path = snapshot_path(config_path, id)?;
    let text = fs::read_to_string(&path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            FsError::SnapshotNotFound {
                id: id.to_string(),
                path: path.clone(),
            }
        } else {
            FsError::Io {
                path: path.clone(),
                source,
            }
        }
    })?;
    let snapshot = MixerSnapshot::from_toml_str(&text).map_err(|source| FsError::Toml {
        path: path.clone(),
        source,
    })?;
    snapshot
        .validate()
        .map_err(|source| FsError::Invalid { path, source })?;
    if snapshot.id != id {
        return Err(FsError::SnapshotIdMismatch {
            expected: id.to_string(),
            found: snapshot.id,
        });
    }
    Ok(snapshot)
}

/// Lists and validates all `snapshots/*.toml` next to `config_path`, sorted by `id`.
/// Returns an empty vector if the `snapshots/` directory does not exist.
pub fn list_snapshots(config_path: &Path) -> Result<Vec<MixerSnapshot>, FsError> {
    let dir = base_dir(config_path).join("snapshots");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(FsError::Io { path: dir, source }),
    };

    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| FsError::Io {
            path: dir.clone(),
            source,
        })?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("toml")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            ids.push(stem.to_string());
        }
    }
    ids.sort();

    let mut snapshots = Vec::with_capacity(ids.len());
    for id in ids {
        snapshots.push(load_snapshot(config_path, &id)?);
    }
    Ok(snapshots)
}

/// Validates and atomically writes `snapshots/<id>.toml` next to `config_path`.
pub fn save_snapshot(config_path: &Path, snapshot: &MixerSnapshot) -> Result<(), FsError> {
    let path = snapshot_path(config_path, &snapshot.id)?;
    snapshot.validate().map_err(|source| FsError::Invalid {
        path: path.clone(),
        source,
    })?;
    let text = snapshot.to_toml_string().map_err(|source| FsError::Toml {
        path: path.clone(),
        source,
    })?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| FsError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    write_atomic(&path, text.as_bytes()).map_err(|source| FsError::Io { path, source })
}

fn entity_path(config_path: &Path, dir: &str, id: &str) -> Result<PathBuf, FsError> {
    let valid = !id.is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !valid {
        return Err(FsError::InvalidId { id: id.to_string() });
    }
    Ok(base_dir(config_path).join(dir).join(format!("{id}.toml")))
}

fn base_dir(config_path: &Path) -> &Path {
    match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = base_dir(path);
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        file_name.to_string_lossy(),
        std::process::id()
    ));
    let result = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_paths_reject_traversal() {
        let config = Path::new("/x/config.toml");
        assert_eq!(
            snapshot_path(config, "stream-default").unwrap(),
            PathBuf::from("/x/snapshots/stream-default.toml")
        );
        assert_eq!(
            profile_path(Path::new("config.toml"), "robot").unwrap(),
            PathBuf::from("./profiles/robot.toml")
        );
        for bad in ["", "..", "../etc", "a/b", ".hidden", "a b"] {
            assert!(snapshot_path(config, bad).is_err(), "{bad:?}");
        }
    }
}
