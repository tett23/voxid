//! Builders for configurations with BGM deck and foley loop tracks (root ADR 0223), and the end of
//! the additions that run in the background (root ADR 0251).
#![allow(dead_code)]

use std::time::{Duration, Instant};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{AudioTrackConfig, InputDevice, InputSourceKind, VoxidConfig};
use voxid::edit::TrackDeck;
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
