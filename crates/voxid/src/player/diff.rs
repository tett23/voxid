//! The edits of `player.toml` that a change of a whole configuration stands for, and the
//! configuration with the items of the player laid over it (root ADR 0262, section 6). The screens
//! and the commands work on that one, and send only what they changed.

use super::config::{DeckSet, PlayerConfig};
use super::edit::{AssetsEdit, EditDeck, ItemOp, PlayerEdit};
use crate::config::{
    AudioAssetCategory, AudioAssetLibraryConfig, AudioTrackConfig, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};

/// `config` with the items that the player plays in its configuration profile. There are none in a
/// profile that the player does not know yet.
#[must_use]
pub fn with_items(config: &VoxidConfig, player: &PlayerConfig) -> VoxidConfig {
    let decks = player.decks_of(config.active_config_profile.as_deref());
    let DeckSet {
        bgm_deck,
        foley_loops,
        se_queues,
        se_buttons,
    } = decks.cloned().unwrap_or_default();
    VoxidConfig {
        bgm_deck,
        foley_loops,
        se_queues,
        se_buttons,
        assets: player.assets.clone(),
        ..config.clone()
    }
}

/// A change that may need both files, in the order in which they are written. When `config` is
/// refused, `first` is taken back and `last` is not sent.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SplitChange {
    /// What the player adds and updates.
    pub first: Vec<PlayerEdit>,
    /// The new `config.toml`, without the items, when it changes.
    pub config: Option<VoxidConfig>,
    /// What the player removes, and the order of what is left.
    pub last: Vec<PlayerEdit>,
}

