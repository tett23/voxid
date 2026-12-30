//! Moves the audio files of the decks from `config.toml` and `config-profiles/` to `player.toml`
//! (root ADR 0262, section 7). It may stop anywhere; the next run does the rest.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::config::{
    DEFAULT_PLAYER_HTTP_PORT, DeckSet, PlayerConfig, PlayerProfile, load_player_config,
    player_config_path, save_player_config,
};
use crate::config::{
    AudioAssetLibraryConfig, ConfigProfile, LocalBridgeConfig, VoxidConfig,
    is_valid_config_profile_id,
};
use crate::fs::{ConfigLock, FsError, base_dir, load_config_profile, save_config_profile};

/// Added to the names of `config.toml` and `config-profiles` for the copies from before the move.
const BACKUP_SUFFIX: &str = ".pre-adr0262.bak";
/// Added to the name of a file whose items an older version wrote after the move.
const OLDER_VERSION_SUFFIX: &str = ".older-version.bak";
const PROFILES_DIR: &str = "config-profiles";

/// What a run of [`migrate`] did.
#[derive(Debug)]
pub struct PlayerMigration {
    /// The current `player.toml`.
    pub player: PlayerConfig,
    /// There was no `player.toml` before.
    pub is_first: bool,
    /// Items have left `config.toml` or a profile.
    pub has_moved: bool,
    /// Profiles taken in although `player.toml` existed. An older version made them.
    pub added_profiles: Vec<String>,
    /// Files from which items were removed that differ from those of `player.toml`. An older
    /// version wrote them after the move. To be shown once; the next run finds nothing.
    pub discarded_from: Vec<PathBuf>,
    /// Profiles that cannot be read. They are left as they are and tried again by the next run.
    pub unread_profiles: Vec<FsError>,
}

impl PlayerMigration {
    /// There is nothing to move. The first change makes `player.toml`.
    fn new_installation(unread_profiles: Vec<FsError>) -> Self {
        Self {
            player: PlayerConfig::default(),
            is_first: true,
            has_moved: false,
            added_profiles: Vec::new(),
            discarded_from: Vec::new(),
            unread_profiles,
        }
    }

    /// What the user should know, once.
    #[must_use]
    pub fn notices(&self) -> Vec<String> {
        let mut notices = Vec::new();
        if self.is_first && self.has_moved {
            notices.push(
                "the audio files of the decks have moved from config.toml to player.toml; \
                 copies of the old files end in .pre-adr0262.bak"
                    .to_string(),
            );
        }
        for path in &self.discarded_from {
            notices.push(format!(
                "removed the audio files of the decks that an older version had written to {}; \
                 player.toml has the current ones, and a copy of the file ends in \
                 .older-version.bak, or in .pre-adr0262.bak when it is as before the move",
                path.display()
            ));
        }
        for error in &self.unread_profiles {
            notices.push(format!(
                "a configuration profile was left out of the move to player.toml: {error}"
            ));
        }
        notices
    }
}

/// Steps after which a test stops the migration.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    ConfigBackedUp,
    ProfilesBackedUp,
    PlayerWritten,
    ConfigStripped,
    ProfileStripped,
}

/// Moves what is left to move. Every new version of the GUI, the CLI, and the player must call it
/// under the lock before it writes any configuration. The daemon does not write any.
///
/// Changes nothing when `config.toml` or `player.toml` cannot be read.
pub fn migrate(lock: &ConfigLock) -> Result<PlayerMigration, FsError> {
    migrate_until(lock, |_| Ok(()))
}

/// Takes the lock and calls [`migrate`], unless there is no file yet. A new installation then gets
/// neither a directory nor a lock file from being started (root ADR 0218).
pub fn migrate_files(config_path: &Path, wait: Duration) -> Result<PlayerMigration, FsError> {
    let has_file = config_path.exists()
        || profiles_dir(config_path).exists()
        || player_config_path(config_path).exists();
    if has_file {
        migrate(&ConfigLock::acquire(config_path, wait)?)
    } else {
        Ok(PlayerMigration::new_installation(Vec::new()))
    }
}

/// Whether `config.toml` and the profiles hold no items any more, so that writing them loses none.
/// A profile that cannot be read does not count. Changes nothing, and needs no lock.
pub fn is_moved(config_path: &Path) -> Result<bool, FsError> {
    let has_items = crate::fs::load_config(config_path)?.is_some_and(|config| {
        DeckSet::from_config(&config) != DeckSet::default()
            || config.assets != AudioAssetLibraryConfig::default()
    });
    let (profiles, _) = read_profiles(config_path)?;
    let mut decks = profiles.iter().map(DeckSet::from_config_profile);
    Ok(!has_items && decks.all(|decks| decks == DeckSet::default()))
}

