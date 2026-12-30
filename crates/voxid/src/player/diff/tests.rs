//! Tests for root ADR 0262, section 6: a change on the screen becomes edits, in the order of the
//! two files.

use super::*;
use crate::config::{
    AudioAssetCategory, AudioTrackConfig, BgmTransitionMode, FoleyPlaybackMode, InputDevice,
    ManualAudioAsset,
};
use crate::edit::{self, TrackDeck};
use crate::player::config::PlayerProfile;
use crate::player::edit::{EditDeck, ItemOp};

const QUEUE_LEN: usize = 4;

fn with_queue(config: &VoxidConfig, id: &str) -> VoxidConfig {
    edit::add_se_queue_input(config, id, id, QUEUE_LEN).unwrap()
}

fn with_track(config: &VoxidConfig, deck: TrackDeck, name: &str) -> VoxidConfig {
    edit::add_track(config, deck, name, &format!("/{name}.wav"))
        .unwrap()
        .0
}

fn with_pad(config: &VoxidConfig, id: &str, queue: &str) -> VoxidConfig {
    let button = crate::config::SeButtonConfig {
        id: id.to_string(),
        label: id.to_string(),
        queue_id: queue.to_string(),
        asset_path: format!("/{id}.wav"),
        shortcut: None,
    };
    edit::add_se_button(config, button).unwrap()
}

fn full() -> VoxidConfig {
    let mut config = VoxidConfig::default();
    config.inputs.push(InputDevice::new("mic", "Mic"));
    for name in ["a", "b", "c"] {
        config = with_track(&config, TrackDeck::Bgm, name);
    }
    config = with_track(&config, TrackDeck::Foley, "rain");
    config = with_queue(&with_queue(&config, "q1"), "q2");
    config = with_pad(&with_pad(&config, "x", "q1"), "y", "q2");
    config.bgm_deck.active_track_id = Some(config.bgm_deck.tracks[1].id.clone());
    config.normalized()
}

/// Applies the change the way the player and the daemon do, one edit after the other.
fn carry_out(before: &VoxidConfig, change: &SplitChange) -> VoxidConfig {
    let mut player = PlayerConfig {
        decks: DeckSet::from_config(before),
        assets: before.assets.clone(),
        ..PlayerConfig::default()
    };
    for edit in change.edits() {
        player = edit.apply(&player, None).unwrap();
        // The answer to it may have been lost.
        assert_eq!(edit.apply(&player, None).unwrap(), player, "{edit:?}");
    }
    let config = change.config.as_ref().unwrap_or(before);
    with_items(config, &player).normalized()
}

/// Checks the change itself and the way back.
fn assert_moves(before: &VoxidConfig, after: &VoxidConfig) -> SplitChange {
    let (before, after) = (before.normalized(), after.normalized());
    let change = SplitChange::between(&before, &after);
    assert_eq!(carry_out(&before, &change), after);
    let back = SplitChange::between(&after, &before);
    assert_eq!(carry_out(&after, &back), before);
    change
}

#[test]
fn adr0262_one_track_is_one_edit() {
    let before = full();
    let change = assert_moves(&before, &with_track(&before, TrackDeck::Bgm, "d"));
    assert_eq!(change.config, None, "the input is there already");
    assert!(
        matches!(
            change.first.as_slice(),
            [super::super::edit::PlayerEdit::Track {
                deck: EditDeck::Bgm,
                op: ItemOp::Add(_),
                ..
            }]
        ),
        "{change:?}"
    );
    assert_eq!(change.last, []);
}

/// A queue comes before its input, and leaves after it.
#[test]
fn adr0262_a_queue_and_its_input_are_written_in_order() {
    let before = full();
    let after = with_queue(&before, "q3");
    let added = assert_moves(&before, &after);
    assert_eq!(added.first.len(), 1, "{added:?}");
    let config = added.config.expect("the input is new");
    assert!(config.inputs.iter().any(|input| input.id == "q3"));
    assert_eq!(DeckSet::from_config(&config), DeckSet::default());
    assert_eq!(added.last, []);

    let removed = SplitChange::between(&after, &before);
    assert_eq!(removed.first, []);
    assert!(removed.config.is_some());
    assert_eq!(removed.last.len(), 1, "{removed:?}");
}

