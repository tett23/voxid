//! One change of `player.toml` (root ADR 0262). Applying the same change twice in a row gives the
//! same result as applying it once, because the answer to the first one may be lost.

use serde::{Deserialize, Serialize};

use super::config::{DeckSet, PlayerConfig, PlayerProfile};
use crate::config::{
    AudioAssetCategory, AudioAssetLibraryConfig, AudioTrackConfig, BgmTransitionMode,
    ManualAudioAsset, SeButtonConfig, SeQueueConfig, is_valid_config_profile_id,
};

/// Deck of a track in a [`PlayerEdit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditDeck {
    Bgm,
    Foley,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PlayerEdit {
    Track {
        deck: EditDeck,
        id: String,
        op: ItemOp<AudioTrackConfig>,
    },
    SeButton {
        id: String,
        op: ItemOp<SeButtonConfig>,
    },
    /// Removing a queue also removes its pads.
    SeQueue {
        id: String,
        op: ItemOp<SeQueueConfig>,
    },
    BgmDeck {
        active_track_id: Option<String>,
        transition_mode: BgmTransitionMode,
        fade_seconds: f32,
    },
    Assets(AssetsEdit),
    Profile {
        id: String,
        op: ProfileOp,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ItemOp<T> {
    /// Adds the item at the end. Does nothing when the id is already there.
    Add(T),
    /// Replaces the whole item.
    Update(T),
    /// Moves the item to this place in the list as it is afterwards, or to the end.
    MoveTo(usize),
    /// Does nothing when the item is gone.
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssetsEdit {
    /// Adds a file, or replaces the entry of the same path.
    Register(ManualAudioAsset),
    Unregister {
        path: String,
    },
    AddDir {
        category: AudioAssetCategory,
        dir: String,
    },
    RemoveDir {
        category: AudioAssetCategory,
        dir: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileOp {
    /// Copies the items in use to the profile, which may be new.
    Save,
    /// Makes the profile a copy of `from`.
    CopyOf {
        from: String,
    },
    Rename {
        to: String,
    },
    /// Keeps the items for use without a profile when the profile is in use.
    Remove,
}

/// Reason why an edit was refused. Nothing has changed then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRefusal(pub String);

impl std::fmt::Display for EditRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

trait Item: Clone + PartialEq {
    fn id(&self) -> &str;
}

impl Item for AudioTrackConfig {
    fn id(&self) -> &str {
        &self.id
    }
}

impl Item for SeButtonConfig {
    fn id(&self) -> &str {
        &self.id
    }
}

impl Item for SeQueueConfig {
    fn id(&self) -> &str {
        &self.id
    }
}

fn apply_op<T: Item>(op: &ItemOp<T>, items: &mut Vec<T>, id: &str) -> Result<(), EditRefusal> {
    if let ItemOp::Add(item) | ItemOp::Update(item) = op
        && item.id() != id
    {
        return Err(EditRefusal(format!(
            "the change of `{id}` carries `{}`",
            item.id()
        )));
    }
    let place = items.iter().position(|item| item.id() == id);
    match (op, place) {
        (ItemOp::Add(item), None) => items.push(item.clone()),
        (ItemOp::Update(item), Some(place)) => items[place] = item.clone(),
        (ItemOp::MoveTo(target), Some(place)) => {
            let item = items.remove(place);
            items.insert((*target).min(items.len()), item);
        }
        (ItemOp::Remove, Some(place)) => {
            items.remove(place);
        }
        (ItemOp::Add(_), Some(_)) | (ItemOp::Remove, None) => {}
        (ItemOp::Update(_) | ItemOp::MoveTo(_), None) => {
            return Err(EditRefusal(format!("`{id}` does not exist")));
        }
    }
    Ok(())
}

impl PlayerEdit {
    /// Returns `config` with this change. `profile` is the configuration profile whose items
    /// change, or `None` for the items in use without one.
    pub fn apply(
        &self,
        config: &PlayerConfig,
        profile: Option<&str>,
    ) -> Result<PlayerConfig, EditRefusal> {
        let mut next = config.clone();
        match self {
            Self::Assets(edit) => edit.apply(&mut next),
            Self::Profile { id, op } => op.apply(&mut next, id, profile)?,
            Self::Track { deck, id, op } => {
                let decks = decks_mut(&mut next, profile)?;
                match deck {
                    EditDeck::Bgm => {
                        apply_op(op, &mut decks.bgm_deck.tracks, id)?;
                        let active = decks.bgm_deck.active_track_id.as_deref();
                        if active.is_some_and(|active| !decks.bgm_deck.has_track(active)) {
                            decks.bgm_deck.active_track_id = None;
                        }
                    }
                    EditDeck::Foley => apply_op(op, &mut decks.foley_loops.tracks, id)?,
                }
            }
            Self::SeButton { id, op } => {
                apply_op(op, &mut decks_mut(&mut next, profile)?.se_buttons, id)?;
            }
            Self::SeQueue { id, op } => {
                let decks = decks_mut(&mut next, profile)?;
                apply_op(op, &mut decks.se_queues, id)?;
                if matches!(op, ItemOp::Remove) {
                    decks.se_buttons.retain(|button| button.queue_id != *id);
                }
            }
            Self::BgmDeck {
                active_track_id,
                transition_mode,
                fade_seconds,
            } => {
                let deck = &mut decks_mut(&mut next, profile)?.bgm_deck;
                deck.active_track_id.clone_from(active_track_id);
                deck.transition_mode = *transition_mode;
                deck.fade_seconds = *fade_seconds;
            }
        }
        next.validate()
            .map_err(|err| EditRefusal(err.to_string()))?;
        Ok(next.normalized())
    }
}

fn decks_mut<'a>(
    config: &'a mut PlayerConfig,
    profile: Option<&str>,
) -> Result<&'a mut DeckSet, EditRefusal> {
    let Some(id) = profile else {
        return Ok(&mut config.decks);
    };
    let found = config.profiles.iter_mut().find(|known| known.id == id);
    found
        .map(|profile| &mut profile.decks)
        .ok_or_else(|| unknown_profile(id))
}

fn unknown_profile(id: &str) -> EditRefusal {
    EditRefusal(format!("the player has no profile `{id}`"))
}

fn dirs_of(assets: &mut AudioAssetLibraryConfig, category: AudioAssetCategory) -> &mut Vec<String> {
    match category {
        AudioAssetCategory::Bgm => &mut assets.asset_dirs.bgm,
        AudioAssetCategory::Sfx => &mut assets.asset_dirs.sfx,
        AudioAssetCategory::Recorded => &mut assets.asset_dirs.recorded,
    }
}

impl AssetsEdit {
    fn apply(&self, config: &mut PlayerConfig) {
        let assets = &mut config.assets;
        match self {
            Self::AddDir { category, dir } => {
                let dirs = dirs_of(assets, *category);
                if !dirs.contains(dir) {
                    dirs.push(dir.clone());
                }
            }
            Self::RemoveDir { category, dir } => {
                dirs_of(assets, *category).retain(|known| known != dir)
            }
            Self::Register(asset) => {
                let known = &mut assets.manual_assets;
                match known.iter_mut().find(|known| known.path == asset.path) {
                    Some(known) => known.clone_from(asset),
                    None => known.push(asset.clone()),
                }
            }
            Self::Unregister { path } => {
                assets.manual_assets.retain(|known| known.path != *path);
            }
        }
    }
}

impl ProfileOp {
    fn apply(
        &self,
        config: &mut PlayerConfig,
        id: &str,
        active: Option<&str>,
    ) -> Result<(), EditRefusal> {
        let place = config.profiles.iter().position(|known| known.id == id);
        let decks_of = |config: &PlayerConfig, id: Option<&str>| {
            let decks = config.decks_of(id).cloned();
            decks.ok_or_else(|| unknown_profile(id.unwrap_or_default()))
        };
        match self {
            Self::Save | Self::CopyOf { .. } => {
                let decks = match self {
                    Self::CopyOf { from } => decks_of(config, Some(from))?,
                    _ => decks_of(config, active)?,
                };
                check_profile_id(id)?;
                match place {
                    Some(place) => config.profiles[place].decks = decks,
                    None => config.profiles.push(PlayerProfile {
                        id: id.to_string(),
                        decks,
                    }),
                }
            }
            Self::Rename { to } => {
                check_profile_id(to)?;
                let is_taken = config.profiles.iter().any(|known| known.id == *to);
                match place {
                    // The same change may have been applied before.
                    None if is_taken => {}
                    None => return Err(unknown_profile(id)),
                    Some(_) if to == id => {}
                    Some(_) if is_taken => {
                        return Err(EditRefusal(format!("the profile `{to}` already exists")));
                    }
                    Some(place) => config.profiles[place].id.clone_from(to),
                }
            }
            Self::Remove => {
                if let Some(place) = place {
                    let removed = config.profiles.remove(place);
                    if active == Some(id) {
                        config.decks = removed.decks;
                    }
                }
            }
        }
        Ok(())
    }
}

fn check_profile_id(id: &str) -> Result<(), EditRefusal> {
    if is_valid_config_profile_id(id) {
        Ok(())
    } else {
        Err(EditRefusal(format!("`{id}` is not a profile id")))
    }
}

#[cfg(test)]
mod tests;
