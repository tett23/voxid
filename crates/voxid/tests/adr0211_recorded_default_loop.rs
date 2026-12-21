//! Tests for root ADR 0211: Recorded (foley) assets play as loops by default (`I1`, `A1`).
//! Since root ADR 0223 this means that they go to the Foley Loops deck.
#![cfg(not(target_arch = "wasm32"))]

use voxid::asset_catalog::AssetDeck;
use voxid::config::AudioAssetCategory;

#[test]
fn adr0211_i1_a1_recorded_assets_default_to_foley_loops() {
    for (category, deck) in [
        (AudioAssetCategory::Bgm, AssetDeck::Bgm),
        (AudioAssetCategory::Recorded, AssetDeck::Foley),
        (AudioAssetCategory::Sfx, AssetDeck::SePad),
    ] {
        assert_eq!(AssetDeck::for_category(category), deck);
    }
}