impl SplitChange {
    /// Both sides hold the items. Another active profile brings its own items, which are not a
    /// change of them.
    #[must_use]
    pub fn between(before: &VoxidConfig, after: &VoxidConfig) -> Self {
        let rest = |config: &VoxidConfig| config.clone().without_items().normalized();
        let config = rest(after);
        let config = (config != rest(before)).then_some(config);
        let mut change = Self {
            config,
            ..Self::default()
        };
        if before.active_config_profile == after.active_config_profile {
            let (decks_before, decks) = (DeckSet::from_config(before), DeckSet::from_config(after));
            (change.first, change.last) = deck_edits(&decks_before, &decks);
        }
        change
            .first
            .extend(asset_edits(&before.assets, &after.assets));
        change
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

/// Edits that turn `before` into `after`: first those that add and update, then the others. An item
/// that moves to the other deck is in both for a moment, and never in none.
#[must_use]
pub fn deck_edits(before: &DeckSet, after: &DeckSet) -> (Vec<PlayerEdit>, Vec<PlayerEdit>) {
    let (mut first, mut last) = (Vec::new(), Vec::new());
    let queue = |id: &str, op| PlayerEdit::SeQueue {
        id: id.to_string(),
        op,
    };
    let queues = item_edits(&before.se_queues, &after.se_queues, queue_id, queue);
    first.extend(queues.upserts);
    let pad = |id: &str, op| PlayerEdit::SeButton {
        id: id.to_string(),
        op,
    };
    let pads = item_edits(&before.se_buttons, &after.se_buttons, pad_id, pad);
    first.extend(pads.upserts);
    last.extend(pads.removals);
    // A queue takes the pads with it that still belong to it.
    last.extend(queues.removals);

    let mut orders = Vec::new();
    for (deck, before, after) in [
        (
            EditDeck::Bgm,
            &before.bgm_deck.tracks,
            &after.bgm_deck.tracks,
        ),
        (
            EditDeck::Foley,
            &before.foley_loops.tracks,
            &after.foley_loops.tracks,
        ),
    ] {
        let track = |id: &str, op| PlayerEdit::Track {
            deck,
            id: id.to_string(),
            op,
        };
        let edits = item_edits(before, after, track_id, track);
        first.extend(edits.upserts);
        last.extend(edits.removals);
        orders.extend(order_edits(before, after, deck));
    }
    last.extend(orders);

    let (old, new) = (&before.bgm_deck, &after.bgm_deck);
    // Removing the selected track also ends its selection.
    let selected = old
        .active_track_id
        .as_deref()
        .filter(|id| new.has_track(id));
    if (selected, old.transition_mode, old.fade_seconds)
        != (
            new.active_track_id.as_deref(),
            new.transition_mode,
            new.fade_seconds,
        )
    {
        last.push(PlayerEdit::BgmDeck {
            active_track_id: new.active_track_id.clone(),
            transition_mode: new.transition_mode,
            fade_seconds: new.fade_seconds,
        });
    }
    (first, last)
}

fn track_id(track: &AudioTrackConfig) -> &str {
    &track.id
}

fn queue_id(queue: &SeQueueConfig) -> &str {
    &queue.id
}

fn pad_id(pad: &SeButtonConfig) -> &str {
    &pad.id
}

struct ItemEdits {
    upserts: Vec<PlayerEdit>,
    removals: Vec<PlayerEdit>,
}

fn item_edits<T: Clone + PartialEq>(
    before: &[T],
    after: &[T],
    id_of: fn(&T) -> &str,
    edit: impl Fn(&str, ItemOp<T>) -> PlayerEdit,
) -> ItemEdits {
    let find = |items: &[T], id: &str| items.iter().find(|item| id_of(item) == id).cloned();
    let upserts = after.iter().filter_map(|item| {
        let op = match find(before, id_of(item)) {
            None => ItemOp::Add(item.clone()),
            Some(old) if old != *item => ItemOp::Update(item.clone()),
            Some(_) => return None,
        };
        Some(edit(id_of(item), op))
    });
    let removals = before
        .iter()
        .filter(|item| find(after, id_of(item)).is_none())
        .map(|item| edit(id_of(item), ItemOp::Remove));
    ItemEdits {
        upserts: upserts.collect(),
        removals: removals.collect(),
    }
}

/// Moves that bring the tracks into the order of `after`, once the others are gone and the new
/// ones are at the end.
fn order_edits(
    before: &[AudioTrackConfig],
    after: &[AudioTrackConfig],
    deck: EditDeck,
) -> Vec<PlayerEdit> {
    let has = |items: &[AudioTrackConfig], id: &str| items.iter().any(|item| item.id == id);
    let kept = before.iter().filter(|item| has(after, &item.id));
    let added = after.iter().filter(|item| !has(before, &item.id));
    let mut order: Vec<&str> = kept.chain(added).map(track_id).collect();
    let wanted: Vec<&str> = after.iter().map(track_id).collect();
    let mut moves = Vec::new();
    while order != wanted {
        let Some(place) = order.iter().zip(&wanted).position(|(a, b)| a != b) else {
            break;
        };
        // One item dragged down is one move, as is one dragged up.
        let (id, to) = match wanted.iter().position(|id| *id == order[place]) {
            Some(to) if order.get(place + 1) == wanted.get(place) => (order[place], to),
            _ => (wanted[place], place),
        };
        order.retain(|known| *known != id);
        order.insert(to.min(order.len()), id);
        moves.push(PlayerEdit::Track {
            deck,
            id: id.to_string(),
            op: ItemOp::MoveTo(to),
        });
    }
    moves
}

/// The same for the asset library.
#[must_use]
pub fn asset_edits(
    before: &AudioAssetLibraryConfig,
    after: &AudioAssetLibraryConfig,
) -> Vec<PlayerEdit> {
    let mut edits = Vec::new();
    let paths = |assets: &AudioAssetLibraryConfig| -> Vec<String> {
        let entries = assets.manual_assets.iter();
        entries.map(|entry| entry.path.clone()).collect()
    };
    let (kept, dropped) = kept_and_dropped(&paths(before), &paths(after));
    edits.extend(
        dropped
            .into_iter()
            .map(|path| AssetsEdit::Unregister { path }),
    );
    for asset in &after.manual_assets {
        let same = kept.contains(&asset.path) && before.manual_assets.contains(asset);
        if !same {
            edits.push(AssetsEdit::Register(asset.clone()));
        }
    }
    let (old, new) = (&before.asset_dirs, &after.asset_dirs);
    for (category, old, new) in [
        (AudioAssetCategory::Bgm, &old.bgm, &new.bgm),
        (AudioAssetCategory::Sfx, &old.sfx, &new.sfx),
        (AudioAssetCategory::Recorded, &old.recorded, &new.recorded),
    ] {
        let (kept, dropped) = kept_and_dropped(old, new);
        let removals = dropped.into_iter();
        edits.extend(removals.map(|dir| AssetsEdit::RemoveDir { category, dir }));
        for dir in new.iter().filter(|dir| !kept.contains(dir)) {
            edits.push(AssetsEdit::AddDir {
                category,
                dir: dir.clone(),
            });
        }
    }
    edits.into_iter().map(PlayerEdit::Assets).collect()
}

/// The entries that stay, which are the start of `after`, and those that go. New entries come at
/// the end, so an entry after which something else is missing goes and comes back.
fn kept_and_dropped(before: &[String], after: &[String]) -> (Vec<String>, Vec<String>) {
    let mut wanted = after.iter();
    let mut next = wanted.next();
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    for entry in before {
        if Some(entry) == next {
            kept.push(entry.clone());
            next = wanted.next();
        } else {
            dropped.push(entry.clone());
        }
    }
    (kept, dropped)
}

#[cfg(test)]
mod tests;
