//! Tests for root ADR 0211: Recorded (foley) asset default loop playback (`I1`, `A1`).
#![cfg(not(target_arch = "wasm32"))]

use voxid::asset_catalog::resolve_drop_source_kind;
use voxid::config::{AudioAssetCategory, InputSourceKind};

#[test]
fn adr0211_i1_a1_resolve_drop_source_kind_defaults_recorded_to_loop() {
    let cases = [
        (
            AudioAssetCategory::Bgm,
            None,
            InputSourceKind::LoopAudio,
            true,
        ),
        (
            AudioAssetCategory::Bgm,
            Some(true),
            InputSourceKind::LoopAudio,
            true,
        ),
        (
            AudioAssetCategory::Bgm,
            Some(false),
            InputSourceKind::OneShotAudio,
            false,
        ),
        (
            AudioAssetCategory::Sfx,
            None,
            InputSourceKind::OneShotAudio,
            false,
        ),
        (
            AudioAssetCategory::Sfx,
            Some(true),
            InputSourceKind::LoopAudio,
            true,
        ),
        (
            AudioAssetCategory::Sfx,
            Some(false),
            InputSourceKind::OneShotAudio,
            false,
        ),
        (
            AudioAssetCategory::Recorded,
            None,
            InputSourceKind::LoopAudio,
            true,
        ),
        (
            AudioAssetCategory::Recorded,
            Some(true),
            InputSourceKind::LoopAudio,
            true,
        ),
        (
            AudioAssetCategory::Recorded,
            Some(false),
            InputSourceKind::OneShotAudio,
            false,
        ),
    ];

    for (category, loop_override, expected_kind, expected_auto_play) in cases {
        assert_eq!(
            resolve_drop_source_kind(category, loop_override),
            (expected_kind, expected_auto_play),
            "unexpected result for ({category:?}, {loop_override:?})"
        );
    }
}