/// `after` runs after each step, and an error from it ends the migration.
fn migrate_until(
    lock: &ConfigLock,
    mut after: impl FnMut(Step) -> Result<(), FsError>,
) -> Result<PlayerMigration, FsError> {
    let config_path = lock.config_path();
    let existing = load_player_config(config_path)?;
    let config = lock.load_config()?;
    let (profiles, unread_profiles) = read_profiles(config_path)?;
    let is_first = existing.is_none();
    if is_first && config.is_none() && profiles.is_empty() {
        return Ok(PlayerMigration::new_installation(unread_profiles));
    }

    let mut player = match existing {
        Some(player) => player,
        None => {
            back_up_file(config_path, BACKUP_SUFFIX)?;
            after(Step::ConfigBackedUp)?;
            back_up_dir(&profiles_dir(config_path))?;
            after(Step::ProfilesBackedUp)?;
            config.as_ref().map(new_player_config).unwrap_or_default()
        }
    };

    let mut added_profiles = Vec::new();
    let active = config.as_ref().and_then(|config| {
        let id = config.active_config_profile.as_deref()?;
        // `config.toml` holds the newest items of the active profile.
        Some((id, DeckSet::from_config(config)))
    });
    let others = profiles
        .iter()
        .map(|profile| (profile.id.as_str(), DeckSet::from_config_profile(profile)));
    for (id, decks) in active.into_iter().chain(others) {
        if player.decks_of(Some(id)).is_none() {
            let id = id.to_string();
            added_profiles.push(id.clone());
            player.profiles.push(PlayerProfile { id, decks });
        }
    }
    let player = player.normalized();
    if is_first || !added_profiles.is_empty() {
        save_player_config(config_path, &player)?;
        // The items must not leave the other files before this one is safe.
        sync_dir(config_path)?;
        after(Step::PlayerWritten)?;
    }

    let mut discarded_from = Vec::new();
    let mut has_moved = false;
    if let Some(mut config) = config {
        let decks = DeckSet::from_config(&config);
        let assets = std::mem::take(&mut config.assets);
        if decks != DeckSet::default() || assets != AudioAssetLibraryConfig::default() {
            let moved = player.decks_of(config.active_config_profile.as_deref());
            if moved != Some(&decks) || player.assets != assets {
                discarded_from.push(config_path.to_path_buf());
                if !is_first {
                    keep_older_version(config_path, &backup_path(config_path))?;
                }
            }
            has_moved = true;
            lock.save_config(&config.without_items())?;
            after(Step::ConfigStripped)?;
        }
    }
    for profile in profiles {
        let decks = DeckSet::from_config_profile(&profile);
        if decks == DeckSet::default() {
            continue;
        }
        if player.decks_of(Some(&profile.id)) != Some(&decks) {
            let path = crate::fs::config_profile_path(config_path, &profile.id)?;
            if !is_first {
                let copies = backup_path(&profiles_dir(config_path));
                keep_older_version(&path, &copies.join(format!("{}.toml", profile.id)))?;
            }
            discarded_from.push(path);
        }
        has_moved = true;
        save_config_profile(lock, &DeckSet::default().put_into(profile))?;
        after(Step::ProfileStripped)?;
    }
    if is_first {
        // They were moved just now, so nothing is new and nothing was lost.
        added_profiles.clear();
        discarded_from.clear();
    }
    Ok(PlayerMigration {
        player,
        is_first,
        has_moved,
        added_profiles,
        discarded_from,
        unread_profiles,
    })
}

fn new_player_config(config: &VoxidConfig) -> PlayerConfig {
    let bridge = &config.local_bridge;
    PlayerConfig {
        decks: DeckSet::from_config(config),
        assets: config.assets.clone(),
        http: LocalBridgeConfig {
            // Both interfaces listen at the same time.
            port: if bridge.port == DEFAULT_PLAYER_HTTP_PORT {
                DEFAULT_PLAYER_HTTP_PORT + 1
            } else {
                DEFAULT_PLAYER_HTTP_PORT
            },
            ..bridge.clone()
        },
        ..PlayerConfig::default()
    }
}

fn profiles_dir(config_path: &Path) -> PathBuf {
    base_dir(config_path).join(PROFILES_DIR)
}

