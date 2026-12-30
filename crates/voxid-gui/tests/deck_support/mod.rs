//! Builders for configurations with BGM deck and foley loop tracks (root ADR 0223), and the end of
//! the additions that run in the background (root ADR 0251).
#![allow(dead_code)]

use std::path::Path;
use std::time::{Duration, Instant};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{AudioTrackConfig, InputDevice, InputSourceKind, VoxidConfig};
use voxid::edit::TrackDeck;
use voxid::player::config::{DeckSet, PlayerConfig, PlayerProfile};
use voxid_gui::app::{DeckAddTarget, VoxidApp};

pub const BGM_INPUT: &str = "bgm-deck";
pub const FOLEY_INPUT: &str = "foley-loops";

/// Pushes the mixer input of `deck` unless the configuration already has one.
pub fn ensure_input(cfg: &mut VoxidConfig, deck: TrackDeck) {
    if cfg
        .inputs
        .iter()
        .any(|d| d.source_kind == deck.source_kind())
    {
        return;
    }
    let (id, name) = match deck {
        TrackDeck::Bgm => (BGM_INPUT, "BGM Deck"),
        TrackDeck::Foley => (FOLEY_INPUT, "Foley Loops"),
    };
    let mut input = InputDevice::new(id, name);
    input.source_kind = deck.source_kind();
    cfg.inputs.push(input);
}

/// Adds a BGM deck track together with the deck's mixer input.
pub fn add_bgm_track(
    cfg: &mut VoxidConfig,
    id: impl Into<String>,
    name: impl Into<String>,
    path: impl Into<String>,
) {
    ensure_input(cfg, TrackDeck::Bgm);
    cfg.bgm_deck.tracks.push(track(id, name, path));
}

/// Adds a foley loop track together with the deck's mixer input.
pub fn add_foley_track(
    cfg: &mut VoxidConfig,
    id: impl Into<String>,
    name: impl Into<String>,
    path: impl Into<String>,
) {
    ensure_input(cfg, TrackDeck::Foley);
    cfg.foley_loops.tracks.push(track(id, name, path));
}

/// Sets the enabled state of the deck's mixer input.
pub fn set_input_enabled(cfg: &mut VoxidConfig, kind: InputSourceKind, enabled: bool) {
    for input in &mut cfg.inputs {
        if input.source_kind == kind {
            input.enabled = enabled;
        }
    }
}

/// Ticks until no asset is being added to a deck and the daemon has the added ones.
pub fn finish_deck_adds(app: &mut VoxidApp) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.is_deck_add_in_progress() {
        assert!(Instant::now() < deadline, "the addition never ends");
        let _ = app.tick_loading();
        std::thread::sleep(Duration::from_millis(2));
    }
    app.finish_loading_audio_for_test();
}

/// Adds an asset to a deck, and returns after the addition has ended.
pub fn add_asset(app: &mut VoxidApp, entry: &AudioAssetEntry, target: DeckAddTarget) {
    app.start_add_asset(entry, target);
    finish_deck_adds(app);
}

/// Adds an asset as a pad of the selected SE queue, and returns after the addition has ended.
pub fn add_se_pad(app: &mut VoxidApp, entry: &AudioAssetEntry) {
    add_asset(app, entry, app.selected_se_pad_target());
}

/// Track ids in order, for asserting on a whole deck at once.
pub fn track_ids(cfg: &VoxidConfig, deck: TrackDeck) -> Vec<String> {
    deck.tracks(cfg).iter().map(|t| t.id.clone()).collect()
}

fn track(
    id: impl Into<String>,
    name: impl Into<String>,
    path: impl Into<String>,
) -> AudioTrackConfig {
    AudioTrackConfig {
        playback_mode: Default::default(),
        id: id.into(),
        name: name.into(),
        path: path.into(),
    }
}

/// Writes `cfg` as the daemon and the player have it (root ADR 0262): the items of the decks go to
/// `player.toml`, and the rest to `config.toml`.
pub fn save_files(config_path: &Path, cfg: &VoxidConfig) {
    let rest = cfg.clone().without_items();
    voxid::fs::save_config(config_path, &rest).unwrap();
    voxid::player::config::save_player_config(config_path, &items_of(cfg)).unwrap();
}

/// What the two files hold together.
pub fn saved_files(config_path: &Path) -> VoxidConfig {
    let config = voxid::fs::load_config(config_path).unwrap().unwrap();
    let player = voxid::player::config::load_player_config(config_path).unwrap();
    voxid::player::diff::with_items(&config, &player.unwrap_or_default())
}

/// Changes both files as `voxid` does: the player that runs in `runtime_dir` changes its own.
pub fn change_files(config_path: &Path, runtime_dir: &Path, change: impl FnOnce(&mut VoxidConfig)) {
    let before = saved_files(config_path);
    let mut after = before.clone();
    change(&mut after);
    let split = voxid::player::diff::SplitChange::between(&before, &after);
    let client = voxid::player::client::PlayerClient::new(config_path, runtime_dir);
    let profile = after.active_config_profile.as_deref();
    let edit = |edits: &[voxid::player::edit::PlayerEdit]| {
        for edit in edits {
            client.edit(profile, edit, Duration::from_secs(60)).unwrap();
        }
    };
    edit(&split.first);
    if let Some(config) = &split.config {
        voxid::fs::save_config(config_path, config).unwrap();
    }
    edit(&split.last);
}

/// The items of `cfg` as the only set of the player, or as those of its configuration profile.
fn items_of(cfg: &VoxidConfig) -> PlayerConfig {
    let decks = DeckSet::from_config(cfg);
    let mut player = PlayerConfig {
        assets: cfg.assets.clone(),
        ..PlayerConfig::default()
    };
    match &cfg.active_config_profile {
        Some(id) => player.profiles.push(PlayerProfile {
            id: id.clone(),
            decks,
        }),
        None => player.decks = decks,
    }
    player
}
