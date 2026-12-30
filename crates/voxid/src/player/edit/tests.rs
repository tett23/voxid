//! Tests for root ADR 0262 `I3`: what an edit does, alone and twice.

use super::*;

fn track(id: &str) -> AudioTrackConfig {
    AudioTrackConfig {
        id: id.to_string(),
        name: id.to_string(),
        path: format!("/{id}.wav"),
        playback_mode: crate::config::FoleyPlaybackMode::Loop,
    }
}

fn config() -> PlayerConfig {
    let mut config = PlayerConfig::default();
    config.decks.bgm_deck.tracks = vec![track("a"), track("b"), track("c")];
    config.decks.bgm_deck.active_track_id = Some("b".to_string());
    config.decks.se_queues.push(SeQueueConfig {
        id: "q".to_string(),
        name: "Q".to_string(),
        max_queue_len: 2,
    });
    config.decks.se_buttons.push(SeButtonConfig {
        id: "x".to_string(),
        label: "x".to_string(),
        queue_id: "q".to_string(),
        asset_path: "/x.wav".to_string(),
        shortcut: None,
    });
    config.profiles.push(PlayerProfile {
        id: "live".to_string(),
        decks: DeckSet::default(),
    });
    config.normalized()
}

fn on_track(id: &str, op: ItemOp<AudioTrackConfig>) -> PlayerEdit {
    PlayerEdit::Track {
        deck: EditDeck::Bgm,
        id: id.to_string(),
        op,
    }
}

fn on_profile(id: &str, op: ProfileOp) -> PlayerEdit {
    PlayerEdit::Profile {
        id: id.to_string(),
        op,
    }
}

fn ids(config: &PlayerConfig) -> Vec<&str> {
    let tracks = config.decks.bgm_deck.tracks.iter();
    tracks.map(|track| track.id.as_str()).collect()
}

#[test]
fn adr0262_i3_the_same_edit_twice_is_one_edit() {
    let mut renamed = track("b");
    renamed.name = "other".to_string();
    let asset = ManualAudioAsset {
        name: "z".to_string(),
        path: "/z.wav".to_string(),
        category: AudioAssetCategory::Sfx,
    };
    let dir = |op: fn(AudioAssetCategory, String) -> AssetsEdit| {
        PlayerEdit::Assets(op(AudioAssetCategory::Sfx, "/sounds".to_string()))
    };
    let edits = [
        on_track("d", ItemOp::Add(track("d"))),
        on_track("b", ItemOp::Update(renamed)),
        on_track("a", ItemOp::MoveTo(9)),
        on_track("b", ItemOp::Remove),
        PlayerEdit::SeQueue {
            id: "q".to_string(),
            op: ItemOp::Remove,
        },
        PlayerEdit::BgmDeck {
            active_track_id: Some("c".to_string()),
            transition_mode: BgmTransitionMode::Instant,
            fade_seconds: 1.5,
        },
        PlayerEdit::Assets(AssetsEdit::Register(asset)),
        PlayerEdit::Assets(AssetsEdit::Unregister {
            path: "/z.wav".to_string(),
        }),
        dir(|category, dir| AssetsEdit::AddDir { category, dir }),
        dir(|category, dir| AssetsEdit::RemoveDir { category, dir }),
        on_profile("new", ProfileOp::Save),
        on_profile(
            "live",
            ProfileOp::Rename {
                to: "stage".to_string(),
            },
        ),
        on_profile(
            "copy",
            ProfileOp::CopyOf {
                from: "live".to_string(),
            },
        ),
        on_profile("live", ProfileOp::Remove),
    ];
    for edit in edits {
        let once = edit.apply(&config(), None).unwrap();
        assert_eq!(edit.apply(&once, None).unwrap(), once, "{edit:?}");
    }
}

#[test]
fn adr0262_edits_change_the_named_items_only() {
    let config = config();
    let moved = on_track("a", ItemOp::MoveTo(1)).apply(&config, None);
    assert_eq!(ids(&moved.unwrap()), ["b", "a", "c"]);
    let removed = on_track("b", ItemOp::Remove).apply(&config, None).unwrap();
    assert_eq!(ids(&removed), ["a", "c"]);
    assert_eq!(removed.decks.bgm_deck.active_track_id, None);

    let added = on_track("d", ItemOp::Add(track("d"))).apply(&config, Some("live"));
    let added = added.unwrap();
    assert_eq!(added.decks, config.decks);
    assert_eq!(added.profiles[0].decks.bgm_deck.tracks, [track("d")]);

    let queue = PlayerEdit::SeQueue {
        id: "q".to_string(),
        op: ItemOp::Remove,
    };
    let removed = queue.apply(&config, None).unwrap();
    assert!(removed.decks.se_buttons.is_empty());

    // Removing the profile in use keeps what plays.
    let removed = on_profile("live", ProfileOp::Remove).apply(&added, Some("live"));
    let removed = removed.unwrap();
    assert!(removed.profiles.is_empty());
    assert_eq!(ids(&removed), ["d"]);
}

#[test]
fn adr0262_edits_that_make_no_sense_are_refused() {
    let config = config();
    for (edit, profile) in [
        (on_track("z", ItemOp::MoveTo(0)), None),
        (on_track("z", ItemOp::Update(track("z"))), None),
        (on_track("z", ItemOp::Add(track("y"))), None),
        (on_track("z", ItemOp::Add(track("z"))), Some("nobody")),
        (on_profile("a/b", ProfileOp::Save), None),
        (
            on_profile(
                "nobody",
                ProfileOp::Rename {
                    to: "x".to_string(),
                },
            ),
            None,
        ),
    ] {
        assert!(edit.apply(&config, profile).is_err(), "{edit:?}");
    }
}
