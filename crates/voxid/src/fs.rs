//! Filesystem helpers: loading files and atomic writes.
//! Enabled with the `fs` feature; not used on wasm targets.
//!
//! Layout next to `config.toml`: `snapshots/<id>.toml` and
//! `profiles/<id>.toml`.
//!
//! A program that reads `config.toml` or a configuration profile and writes back a change
//! holds a [`ConfigLock`] from the read to the write (root ADR 0247).

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::chain::{
    ChainExportError, ChainImportError, MAX_CHAIN_BYTES, PortableChainPreset, parse_portable_chain,
};
use crate::config::{
    AudioAssetCategory, AudioAssetDirsConfig, ConfigProfile, MigrationReport, MixerSnapshot,
    TomlError, ValidationError, VoiceProfileConfig, VoxidConfig,
};
use crate::player::config::{DeckSet, load_player_config, player_config_path};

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
    ProfileNotFound {
        id: String,
        path: PathBuf,
    },
    ProfileIdMismatch {
        expected: String,
        found: String,
    },
    ProfileInUse {
        id: String,
    },
    ProfileAlreadyExists {
        id: String,
    },
    ConfigProfileNotFound {
        id: String,
        path: PathBuf,
    },
    ConfigProfileIdMismatch {
        expected: String,
        found: String,
    },
    ConfigProfileInUse {
        id: String,
    },
    ConfigProfileAlreadyExists {
        id: String,
    },
    InvalidId {
        id: String,
    },
    /// Another program held the [`ConfigLock`] of `path` for all of `waited`.
    ConfigBusy {
        path: PathBuf,
        waited: Duration,
    },
    ChainImport(ChainImportError),
    ChainExport(ChainExportError),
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
            FsError::ProfileNotFound { id, path } => {
                write!(f, "voice profile `{id}` not found at {}", path.display())
            }
            FsError::ProfileIdMismatch { expected, found } => {
                write!(f, "voice profile file `{expected}` declares id `{found}`")
            }
            FsError::ProfileInUse { id } => {
                write!(f, "cannot delete active voice profile `{id}`")
            }
            FsError::ProfileAlreadyExists { id } => {
                write!(f, "voice profile `{id}` already exists")
            }
            FsError::ConfigProfileNotFound { id, path } => {
                write!(
                    f,
                    "configuration profile `{id}` not found at {}",
                    path.display()
                )
            }
            FsError::ConfigProfileIdMismatch { expected, found } => {
                write!(
                    f,
                    "configuration profile file `{expected}` declares id `{found}`"
                )
            }
            FsError::ConfigProfileInUse { id } => {
                write!(f, "cannot delete active configuration profile `{id}`")
            }
            FsError::ConfigProfileAlreadyExists { id } => {
                write!(f, "configuration profile `{id}` already exists")
            }
            FsError::InvalidId { id } => write!(
                f,
                "invalid id `{id}`: use letters, digits, `-`, `_`, and `.` without a leading `.`"
            ),
            FsError::ConfigBusy { path, waited } => write!(
                f,
                "`{}` is being changed by another program (waited {} s); nothing was changed",
                path.display(),
                waited.as_secs_f32()
            ),
            FsError::ChainImport(err) => write!(f, "{err}"),
            FsError::ChainExport(err) => write!(f, "{err}"),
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

/// How long [`save_config`] and the CLI wait for a [`ConfigLock`].
pub const CONFIG_LOCK_WAIT: Duration = Duration::from_secs(5);

/// How often [`ConfigLock::acquire`] tries a lock that another writer holds.
const CONFIG_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Exclusive right to change `config.toml`, `config-profiles/`, and `profiles/`, held from the
/// read to the write (root ADR 0247). Dropping it lets the next writer in.
///
/// Do not hold it while waiting for the daemon, standard input, or audio files, and do not call
/// [`save_config`], [`save_profile`], or [`delete_profile`] while holding it: a second lock in the
/// same process waits like any other.
#[derive(Debug)]
pub struct ConfigLock {
    config_path: PathBuf,
    /// `None` when the file system has no locks, or when [`Self::acquire_or_unlocked`] gave up.
    file: Option<File>,
}

impl ConfigLock {
    /// Waits up to `wait` for the lock, then returns [`FsError::ConfigBusy`].
    pub fn acquire(config_path: &Path, wait: Duration) -> Result<Self, FsError> {
        let lock_path = config_lock_path(config_path);
        let io_error = |source| FsError::Io {
            path: lock_path.clone(),
            source,
        };
        let file = open_lock_file(&lock_path).map_err(io_error)?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self::new(config_path, Some(file))),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(err)) if err.kind() == io::ErrorKind::Interrupted => {}
                // Some network file systems have no locks. Writing without one is no worse than
                // before root ADR 0247, while refusing would make the configuration read-only.
                Err(TryLockError::Error(_)) => return Ok(Self::new(config_path, None)),
            }
            let Some(rest) = wait
                .checked_sub(started.elapsed())
                .filter(|rest| !rest.is_zero())
            else {
                return Err(FsError::ConfigBusy {
                    path: config_path.to_path_buf(),
                    waited: wait,
                });
            };
            std::thread::sleep(rest.min(CONFIG_LOCK_POLL_INTERVAL));
        }
    }

    /// Same as [`Self::acquire`], but goes on without the lock when the wait is over. Only for a
    /// GUI that is closing and has no other place to keep its edits.
    pub fn acquire_or_unlocked(config_path: &Path, wait: Duration) -> Result<Self, FsError> {
        match Self::acquire(config_path, wait) {
            Err(FsError::ConfigBusy { .. }) => Ok(Self::new(config_path, None)),
            result => result,
        }
    }

    fn new(config_path: &Path, file: Option<File>) -> Self {
        Self {
            config_path: config_path.to_path_buf(),
            file,
        }
    }

    /// Path of the locked `config.toml`.
    #[must_use]
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// See [`load_config`].
    pub fn load_config(&self) -> Result<Option<VoxidConfig>, FsError> {
        load_config(&self.config_path)
    }

    /// Validates and writes `config.toml` atomically: the canonical TOML is
    /// written to a temporary file in the same directory, synced, and renamed
    /// over the target. A file written before the ADR 0223 migration is backed up first.
    pub fn save_config(&self, config: &VoxidConfig) -> Result<(), FsError> {
        write_config(&self.config_path, config)
    }

    /// See [`load_profile`].
    pub fn load_profile(&self, id: &str) -> Result<VoiceProfileConfig, FsError> {
        load_profile(&self.config_path, id)
    }

    /// Fails when `profiles/<id>.toml` exists, valid or not.
    pub fn ensure_new_profile(&self, id: &str) -> Result<(), FsError> {
        if profile_path(&self.config_path, id)?.exists() {
            return Err(FsError::ProfileAlreadyExists { id: id.to_string() });
        }
        Ok(())
    }

    /// Validates and atomically writes `profiles/<id>.toml` next to `config.toml` (ADR 0038).
    pub fn save_profile(&self, profile: &VoiceProfileConfig) -> Result<(), FsError> {
        write_profile(&self.config_path, profile)
    }

    /// Deletes an inactive `profiles/<id>.toml` next to `config.toml` (ADR 0038).
    /// Rejects deleting the currently active profile (`config.active_profile`).
    pub fn delete_profile(&self, id: &str, config: &VoxidConfig) -> Result<(), FsError> {
        remove_profile(&self.config_path, id, config)
    }
}