/// Every profile that can be read, sorted by id, and the errors of the others.
fn read_profiles(config_path: &Path) -> Result<(Vec<ConfigProfile>, Vec<FsError>), FsError> {
    let (mut profiles, mut errors) = (Vec::new(), Vec::new());
    let files = read_files(&profiles_dir(config_path))?.unwrap_or_default();
    for name in files.keys() {
        let Some(id) = name.strip_suffix(".toml") else {
            continue;
        };
        // Temporary files of a write that was cut off start with a dot.
        if !is_valid_config_profile_id(id) {
            continue;
        }
        match load_config_profile(config_path, id) {
            Ok(profile) => profiles.push(profile),
            Err(err) => errors.push(err),
        }
    }
    Ok((profiles, errors))
}

/// Contents of the files directly in `dir` by name, or `None` when there is no such directory.
fn read_files(dir: &Path) -> Result<Option<BTreeMap<String, Vec<u8>>>, FsError> {
    let io_error = |source| FsError::Io {
        path: dir.to_path_buf(),
        source,
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(source)),
    };
    let mut files = BTreeMap::new();
    for entry in entries {
        let path = entry.map_err(io_error)?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.is_file() {
            let bytes = fs::read(&path).map_err(|source| FsError::Io {
                path: path.clone(),
                source,
            })?;
            files.insert(name.to_string(), bytes);
        }
    }
    Ok(Some(files))
}

/// Path of the copy of `path` from before the move.
#[must_use]
pub fn backup_path(path: &Path) -> PathBuf {
    with_suffix(path, BACKUP_SUFFIX)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Makes room for a new backup without losing an older one, which a user who went back to an older
/// version may still have.
fn set_older_backup_aside(backup: &Path) -> io::Result<()> {
    let mut number = 1;
    loop {
        let aside = with_suffix(backup, &format!(".{number}"));
        if fs::symlink_metadata(&aside).is_err() {
            return fs::rename(backup, aside);
        }
        number += 1;
    }
}

/// Copies a file whose items are about to go, unless `first_copy` from before the move is the same.
fn keep_older_version(path: &Path, first_copy: &Path) -> Result<(), FsError> {
    let is_same = fs::read(first_copy).is_ok_and(|first| fs::read(path).is_ok_and(|t| t == first));
    if is_same {
        return Ok(());
    }
    back_up_file(path, OLDER_VERSION_SUFFIX)
}

fn back_up_file(path: &Path, suffix: &str) -> Result<(), FsError> {
    let backup = with_suffix(path, suffix);
    let copy = || -> io::Result<()> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        match fs::read(&backup) {
            Ok(older) if older == bytes => return Ok(()),
            Ok(_) => set_older_backup_aside(&backup)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        crate::fs::write_private_atomic(&backup, &bytes)?;
        // Going back gives the file its access rights again.
        fs::set_permissions(&backup, fs::metadata(path)?.permissions())
    };
    copy().map_err(|source| FsError::Io {
        path: backup.clone(),
        source,
    })
}

fn back_up_dir(dir: &Path) -> Result<(), FsError> {
    let Some(files) = read_files(dir)? else {
        return Ok(());
    };
    let backup = backup_path(dir);
    let older = read_files(&backup)?;
    if older.as_ref() == Some(&files) {
        return Ok(());
    }
    let copy = || -> io::Result<()> {
        // Complete before it gets its name, so that a backup is never a part of one.
        let partial = with_suffix(&backup, ".tmp");
        match fs::remove_dir_all(&partial) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        fs::create_dir(&partial)?;
        for name in files.keys() {
            let target = partial.join(name);
            fs::copy(dir.join(name), &target)?;
            fs::OpenOptions::new()
                .append(true)
                .open(&target)?
                .sync_all()?;
        }
        if older.is_some() {
            set_older_backup_aside(&backup)?;
        }
        fs::rename(&partial, &backup)
    };
    copy().map_err(|source| FsError::Io {
        path: backup.clone(),
        source,
    })
}

/// Makes the rename of `player.toml` last before the other files change.
#[cfg(unix)]
fn sync_dir(config_path: &Path) -> Result<(), FsError> {
    let dir = base_dir(config_path);
    fs::File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(|source| FsError::Io {
            path: player_config_path(config_path),
            source,
        })
}

/// Windows cannot open a directory as a file; the rename itself is written through its journal.
#[cfg(not(unix))]
fn sync_dir(_config_path: &Path) -> Result<(), FsError> {
    let _ = player_config_path;
    Ok(())
}

#[cfg(test)]
mod tests;
