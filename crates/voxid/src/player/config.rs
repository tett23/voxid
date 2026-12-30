//! `player.toml`, which lies next to `config.toml` and which only the player writes, except for
//! the migration (root ADR 0262).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{
    AudioAssetLibraryConfig, BgmDeckConfig, ConfigProfile, FoleyLoopsConfig, LocalBridgeConfig,
    SeButtonConfig, SeQueueConfig, TomlError, ValidationError, VoxidConfig,
    check_asset_dirs_config, check_bgm_and_se_config, check_schema_version,
};
use crate::fs::{FsError, write_private_atomic};

/// Version of the layout of `player.toml`.
pub const PLAYER_SCHEMA_VERSION: u32 = 1;

/// Default port of the HTTP interface for playback, next to that of the daemon.
pub const DEFAULT_PLAYER_HTTP_PORT: u16 = crate::config::DEFAULT_LOCAL_BRIDGE_PORT + 1;

/// Tracks, queues, and pads of one configuration profile.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DeckSet {
    #[serde(default)]
    pub bgm_deck: BgmDeckConfig,
    #[serde(default, skip_serializing_if = "FoleyLoopsConfig::is_empty")]
    pub foley_loops: FoleyLoopsConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub se_queues: Vec<SeQueueConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub se_buttons: Vec<SeButtonConfig>,
}

impl DeckSet {
    /// The tracks, queues, and pads that `config` still holds.
    #[must_use]
    pub fn from_config(config: &VoxidConfig) -> Self {
        Self {
            bgm_deck: config.bgm_deck.clone(),
            foley_loops: config.foley_loops.clone(),
            se_queues: config.se_queues.clone(),
            se_buttons: config.se_buttons.clone(),
        }
        .normalized()
    }

    /// The tracks, queues, and pads that `profile` still holds.
    #[must_use]
    pub fn from_config_profile(profile: &ConfigProfile) -> Self {
        Self {
            bgm_deck: profile.bgm_deck.clone(),
            foley_loops: profile.foley_loops.clone(),
            se_queues: profile.se_queues.clone(),
            se_buttons: profile.se_buttons.clone(),
        }
        .normalized()
    }

    /// Replaces the items of `profile`. An empty set takes them out.
    #[must_use]
    pub fn put_into(self, profile: ConfigProfile) -> ConfigProfile {
        let Self {
            bgm_deck,
            foley_loops,
            se_queues,
            se_buttons,
        } = self;
        ConfigProfile {
            bgm_deck,
            foley_loops,
            se_queues,
            se_buttons,
            ..profile
        }
    }

    /// Queues and pads sorted by id, as in `config.toml`. The tracks keep their order.
    fn normalized(mut self) -> Self {
        self.se_queues.sort_by(|a, b| a.id.cmp(&b.id));
        self.se_buttons.sort_by(|a, b| a.id.cmp(&b.id));
        self
    }
}

/// Tracks, queues, and pads of the configuration profile `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerProfile {
    pub id: String,
    #[serde(default)]
    pub decks: DeckSet,
}

/// Root of `player.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerConfig {
    pub schema_version: u32,
    /// Used while no configuration profile is active.
    #[serde(default)]
    pub decks: DeckSet,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<PlayerProfile>,
    #[serde(default)]
    pub assets: AudioAssetLibraryConfig,
    /// HTTP interface for playback.
    #[serde(default = "default_http")]
    pub http: LocalBridgeConfig,
}

fn default_http() -> LocalBridgeConfig {
    LocalBridgeConfig {
        port: DEFAULT_PLAYER_HTTP_PORT,
        ..LocalBridgeConfig::default()
    }
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            schema_version: PLAYER_SCHEMA_VERSION,
            decks: DeckSet::default(),
            profiles: Vec::new(),
            assets: AudioAssetLibraryConfig::default(),
            http: default_http(),
        }
    }
}

impl PlayerConfig {
    /// The items to play while the configuration profile `active` is in use.
    #[must_use]
    pub fn decks_of(&self, active: Option<&str>) -> Option<&DeckSet> {
        let Some(id) = active else {
            return Some(&self.decks);
        };
        let profile = self.profiles.iter().find(|profile| profile.id == id);
        profile.map(|profile| &profile.decks)
    }

    /// Parses and validates TOML text.
    pub fn from_toml_str(text: &str) -> Result<Self, PlayerConfigError> {
        let config: Self = toml::from_str(text)
            .map_err(|err| PlayerConfigError::Toml(TomlError(err.to_string())))?;
        config.validate().map_err(PlayerConfigError::Invalid)?;
        Ok(config)
    }

    /// Serializes to TOML in canonical order.
    pub fn to_toml_string(&self) -> Result<String, TomlError> {
        toml::to_string(&self.normalized()).map_err(|err| TomlError(err.to_string()))
    }

    /// Returns a copy with the profiles, queues, and pads sorted by id.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let mut copy = self.clone();
        copy.decks = copy.decks.normalized();
        for profile in &mut copy.profiles {
            profile.decks = std::mem::take(&mut profile.decks).normalized();
        }
        copy.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        copy
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        const _: () = assert!(PLAYER_SCHEMA_VERSION == crate::config::SCHEMA_VERSION);
        check_schema_version(self.schema_version)?;
        check_asset_dirs_config(&self.assets.asset_dirs)?;
        crate::config::check_ids(
            crate::config::Collection::PlayerProfiles,
            self.profiles.iter().map(|profile| profile.id.as_str()),
        )?;
        let sets = self.profiles.iter().map(|profile| &profile.decks);
        for decks in std::iter::once(&self.decks).chain(sets) {
            check_bgm_and_se_config(
                &decks.bgm_deck,
                &decks.foley_loops,
                &decks.se_queues,
                &decks.se_buttons,
                &self.http,
            )?;
        }
        Ok(())
    }
}

/// Reason why the text of a `player.toml` cannot be used.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerConfigError {
    Toml(TomlError),
    Invalid(ValidationError),
}

/// Path of `player.toml` next to `config_path`.
#[must_use]
pub fn player_config_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("player.toml")
}

/// Reads and validates `player.toml` next to `config_path`. Returns `Ok(None)` when there is none.
pub fn load_player_config(config_path: &Path) -> Result<Option<PlayerConfig>, FsError> {
    let path = player_config_path(config_path);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(FsError::Io { path, source }),
    };
    match PlayerConfig::from_toml_str(&text) {
        Ok(config) => Ok(Some(config)),
        Err(PlayerConfigError::Toml(source)) => Err(FsError::Toml { path, source }),
        Err(PlayerConfigError::Invalid(source)) => Err(FsError::Invalid { path, source }),
    }
}

/// Validates and replaces `player.toml` next to `config_path`. Only the user can read it, because
/// it may hold the token of the HTTP interface.
pub fn save_player_config(config_path: &Path, config: &PlayerConfig) -> Result<(), FsError> {
    let path = player_config_path(config_path);
    if let Err(source) = config.validate() {
        return Err(FsError::Invalid { path, source });
    }
    let text = match config.to_toml_string() {
        Ok(text) => text,
        Err(source) => return Err(FsError::Toml { path, source }),
    };
    write_private_atomic(&path, text.as_bytes()).map_err(|source| FsError::Io { path, source })
}