impl Drop for ConfigLock {
    /// Closing the file is not enough: a child process that another thread is starting has a copy
    /// of it until it runs its program, and the lock would last as long.
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = file.unlock();
        }
    }
}

/// The lock file is never deleted: a writer could otherwise lock a deleted file while another
/// locks its replacement. `config.toml` itself cannot be locked, as every save replaces it.
fn config_lock_path(config_path: &Path) -> PathBuf {
    let name = config_path.file_name().unwrap_or_default();
    config_path.with_file_name(format!(".{}.lock", name.to_string_lossy()))
}

fn open_lock_file(lock_path: &Path) -> io::Result<File> {
    fs::create_dir_all(base_dir(lock_path))?;
    let opened = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path);
    match opened {
        // The file may belong to another user, as after `sudo voxid`. Reading is enough to lock.
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            File::open(lock_path).map_err(|_| err)
        }
        opened => opened,
    }
}

/// Reads and validates `config.toml`.
/// Returns `Ok(None)` when the file does not exist.
pub fn load_config(path: &Path) -> Result<Option<VoxidConfig>, FsError> {
    Ok(load_config_with_report(path)?.map(|(config, _)| config))
}

/// Same as [`load_config`], also returning what the ADR 0223 migration moved
/// (`None` when the file had nothing to migrate).
pub fn load_config_with_report(
    path: &Path,
) -> Result<Option<(VoxidConfig, Option<MigrationReport>)>, FsError> {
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
    let (config, report) =
        VoxidConfig::from_toml_str_with_report(&text).map_err(|source| FsError::Toml {
            path: path.to_path_buf(),
            source,
        })?;
    config.validate().map_err(|source| FsError::Invalid {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(Some((config, report)))
}

/// Path of the copy of `config.toml` kept from before the ADR 0223 migration.
#[must_use]
pub fn pre_migration_backup_path(config_path: &Path) -> PathBuf {
    let mut name = config_path.file_name().unwrap_or_default().to_os_string();
    name.push(".pre-adr0223.bak");
    config_path.with_file_name(name)
}

/// Copies the file on disk to [`pre_migration_backup_path`] when overwriting it would lose
/// per-asset file inputs (ADR 0223). An existing backup is never replaced.
///
/// Every writer of `config.toml` goes through [`write_config`], so checking the file itself covers
/// the GUI, the daemon, and the CLI without any of them tracking whether a migration happened.
fn back_up_before_migrating(path: &Path) -> Result<(), FsError> {
    let backup = pre_migration_backup_path(path);
    // Nothing readable to preserve; the write that follows reports any real problem.
    let Ok(text) = fs::read_to_string(path) else {
        return Ok(());
    };
    let needs_backup = !backup.exists()
        && matches!(
            VoxidConfig::from_toml_str_with_report(&text),
            Ok((_, Some(_)))
        );
    if !needs_backup {
        return Ok(());
    }
    write_atomic(&backup, text.as_bytes())
        // The file can hold a local bridge token, so keep the original access rights.
        .and_then(|()| fs::set_permissions(&backup, fs::metadata(path)?.permissions()))
        .map_err(|source| FsError::Io {
            path: backup,
            source,
        })
}

/// Replaces the whole `config.toml` under a [`ConfigLock`] of its own. To change what the file
/// says, hold a [`ConfigLock`] from the read and use [`ConfigLock::save_config`].
pub fn save_config(path: &Path, config: &VoxidConfig) -> Result<(), FsError> {
    ConfigLock::acquire(path, CONFIG_LOCK_WAIT)?.save_config(config)
}

fn write_config(path: &Path, config: &VoxidConfig) -> Result<(), FsError> {
    config.validate().map_err(|source| FsError::Invalid {
        path: path.to_path_buf(),
        source,
    })?;
    let text = config.to_toml_string().map_err(|source| FsError::Toml {
        path: path.to_path_buf(),
        source,
    })?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        fs::create_dir_all(parent).map_err(|source| FsError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    back_up_before_migrating(path)?;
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

/// Path of `config-profiles/<id>.toml` next to `config_path` (ADR 0167).
pub fn config_profile_path(config_path: &Path, id: &str) -> Result<PathBuf, FsError> {
    entity_path(config_path, "config-profiles", id)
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

/// Reads and validates `profiles/<id>.toml` next to `config_path` (ADR 0038).
pub fn load_profile(config_path: &Path, id: &str) -> Result<VoiceProfileConfig, FsError> {
    let path = profile_path(config_path, id)?;
    let text = fs::read_to_string(&path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            FsError::ProfileNotFound {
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
    let profile = VoiceProfileConfig::from_toml_str(&text).map_err(|source| FsError::Toml {
        path: path.clone(),
        source,
    })?;
    profile
        .validate()
        .map_err(|source| FsError::Invalid { path, source })?;
    if profile.id != id {
        return Err(FsError::ProfileIdMismatch {
            expected: id.to_string(),
            found: profile.id,
        });
    }
    Ok(profile)
}

/// Lists and validates all `profiles/*.toml` next to `config_path`, sorted by `id` (ADR 0038).
/// Returns an empty vector if the `profiles/` directory does not exist.
pub fn list_profiles(config_path: &Path) -> Result<Vec<VoiceProfileConfig>, FsError> {
    let dir = base_dir(config_path).join("profiles");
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

    let mut profiles = Vec::with_capacity(ids.len());
    for id in ids {
        profiles.push(load_profile(config_path, &id)?);
    }
    Ok(profiles)
}

/// Writes a whole voice profile under a lock of its own. A caller that has read the profile before
/// uses [`ConfigLock::save_profile`] instead (root ADR 0247).
pub fn save_profile(config_path: &Path, profile: &VoiceProfileConfig) -> Result<(), FsError> {
    ConfigLock::acquire(config_path, CONFIG_LOCK_WAIT)?.save_profile(profile)
}

fn write_profile(config_path: &Path, profile: &VoiceProfileConfig) -> Result<(), FsError> {
    let path = profile_path(config_path, &profile.id)?;
    profile.validate().map_err(|source| FsError::Invalid {
        path: path.clone(),
        source,
    })?;
    let text = profile.to_toml_string().map_err(|source| FsError::Toml {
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

/// Deletes a voice profile under a lock of its own. A caller that has read `config` from the file
/// uses [`ConfigLock::delete_profile`] instead (root ADR 0247).
pub fn delete_profile(config_path: &Path, id: &str, config: &VoxidConfig) -> Result<(), FsError> {
    ConfigLock::acquire(config_path, CONFIG_LOCK_WAIT)?.delete_profile(id, config)
}

fn remove_profile(config_path: &Path, id: &str, config: &VoxidConfig) -> Result<(), FsError> {
    let path = profile_path(config_path, id)?;
    if config.active_profile.as_deref() == Some(id) {
        return Err(FsError::ProfileInUse { id: id.to_string() });
    }
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Err(FsError::ProfileNotFound {
            id: id.to_string(),
            path,
        }),
        Err(source) => Err(FsError::Io { path, source }),
    }
}

/// Atomically switches `VoxidConfig::active_profile` to `id` after loading and validating
/// `profiles/<id>.toml`, synchronizing any `VoiceConversion` nodes and saving `config.toml` (ADR 0038).
pub fn switch_active_profile(
    lock: &ConfigLock,
    config: &VoxidConfig,
    id: &str,
) -> Result<(VoxidConfig, VoiceProfileConfig), FsError> {
    let config_path = lock.config_path();
    let profile = load_profile(config_path, id)?;
    let next = crate::edit::apply_voice_profile_to_config(config, &profile).map_err(|e| {
        let source = match e {
            crate::edit::EditError::Invalid(v) => v,
            _ => ValidationError::InvalidProfileId { id: id.to_string() },
        };
        FsError::Invalid {
            path: config_path.to_path_buf(),
            source,
        }
    })?;
    lock.save_config(&next)?;
    Ok((next, profile))
}

/// Reads and validates `config-profiles/<id>.toml` next to `config_path` (ADR 0167).
pub fn load_config_profile(config_path: &Path, id: &str) -> Result<ConfigProfile, FsError> {
    let path = config_profile_path(config_path, id)?;
    let text = fs::read_to_string(&path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            FsError::ConfigProfileNotFound {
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
    let profile = ConfigProfile::from_toml_str(&text).map_err(|source| FsError::Toml {
        path: path.clone(),
        source,
    })?;
    profile
        .validate()
        .map_err(|source| FsError::Invalid { path, source })?;
    if profile.id != id {
        return Err(FsError::ConfigProfileIdMismatch {
            expected: id.to_string(),
            found: profile.id,
        });
    }
    Ok(profile)
}

/// Lists and validates all `config-profiles/*.toml` next to `config_path`, sorted by `id` (ADR 0167).
/// Returns an empty vector if the `config-profiles/` directory does not exist.
pub fn list_config_profiles(config_path: &Path) -> Result<Vec<ConfigProfile>, FsError> {
    let dir = base_dir(config_path).join("config-profiles");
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

    let mut profiles = Vec::with_capacity(ids.len());
    for id in ids {
        profiles.push(load_config_profile(config_path, &id)?);
    }
    Ok(profiles)
}

/// Validates and atomically writes `config-profiles/<id>.toml` next to `config_path` (ADR 0167).
pub fn save_config_profile(lock: &ConfigLock, profile: &ConfigProfile) -> Result<(), FsError> {
    let config_path = lock.config_path();
    let path = config_profile_path(config_path, &profile.id)?;
    profile.validate().map_err(|source| FsError::Invalid {
        path: path.clone(),
        source,
    })?;
    let text = profile.to_toml_string().map_err(|source| FsError::Toml {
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

/// Validates and writes a configuration profile, rejecting collisions unless `force` is `true` (ADR 0167).
pub fn save_config_profile_with_overwrite(
    lock: &ConfigLock,
    profile: &ConfigProfile,
    force: bool,
) -> Result<(), FsError> {
    let config_path = lock.config_path();
    let path = config_profile_path(config_path, &profile.id)?;
    if !force && path.exists() {
        return Err(FsError::ConfigProfileAlreadyExists {
            id: profile.id.clone(),
        });
    }
    save_config_profile(lock, profile)
}

/// Duplicates `config-profiles/<source_id>.toml` to `<target_id>.toml` without changing the active profile (ADR 0167).
pub fn duplicate_config_profile(
    lock: &ConfigLock,
    source_id: &str,
    target_id: &str,
    new_name: Option<&str>,
    force: bool,
) -> Result<ConfigProfile, FsError> {
    let config_path = lock.config_path();
    let _ = config_profile_path(config_path, target_id)?;
    let mut duplicated = load_config_profile(config_path, source_id)?;
    duplicated.id = target_id.to_string();
    if let Some(name) = new_name {
        duplicated.name = name.to_string();
    }
    save_config_profile_with_overwrite(lock, &duplicated, force)?;
    Ok(duplicated)
}

/// Renames `config-profiles/<old_id>.toml` to `<new_id>.toml` and atomically updates
/// `active_config_profile` and `obs_websocket.scene_bindings[].config_profile_id` in `config.toml` (ADR 0167).
pub fn rename_config_profile(
    lock: &ConfigLock,
    old_id: &str,
    new_id: &str,
    new_name: Option<&str>,
) -> Result<(ConfigProfile, Option<VoxidConfig>), FsError> {
    let config_path = lock.config_path();
    let old_path = config_profile_path(config_path, old_id)?;
    let new_path = config_profile_path(config_path, new_id)?;
    let mut profile = load_config_profile(config_path, old_id)?;
    if old_id != new_id && new_path.exists() {
        return Err(FsError::ConfigProfileAlreadyExists {
            id: new_id.to_string(),
        });
    }
    profile.id = new_id.to_string();
    if let Some(name) = new_name {
        profile.name = name.to_string();
    }
    profile.validate().map_err(|source| FsError::Invalid {
        path: new_path.clone(),
        source,
    })?;
    save_config_profile(lock, &profile)?;

    let mut updated_config = None;
    if old_id != new_id {
        if let Some(mut cfg) = lock.load_config()? {
            let mut changed = false;
            if cfg.active_config_profile.as_deref() == Some(old_id) {
                cfg.active_config_profile = Some(new_id.to_string());
                changed = true;
            }
            for binding in &mut cfg.obs_websocket.scene_bindings {
                if binding.config_profile_id.as_deref() == Some(old_id) {
                    binding.config_profile_id = Some(new_id.to_string());
                    changed = true;
                }
            }
            if changed {
                if let Err(err) = lock.save_config(&cfg) {
                    let _ = fs::remove_file(&new_path);
                    return Err(err);
                }
                updated_config = Some(cfg);
            }
        }
        match fs::remove_file(&old_path) {
            Ok(()) => {}
            Err(source) => {
                return Err(FsError::Io {
                    path: old_path,
                    source,
                });
            }
        }
    }

    Ok((profile, updated_config))
}

/// Deletes `config-profiles/<id>.toml` next to `config_path` (ADR 0167).
///
/// Rejects deleting the active profile with `FsError::ConfigProfileInUse` unless
/// `fallback_inline` is `true`, in which case `active_config_profile` is cleared
/// and `config.toml` is saved atomically before removing the file.
pub fn delete_config_profile(
    lock: &ConfigLock,
    id: &str,
    config: &VoxidConfig,
    fallback_inline: bool,
) -> Result<Option<VoxidConfig>, FsError> {
    let config_path = lock.config_path();
    let path = config_profile_path(config_path, id)?;
    let is_active = config.active_config_profile.as_deref() == Some(id);
    if is_active && !fallback_inline {
        return Err(FsError::ConfigProfileInUse { id: id.to_string() });
    }
    if !path.exists() {
        return Err(FsError::ConfigProfileNotFound {
            id: id.to_string(),
            path,
        });
    }
    let updated = if is_active {
        let mut next = config.clone();
        next.active_config_profile = None;
        lock.save_config(&next)?;
        Some(next)
    } else {
        None
    };
    match fs::remove_file(&path) {
        Ok(()) => Ok(updated),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            Err(FsError::ConfigProfileNotFound {
                id: id.to_string(),
                path,
            })
        }
        Err(source) => Err(FsError::Io { path, source }),
    }
}

/// Exports a validated configuration profile to `output_path` atomically (ADR 0167), with the
/// items that the player has for it (root ADR 0262).
pub fn export_config_profile(
    config_path: &Path,
    id: &str,
    output_path: &Path,
) -> Result<ConfigProfile, FsError> {
    let mut profile = load_config_profile(config_path, id)?;
    if let Some(player) = load_player_config(config_path)?
        && let Some(decks) = player.decks_of(Some(id))
    {
        profile = decks.clone().put_into(profile);
    }
    let text = profile.to_toml_string().map_err(|source| FsError::Toml {
        path: output_path.to_path_buf(),
        source,
    })?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| FsError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    write_atomic(output_path, text.as_bytes()).map_err(|source| FsError::Io {
        path: output_path.to_path_buf(),
        source,
    })?;
    Ok(profile)
}

/// Validates and imports an external TOML file into `config-profiles/<id>.toml` without
/// touching root `config.toml` (ADR 0167).
///
/// The returned profile has the items of the decks. The file has them only as long as there is no
/// `player.toml`, which holds them otherwise (root ADR 0262).
///
/// Reads `input_path`, which may be a pipe, before it waits up to `wait` for the [`ConfigLock`].
pub fn import_config_profile(
    config_path: &Path,
    wait: Duration,
    input_path: &Path,
    id_override: Option<&str>,
    name_override: Option<&str>,
    force: bool,
) -> Result<ConfigProfile, FsError> {
    let text = fs::read_to_string(input_path).map_err(|source| FsError::Io {
        path: input_path.to_path_buf(),
        source,
    })?;
    let mut profile = ConfigProfile::from_toml_str(&text).map_err(|source| FsError::Toml {
        path: input_path.to_path_buf(),
        source,
    })?;
    if let Some(id) = id_override {
        profile.id = id.to_string();
    }
    if let Some(name) = name_override {
        profile.name = name.to_string();
    }
    let lock = ConfigLock::acquire(config_path, wait)?;
    if player_config_path(config_path).exists() {
        let without_items = DeckSet::default().put_into(profile.clone());
        save_config_profile_with_overwrite(&lock, &without_items, force)?;
    } else {
        save_config_profile_with_overwrite(&lock, &profile, force)?;
    }
    Ok(profile)
}

/// Loads `config-profiles/<id>.toml`, merges it onto `config` while preserving machine-local
/// settings, validates the candidate (including `recording.target`), and writes `config.toml`
/// atomically (ADR 0167).
pub fn switch_active_config_profile(
    lock: &ConfigLock,
    config: &VoxidConfig,
    id: &str,
) -> Result<(VoxidConfig, ConfigProfile), FsError> {
    let config_path = lock.config_path();
    let profile = load_config_profile(config_path, id)?;
    let mut candidate = crate::config::merge_config_profile(config, &profile);
    candidate.active_config_profile = Some(id.to_string());
    candidate.validate().map_err(|source| FsError::Invalid {
        path: config_path.to_path_buf(),
        source,
    })?;
    lock.save_config(&candidate)?;
    Ok((candidate, profile))
}

/// Reads a portable chain TOML payload from any reader, rejecting inputs larger than
/// [`MAX_CHAIN_BYTES`] without buffering the full payload into memory (ADR 0170).
pub fn read_chain_str_from_reader<R: Read>(reader: R) -> Result<String, ChainImportError> {
    let mut buf = Vec::new();
    reader
        .take((MAX_CHAIN_BYTES as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|_| ChainImportError::SyntaxError)?;
    if buf.len() > MAX_CHAIN_BYTES {
        return Err(ChainImportError::InputTooLarge {
            size_bytes: buf.len(),
            limit_bytes: MAX_CHAIN_BYTES,
        });
    }
    String::from_utf8(buf).map_err(|_| ChainImportError::SyntaxError)
}

/// Reads a portable chain file with the strict [`MAX_CHAIN_BYTES`] upper bound (ADR 0170).
pub fn load_portable_chain_text(path: &Path) -> Result<String, FsError> {
    let file = fs::File::open(path).map_err(|source| FsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    read_chain_str_from_reader(file).map_err(FsError::ChainImport)
}

/// Reads, strictly parses, and validates a `*.voxid-chain.toml` file (ADR 0170).
pub fn load_portable_chain(path: &Path) -> Result<PortableChainPreset, FsError> {
    let text = load_portable_chain_text(path)?;
    parse_portable_chain(&text).map_err(FsError::ChainImport)
}

/// Self-validates and atomically writes a [`PortableChainPreset`] to `path` (ADR 0170).
pub fn save_portable_chain(path: &Path, preset: &PortableChainPreset) -> Result<(), FsError> {
    let text = preset.to_toml_string().map_err(FsError::ChainExport)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| FsError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    write_atomic(path, text.as_bytes()).map_err(|source| FsError::Io {
        path: path.to_path_buf(),
        source,
    })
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

/// Address of the HTTP interface of the player, whose file lies next to `config_path`. The daemon
/// only names it to those who ask the daemon for playback (root ADR 0262).
#[must_use]
pub fn player_http_address(config_path: &Path) -> String {
    let port = || {
        let text = fs::read_to_string(config_path.with_file_name("player.toml")).ok()?;
        let table: toml::Table = text.parse().ok()?;
        let port = table.get("http")?.get("port")?.as_integer()?;
        u16::try_from(port).ok()
    };
    let port = port().unwrap_or(crate::config::DEFAULT_LOCAL_BRIDGE_PORT + 1);
    format!("http://127.0.0.1:{port}")
}

pub fn base_dir(config_path: &Path) -> &Path {
    match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Resolves the default `config.toml` path while preserving `./config.toml` compatibility
/// in development directories and otherwise using the OS user config directory (root ADR 0202).
///
/// Priority:
/// 1. CLI `--config <PATH>`
/// 2. `VOXID_CONFIG` (when non-empty)
/// 3. `./config.toml` when it already exists
/// 4. OS standard user config directory (`~/Library/Application Support/voxid/config.toml`
///    on macOS, `$XDG_CONFIG_HOME/voxid/config.toml` or `~/.config/voxid/config.toml` on
///    Linux, `%APPDATA%\voxid\config.toml` on Windows)
#[must_use]
pub fn resolve_default_config_path_for(
    platform: crate::driver::Platform,
    cli_arg: Option<&Path>,
    env_config: Option<&str>,
    cwd_config_exists: bool,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
    appdata: Option<&str>,
) -> PathBuf {
    fn non_empty(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|s| !s.is_empty())
    }

    if let Some(p) = cli_arg {
        return p.to_path_buf();
    }
    if let Some(s) = non_empty(env_config) {
        return PathBuf::from(s);
    }
    if cwd_config_exists {
        return PathBuf::from("config.toml");
    }

    match platform {
        crate::driver::Platform::MacOs => match non_empty(home) {
            Some(h) => PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("voxid")
                .join("config.toml"),
            None => PathBuf::from("config.toml"),
        },
        crate::driver::Platform::Windows => match non_empty(appdata) {
            Some(a) => {
                if std::path::MAIN_SEPARATOR == '\\' {
                    PathBuf::from(a).join("voxid").join("config.toml")
                } else {
                    PathBuf::from(format!(
                        "{}\\voxid\\config.toml",
                        a.trim_end_matches(['\\', '/'])
                    ))
                }
            }
            None => PathBuf::from("config.toml"),
        },
        crate::driver::Platform::Linux | crate::driver::Platform::Other => {
            if let Some(xdg) = non_empty(xdg_config_home) {
                PathBuf::from(xdg).join("voxid").join("config.toml")
            } else if let Some(h) = non_empty(home) {
                PathBuf::from(h)
                    .join(".config")
                    .join("voxid")
                    .join("config.toml")
            } else {
                PathBuf::from("config.toml")
            }
        }
    }
}

/// Resolves the default `config.toml` path from process environment variables and
/// whether `./config.toml` exists in the current working directory (root ADR 0202).
#[must_use]
pub fn resolve_default_config_path(cli_arg: Option<&Path>, env_config: Option<&str>) -> PathBuf {
    let cwd_config_exists = Path::new("config.toml").is_file();
    let xdg_config_home = std::env::var("XDG_CONFIG_HOME").ok();
    let home = std::env::var("HOME").ok();
    let appdata = std::env::var("APPDATA").ok();
    resolve_default_config_path_for(
        crate::driver::Platform::current(),
        cli_arg,
        env_config,
        cwd_config_exists,
        xdg_config_home.as_deref(),
        home.as_deref(),
        appdata.as_deref(),
    )
}

/// Target platform used when resolving the default recording output directory (ADR 0026).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingPlatform {
    MacOs,
    Windows,
    Linux,
    Other,
}

const fn current_recording_platform() -> RecordingPlatform {
    if cfg!(target_os = "macos") {
        RecordingPlatform::MacOs
    } else if cfg!(target_os = "windows") {
        RecordingPlatform::Windows
    } else if cfg!(target_os = "linux") {
        RecordingPlatform::Linux
    } else {
        RecordingPlatform::Other
    }
}

/// Pure function resolving the default recording output directory from injected
/// environment variables (ADR 0026).
#[must_use]
pub fn default_recording_dir_for(
    platform: RecordingPlatform,
    home: Option<&str>,
    user_profile: Option<&str>,
    xdg_download_dir: Option<&str>,
) -> PathBuf {
    fn non_empty(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|s| !s.is_empty())
    }
    match platform {
        RecordingPlatform::MacOs => match non_empty(home) {
            Some(h) => PathBuf::from(h).join("Downloads"),
            None => PathBuf::from("recordings"),
        },
        RecordingPlatform::Windows => match non_empty(user_profile) {
            Some(u) => {
                if std::path::MAIN_SEPARATOR == '\\' {
                    PathBuf::from(u).join("Downloads")
                } else {
                    PathBuf::from(format!("{}\\Downloads", u.trim_end_matches(['\\', '/'])))
                }
            }
            None => PathBuf::from("recordings"),
        },
        RecordingPlatform::Linux => {
            if let Some(xdg) = non_empty(xdg_download_dir) {
                PathBuf::from(xdg)
            } else if let Some(h) = non_empty(home) {
                PathBuf::from(h).join("Downloads")
            } else {
                PathBuf::from("recordings")
            }
        }
        RecordingPlatform::Other => PathBuf::from("recordings"),
    }
}

/// Returns the platform default recording output directory (ADR 0026).
#[must_use]
pub fn default_recording_dir() -> PathBuf {
    let home = std::env::var("HOME").ok();
    let user_profile = std::env::var("USERPROFILE").ok();
    let xdg_download_dir = std::env::var("XDG_DOWNLOAD_DIR").ok();
    default_recording_dir_for(
        current_recording_platform(),
        home.as_deref(),
        user_profile.as_deref(),
        xdg_download_dir.as_deref(),
    )
}

/// Resolves the effective recording output directory from `config_path` and
/// optional `recording.output_dir` (ADR 0026).
#[must_use]
pub fn resolve_recording_dir(config_path: &Path, output_dir: Option<&str>) -> PathBuf {
    match output_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => {
            let path = Path::new(dir);
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                base_dir(config_path).join(path)
            }
        }
        None => default_recording_dir(),
    }
}

/// Reason an externally dropped item was skipped during asset import (ADR 0020).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetImportSkipReason {
    NotFound,
    IsDirectory,
    UnsupportedExtension,
    InvalidFileName,
    CopyFailed(String),
}

/// Metadata for a single externally dropped asset that was copied successfully (ADR 0020).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedAssetItem {
    pub source_path: PathBuf,
    pub dest_path: PathBuf,
    pub category: AudioAssetCategory,
    pub renamed_on_collision: bool,
}

/// Metadata for a single externally dropped item that was skipped (ADR 0020).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedAssetItem {
    pub source_path: PathBuf,
    pub reason: AssetImportSkipReason,
}

/// Summary report of an external asset drop import operation (ADR 0020).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetImportReport {
    pub imported: Vec<ImportedAssetItem>,
    pub skipped: Vec<SkippedAssetItem>,
}

/// Resolves the target directory for importing external assets into `category` (ADR 0020).
fn resolve_import_dest_dir(
    config_path: &Path,
    asset_dirs: &AudioAssetDirsConfig,
    category: AudioAssetCategory,
) -> PathBuf {
    let configured = match category {
        AudioAssetCategory::Bgm => asset_dirs.bgm.first().map(String::as_str),
        AudioAssetCategory::Sfx => asset_dirs.sfx.first().map(String::as_str),
        AudioAssetCategory::Recorded => asset_dirs.recorded.first().map(String::as_str),
    };
    let default_dir = match category {
        AudioAssetCategory::Bgm => "assets/bgm",
        AudioAssetCategory::Sfx => "assets/sfx",
        AudioAssetCategory::Recorded => "recordings",
    };
    let dir_str = configured
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_dir);
    let raw = Path::new(dir_str);
    if raw.is_relative() {
        base_dir(config_path).join(raw)
    } else {
        raw.to_path_buf()
    }
}

/// Validates an external source path's file name and ensures it has no traversal components.
fn validate_external_file_name(src: &Path, dest_dir: &Path) -> Option<String> {
    if src
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let name_str = src.file_name()?.to_str()?;
    if name_str.is_empty()
        || name_str == "."
        || name_str == ".."
        || name_str.contains('/')
        || name_str.contains('\\')
    {
        return None;
    }
    let joined = dest_dir.join(name_str);
    if joined.parent() != Some(dest_dir) {
        return None;
    }
    Some(name_str.to_string())
}

/// Generates a non-colliding destination path inside `dest_dir` using `-1`, `-2`, ... suffixes.
fn unique_dest_path(dest_dir: &Path, file_name: &str) -> (PathBuf, bool) {
    let initial = dest_dir.join(file_name);
    if !initial.exists() {
        return (initial, false);
    }
    let file_path = Path::new(file_name);
    let stem = file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let ext = file_path.extension().and_then(|e| e.to_str());
    let mut index: u64 = 1;
    loop {
        let candidate_name = match ext {
            Some(e) => format!("{stem}-{index}.{e}"),
            None => format!("{stem}-{index}"),
        };
        let candidate = dest_dir.join(candidate_name);
        if !candidate.exists() {
            return (candidate, true);
        }
        index = index.saturating_add(1);
    }
}

/// Non-destructively copies externally dropped `.wav` files into the target asset category directory (ADR 0020).
pub fn import_external_assets(
    config_path: &Path,
    asset_dirs: &AudioAssetDirsConfig,
    category: AudioAssetCategory,
    source_paths: &[PathBuf],
) -> Result<AssetImportReport, FsError> {
    let mut report = AssetImportReport::default();
    if source_paths.is_empty() {
        return Ok(report);
    }

    let dest_dir = resolve_import_dest_dir(config_path, asset_dirs, category);

    for src in source_paths {
        let Some(file_name) = validate_external_file_name(src, &dest_dir) else {
            report.skipped.push(SkippedAssetItem {
                source_path: src.clone(),
                reason: AssetImportSkipReason::InvalidFileName,
            });
            continue;
        };

        let meta = match fs::metadata(src) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                report.skipped.push(SkippedAssetItem {
                    source_path: src.clone(),
                    reason: AssetImportSkipReason::NotFound,
                });
                continue;
            }
            Err(e) => {
                report.skipped.push(SkippedAssetItem {
                    source_path: src.clone(),
                    reason: AssetImportSkipReason::CopyFailed(e.to_string()),
                });
                continue;
            }
        };

        if meta.is_dir() {
            report.skipped.push(SkippedAssetItem {
                source_path: src.clone(),
                reason: AssetImportSkipReason::IsDirectory,
            });
            continue;
        }

        if !meta.is_file() || !crate::file_source::is_supported_audio_path(Path::new(&file_name)) {
            report.skipped.push(SkippedAssetItem {
                source_path: src.clone(),
                reason: AssetImportSkipReason::UnsupportedExtension,
            });
            continue;
        }

        fs::create_dir_all(&dest_dir).map_err(|source| FsError::Io {
            path: dest_dir.clone(),
            source,
        })?;

        let (dest_path, renamed_on_collision) = unique_dest_path(&dest_dir, &file_name);
        match fs::copy(src, &dest_path) {
            Ok(_) => {
                report.imported.push(ImportedAssetItem {
                    source_path: src.clone(),
                    dest_path,
                    category,
                    renamed_on_collision,
                });
            }
            Err(err) => {
                report.skipped.push(SkippedAssetItem {
                    source_path: src.clone(),
                    reason: AssetImportSkipReason::CopyFailed(err.to_string()),
                });
            }
        }
    }

    Ok(report)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, &mut File::options())
}

/// Same as [`write_atomic`], but only the user can read the file.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    write_atomic_with(path, bytes, &mut options)
}

fn write_atomic_with(path: &Path, bytes: &[u8], options: &mut OpenOptions) -> io::Result<()> {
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
        let mut file = options.write(true).create(true).truncate(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Write mode for [`save_edited_wav`] (ADR 0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveEditedWavMode {
    SaveAsNew,
    OverwriteWithBackup,
}

/// Result returned by [`save_edited_wav`] (ADR 0063).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedWavSaveReport {
    pub output_path: PathBuf,
    pub backup_path: Option<PathBuf>,
}

fn next_edited_audio_path(source_path: &Path, ext: &str) -> PathBuf {
    let dir = base_dir(source_path);
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("audio");
    let ext = ext.trim_start_matches('.');
    let first = dir.join(format!("{stem}-edited.{ext}"));
    if !first.exists() {
        return first;
    }
    let mut idx = 1usize;
    loop {
        let candidate = dir.join(format!("{stem}-edited-{idx}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
        idx += 1;
    }
}

fn next_backup_wav_path(source_path: &Path) -> Result<PathBuf, FsError> {
    let dir = base_dir(source_path);
    let file_name = source_path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| FsError::Io {
            path: source_path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidInput, "source path has no file name"),
        })?;
    let first = dir.join(format!("{file_name}.bak"));
    if !first.exists() {
        return Ok(first);
    }
    let mut idx = 1usize;
    loop {
        let candidate = dir.join(format!("{file_name}.bak.{idx}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
        idx += 1;
    }
}

/// Persists edited audio bytes in `export_format` (ADR 0126).
///
/// `SaveAsNew` creates `<stem>-edited.<ext>`. `OverwriteWithBackup` overwrites `source_path`
/// with a `.bak` backup only when `source_path` already has the same extension as `export_format`;
/// otherwise it saves as a new `<stem>-edited.<ext>` file.
pub fn save_edited_audio(
    source_path: &Path,
    audio_bytes: &[u8],
    export_format: crate::engine::audio_edit::AudioExportFormat,
    mode: SaveEditedWavMode,
) -> Result<EditedWavSaveReport, FsError> {
    let ext = export_format.extension();
    let source_matches_ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext));

    if mode == SaveEditedWavMode::SaveAsNew || !source_matches_ext {
        let output_path = next_edited_audio_path(source_path, ext);
        write_atomic(&output_path, audio_bytes).map_err(|source| FsError::Io {
            path: output_path.clone(),
            source,
        })?;
        return Ok(EditedWavSaveReport {
            output_path,
            backup_path: None,
        });
    }

    let original_bytes = fs::read(source_path).map_err(|source| FsError::Io {
        path: source_path.to_path_buf(),
        source,
    })?;
    let backup_path = next_backup_wav_path(source_path)?;
    {
        let mut backup_file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup_path)
            .map_err(|source| FsError::Io {
                path: backup_path.clone(),
                source,
            })?;
        backup_file
            .write_all(&original_bytes)
            .and_then(|()| backup_file.sync_all())
            .map_err(|source| FsError::Io {
                path: backup_path.clone(),
                source,
            })?;
    }
    write_atomic(source_path, audio_bytes).map_err(|source| FsError::Io {
        path: source_path.to_path_buf(),
        source,
    })?;
    Ok(EditedWavSaveReport {
        output_path: source_path.to_path_buf(),
        backup_path: Some(backup_path),
    })
}

/// Persists edited WAV bytes either to a new `-edited.wav` file or by backing up and
/// atomically replacing `source_path` (ADR 0063).
pub fn save_edited_wav(
    source_path: &Path,
    wav_bytes: &[u8],
    mode: SaveEditedWavMode,
) -> Result<EditedWavSaveReport, FsError> {
    save_edited_audio(
        source_path,
        wav_bytes,
        crate::engine::audio_edit::AudioExportFormat::WavF32,
        mode,
    )
}

/// Removes the regular `.wav` files directly under `dir` whose last change is more than
/// `max_age` before `now`. Failures are ignored; the files are temporary (root ADR 0230).
pub fn remove_stale_wav_files(dir: &Path, max_age: Duration, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let stale = path.extension().is_some_and(|ext| ext == "wav")
            && entry
                .metadata()
                .ok()
                .filter(fs::Metadata::is_file)
                .and_then(|meta| meta.modified().ok())
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age > max_age);
        if stale {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0230_i11_only_stale_wav_files_are_removed() {
        let dir = std::env::temp_dir().join(format!("vx230-stale-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("dir.wav")).unwrap();
        for name in ["1-0.wav", "note.txt"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let hour = Duration::from_secs(3_600);
        let modified = fs::metadata(dir.join("1-0.wav"))
            .unwrap()
            .modified()
            .unwrap();
        remove_stale_wav_files(&dir, hour, modified + hour);
        assert!(dir.join("1-0.wav").exists());
        remove_stale_wav_files(&dir, hour, modified + hour * 2);
        assert!(!dir.join("1-0.wav").exists());
        assert!(dir.join("note.txt").exists() && dir.join("dir.wav").exists());
        remove_stale_wav_files(&dir.join("missing"), hour, modified);
        let _ = fs::remove_dir_all(&dir);
    }

    fn lock_test_config(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vx247-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    /// A child process that another thread starts has a copy of the open lock file until it runs
    /// its program.
    #[test]
    fn adr0247_i1_drop_releases_the_lock_while_a_copy_of_the_file_is_open() {
        let dir = std::env::temp_dir().join(format!("vx247-copy-{}", std::process::id()));
        let path = dir.join("config.toml");
        let lock = ConfigLock::acquire(&path, Duration::ZERO).unwrap();
        let _copy = lock.file.as_ref().unwrap().try_clone().unwrap();

        drop(lock);

        assert!(!is_busy(&ConfigLock::acquire(&path, Duration::ZERO)));
        let _ = fs::remove_dir_all(&dir);
    }

    fn is_busy(result: &Result<ConfigLock, FsError>) -> bool {
        matches!(result, Err(FsError::ConfigBusy { .. }))
    }

    #[test]
    fn adr0247_i1_concurrent_writers_keep_every_change() {
        const WRITERS: usize = 4;
        const CHANGES: usize = 6;
        let path = lock_test_config("writers");
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let path = &path;
                scope.spawn(move || {
                    for i in 0..CHANGES {
                        let lock = ConfigLock::acquire(path, Duration::from_secs(60)).unwrap();
                        let mut config = lock.load_config().unwrap().unwrap_or_default();
                        let id = format!("w{writer}-{i}");
                        config
                            .inputs
                            .push(crate::config::InputDevice::new(&*id, &*id));
                        lock.save_config(&config).unwrap();
                    }
                });
            }
        });
        let config = load_config(&path).unwrap().unwrap();
        assert_eq!(config.inputs.len(), WRITERS * CHANGES);
        let _ = fs::remove_dir_all(base_dir(&path));
    }

    #[test]
    fn adr0247_i4_busy_lock_is_reported_and_the_file_stays() {
        let path = lock_test_config("busy");
        save_config(&path, &VoxidConfig::default()).unwrap();
        let before = fs::read(&path).unwrap();
        let held = ConfigLock::acquire(&path, Duration::ZERO).unwrap();

        assert!(is_busy(&ConfigLock::acquire(&path, Duration::ZERO)));
        let started = Instant::now();
        let wait = Duration::from_millis(50);
        assert!(is_busy(&ConfigLock::acquire(&path, wait)));
        assert!(started.elapsed() >= wait);
        assert_eq!(fs::read(&path).unwrap(), before);
        ConfigLock::acquire_or_unlocked(&path, Duration::ZERO).unwrap();

        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| ConfigLock::acquire(&path, Duration::from_secs(60)));
            std::thread::sleep(CONFIG_LOCK_POLL_INTERVAL * 4);
            assert!(!waiting.is_finished());
            drop(held);
            waiting.join().unwrap().unwrap();
        });
        let _ = fs::remove_dir_all(base_dir(&path));
    }

    /// The test process starts itself as the holder, which `HOLDER_ENV` tells apart.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn adr0247_i5_lock_of_a_killed_process_is_free() {
        const HOLDER_ENV: &str = "VOXID_TEST_ADR0247_HOLD";
        if let Some(path) = std::env::var_os(HOLDER_ENV) {
            let _held = ConfigLock::acquire(Path::new(&path), Duration::ZERO).unwrap();
            fs::write(Path::new(&path).with_extension("ready"), "").unwrap();
            std::thread::sleep(Duration::from_secs(600));
            return;
        }
        let path = lock_test_config("killed");
        let mut holder = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "fs::tests::adr0247_i5_lock_of_a_killed_process_is_free",
            ])
            .env(HOLDER_ENV, &path)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        while !path.with_extension("ready").exists() {
            assert!(holder.try_wait().unwrap().is_none(), "the holder ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        let while_held = ConfigLock::acquire(&path, Duration::ZERO);
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(is_busy(&while_held));
        ConfigLock::acquire(&path, Duration::from_secs(10)).unwrap();
        let _ = fs::remove_dir_all(base_dir(&path));
    }

    #[cfg(unix)]
    #[test]
    fn adr0247_i1_read_only_lock_file_still_locks() {
        use std::os::unix::fs::PermissionsExt;
        let path = lock_test_config("readonly");
        let lock_path = config_lock_path(&path);
        fs::write(&lock_path, "").unwrap();
        fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o444)).unwrap();
        let _held = ConfigLock::acquire(&path, Duration::ZERO).unwrap();
        assert!(is_busy(&ConfigLock::acquire(&path, Duration::ZERO)));
        let _ = fs::remove_dir_all(base_dir(&path));
    }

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
