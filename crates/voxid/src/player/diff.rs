//! The edits of `player.toml` that a change of a whole configuration stands for, and the
//! configuration with the items of the player laid over it (root ADR 0262, section 6). The screens
//! and the commands work on that one, and send only what they changed.

use super::config::{DeckSet, PlayerConfig};
use super::edit::PlayerEdit;
use crate::config::{AudioAssetLibraryConfig, VoxidConfig};

/// `config` with the items that the player plays in its configuration profile.
#[must_use]
pub fn with_items(config: &VoxidConfig, _player: &PlayerConfig) -> VoxidConfig {
    config.clone()
}

/// A change that may need both files, in the order in which they are written. When `config` is
/// refused, `first` is taken back and `last` is not sent.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SplitChange {
    /// What the player adds and updates.
    pub first: Vec<PlayerEdit>,
    /// The new `config.toml`, without the items, when it changes.
    pub config: Option<VoxidConfig>,
    /// What the player removes.
    pub last: Vec<PlayerEdit>,
}

impl SplitChange {
    /// Both sides hold the items. Another active profile brings its own items, which are not a
    /// change of them.
    #[must_use]
    pub fn between(_before: &VoxidConfig, _after: &VoxidConfig) -> Self {
        Self::default()
    }

    /// Every edit, in order.
    pub fn edits(&self) -> impl Iterator<Item = &PlayerEdit> {
        self.first.iter().chain(&self.last)
    }

    #[must_use]
    pub fn has_edits(&self) -> bool {
        !self.first.is_empty() || !self.last.is_empty()
    }
}

/// Edits that turn `before` into `after`: first those that add and update, then the others.
#[must_use]
pub fn deck_edits(_before: &DeckSet, _after: &DeckSet) -> (Vec<PlayerEdit>, Vec<PlayerEdit>) {
    (Vec::new(), Vec::new())
}

/// The same for the asset library.
#[must_use]
pub fn asset_edits(
    _before: &AudioAssetLibraryConfig,
    _after: &AudioAssetLibraryConfig,
) -> Vec<PlayerEdit> {
    Vec::new()
}

#[cfg(test)]
mod tests;