#[test]
fn adr0262_every_kind_of_change_goes_there_and_back() {
    let before = full();
    type Change = (&'static str, fn(&mut VoxidConfig));
    let changes: [Change; 12] = [
        ("nothing", |_| {}),
        ("first to last", |config| {
            config.bgm_deck.tracks.rotate_left(1);
        }),
        ("reversed", |config| config.bgm_deck.tracks.reverse()),
        ("first removed", |config| {
            config.bgm_deck.tracks.remove(0);
        }),
        ("active removed", |config| {
            config.bgm_deck.tracks.remove(1);
            config.bgm_deck.active_track_id = None;
        }),
        ("another file", |config| {
            config.bgm_deck.tracks[2].path = "/other.wav".to_string();
        }),
        ("another mode", |config| {
            config.foley_loops.tracks[0].playback_mode = FoleyPlaybackMode::OneShot;
        }),
        ("fade", |config| {
            config.bgm_deck.fade_seconds = 3.5;
            config.bgm_deck.transition_mode = BgmTransitionMode::Fade;
        }),
        ("moved between the decks", |config| {
            let track = config.bgm_deck.tracks.remove(0);
            config.foley_loops.tracks.insert(0, track);
        }),
        ("a queue with its pad", |config| {
            config.inputs.retain(|input| input.id != "q1");
            config.se_queues.retain(|queue| queue.id != "q1");
            config.se_buttons.retain(|pad| pad.queue_id != "q1");
        }),
        ("a pad moved to the other queue", |config| {
            config.se_buttons[0].queue_id = "q2".to_string();
            config.se_queues.retain(|queue| queue.id != "q1");
        }),
        ("everything", |config| {
            config.bgm_deck.tracks.clear();
            config.bgm_deck.active_track_id = None;
            config.foley_loops.tracks.clear();
            config.se_buttons.clear();
            config.se_queues.clear();
        }),
    ];
    for (name, make) in changes {
        let mut after = before.clone();
        make(&mut after);
        let change = assert_moves(&before, &after);
        assert_eq!(change.has_edits(), name != "nothing", "{name}");
    }
}

#[test]
fn adr0262_the_asset_library_is_edited_entry_by_entry() {
    let mut before = full();
    before.assets.asset_dirs.bgm = vec!["one".to_string(), "two".to_string()];
    before.assets.manual_assets.push(ManualAudioAsset {
        name: "x".to_string(),
        path: "/x.wav".to_string(),
        category: AudioAssetCategory::Sfx,
    });
    let mut after = before.clone();
    after.assets.asset_dirs.bgm.reverse();
    after.assets.asset_dirs.sfx = vec!["three".to_string()];
    after.assets.manual_assets[0].name = "renamed".to_string();
    let change = assert_moves(&before, &after);
    assert_eq!(change.config, None);
    let mut after = before.clone();
    after.assets = AudioAssetLibraryConfig::default();
    assert_moves(&before, &after);
}

/// The items of the other profile are in `player.toml` already.
#[test]
fn adr0262_a_profile_switch_is_no_edit() {
    let before = full();
    let mut after = VoxidConfig {
        active_config_profile: Some("live".to_string()),
        ..before.clone()
    };
    after.bgm_deck.tracks.clear();
    after.bgm_deck.active_track_id = None;
    let change = SplitChange::between(&before, &after);
    assert!(!change.has_edits(), "{change:?}");
    let config = change.config.expect("the profile is another one");
    let mut player = PlayerConfig::default();
    player.profiles.push(PlayerProfile {
        id: "live".to_string(),
        decks: DeckSet {
            foley_loops: before.foley_loops.clone(),
            ..DeckSet::default()
        },
    });
    let shown = with_items(&config, &player);
    assert_eq!(shown.foley_loops, before.foley_loops);
    assert_eq!(shown.bgm_deck.tracks, [] as [AudioTrackConfig; 0]);
}
