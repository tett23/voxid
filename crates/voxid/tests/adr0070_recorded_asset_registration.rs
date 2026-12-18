//! Unit tests for ADR 0070: Recorded audio asset registration and directory scanning
//! (docs/adr/0070-register-recorded-audio-into-assets.md).
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::{AssetScanOptions, AudioAssetCatalog, AudioAssetEntry};
use voxid::config::{AudioAssetCategory, AudioAssetDirsConfig, AudioAssetLibraryConfig};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0070-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0070_i1_scan_from_config_dir_resolves_relative_and_shallow_dirs() {
    let root = temp_dir("i1");
    let config_dir = root.join("project");
    let rel_recorded = config_dir.join("recordings");
    let shallow_dir = root.join("downloads");
    let shallow_nested = shallow_dir.join("sub");
    fs::create_dir_all(&rel_recorded).unwrap();
    fs::create_dir_all(&shallow_nested).unwrap();

    let rel_wav = rel_recorded.join("voxid-rec-20261217-100000.wav");
    let shallow_wav = shallow_dir.join("take.wav");
    let nested_wav = shallow_nested.join("nested.wav");
    fs::write(&rel_wav, b"RIFF").unwrap();
    fs::write(&shallow_wav, b"RIFF").unwrap();
    fs::write(&nested_wav, b"RIFF").unwrap();

    let library = AudioAssetLibraryConfig {
        asset_dirs: AudioAssetDirsConfig {
            bgm: vec![],
            sfx: vec![],
            recorded: vec![
                "recordings".to_string(),
                shallow_dir.to_string_lossy().to_string(),
            ],
        },
        manual_assets: vec![],
    };
    let options = AssetScanOptions {
        shallow_recorded_dirs: vec![shallow_dir.to_string_lossy().to_string()],
    };

    let catalog = AudioAssetCatalog::scan_from_config_dir(Some(&config_dir), &library, &options);

    let names: Vec<&str> = catalog.entries.iter().map(|e| e.name.as_str()).collect();
    assert!(
        names.contains(&"voxid-rec-20261217-100000"),
        "relative recorded dir under base_dir must be scanned: {names:?}"
    );
    assert!(
        names.contains(&"take"),
        "top-level wav in shallow_recorded_dirs must be scanned: {names:?}"
    );
    assert!(
        !names.contains(&"nested"),
        "nested wav in shallow_recorded_dirs must NOT be scanned: {names:?}"
    );
    assert!(
        catalog
            .entries
            .iter()
            .all(|e| e.category == AudioAssetCategory::Recorded)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn adr0070_i2_upsert_recorded_path_deduplicates_and_orders_newest_first() {
    let root = temp_dir("i2");
    let take_old = root.join("voxid-rec-20261217-100000.wav");
    let take_new = root.join("voxid-rec-20261217-203000.WAV");
    let non_wav = root.join("notes.txt");
    let missing = root.join("missing.wav");

    fs::write(&take_old, b"RIFF").unwrap();
    fs::write(&take_new, b"RIFF").unwrap();
    fs::write(&non_wav, b"hello").unwrap();

    // Pure constructor checks
    assert!(AudioAssetEntry::from_recorded_path(&non_wav).is_none());
    assert!(AudioAssetEntry::from_recorded_path(&missing).is_some());
    assert!(AudioAssetEntry::from_recorded_path(std::path::Path::new(".wav")).is_none());

    let mut catalog = AudioAssetCatalog::default();

    // Non-existent or non-.wav files must be ignored and leave entries unchanged
    assert!(catalog.upsert_recorded_path(&missing).is_none());
    assert!(catalog.upsert_recorded_path(&non_wav).is_none());
    assert!(catalog.entries.is_empty());

    // First insert + duplicate insert must keep exactly 1 entry
    let first = catalog.upsert_recorded_path(&take_new).unwrap();
    assert_eq!(first.category, AudioAssetCategory::Recorded);
    assert!(!first.is_manual);
    let second = catalog.upsert_recorded_path(&take_new).unwrap();
    assert_eq!(first.path, second.path);
    assert_eq!(catalog.entries.len(), 1);

    // Older take inserted second should still sort after newer take (descending order)
    catalog.upsert_recorded_path(&take_old).unwrap();
    assert_eq!(catalog.entries.len(), 2);
    assert_eq!(catalog.entries[0].name, "voxid-rec-20261217-203000");
    assert_eq!(catalog.entries[1].name, "voxid-rec-20261217-100000");

    let _ = fs::remove_dir_all(&root);
}
