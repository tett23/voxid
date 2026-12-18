//! Integration tests for ADR 0128: multi-directory asset config validation,
//! editing, persistence, and catalog scanning (`I2`–`I6`).
#![cfg(feature = "fs")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::{AssetScanOptions, AudioAssetCatalog};
use voxid::config::{AudioAssetCategory, ValidationError, VoxidConfig};
use voxid::edit::{add_asset_dir, remove_asset_dir};
use voxid::fs::{load_config, save_config};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0128-fs-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0128_i2_i3_i4_i5_config_validate_edit_and_roundtrip() {
    let dir = temp_dir("roundtrip");
    let cfg_path = dir.join("config.toml");

    let mut cfg = VoxidConfig::default();
    cfg = add_asset_dir(&cfg, AudioAssetCategory::Bgm, r"  \tmp\bgm_extra\  ").unwrap();
    cfg = add_asset_dir(&cfg, AudioAssetCategory::Bgm, "/tmp/bgm_extra").unwrap();
    cfg = add_asset_dir(&cfg, AudioAssetCategory::Sfx, "/tmp/sfx_extra/").unwrap();
    assert_eq!(
        cfg.assets.asset_dirs.bgm,
        vec!["assets/bgm", "/tmp/bgm_extra"]
    );
    assert_eq!(
        cfg.assets.asset_dirs.sfx,
        vec!["assets/sfx", "/tmp/sfx_extra"]
    );

    save_config(&cfg_path, &cfg).unwrap();
    let loaded = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(loaded.assets.asset_dirs, cfg.assets.asset_dirs);

    let removed = remove_asset_dir(&loaded, AudioAssetCategory::Bgm, "assets/bgm").unwrap();
    assert_eq!(removed.assets.asset_dirs.bgm, vec!["/tmp/bgm_extra"]);
    assert_eq!(
        removed.assets.asset_dirs.sfx,
        vec!["assets/sfx", "/tmp/sfx_extra"]
    );

    let mut invalid = cfg.clone();
    invalid
        .assets
        .asset_dirs
        .recorded
        .push("../escape".to_string());
    assert!(matches!(
        invalid.validate(),
        Err(ValidationError::InvalidAssetDir {
            category: AudioAssetCategory::Recorded,
            ..
        })
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0128_i6_catalog_scans_multiple_dirs_across_categories_without_duplicates() {
    let dir = temp_dir("scan");
    let bgm1 = dir.join("bgm1");
    let bgm2 = dir.join("bgm2");
    let sfx1 = dir.join("sfx1");
    fs::create_dir_all(&bgm1).unwrap();
    fs::create_dir_all(&bgm2).unwrap();
    fs::create_dir_all(&sfx1).unwrap();

    fs::write(bgm1.join("alpha.wav"), b"RIFF0000WAVE").unwrap();
    fs::write(bgm2.join("beta.wav"), b"RIFF0000WAVE").unwrap();
    fs::write(sfx1.join("click.wav"), b"RIFF0000WAVE").unwrap();

    let mut cfg = VoxidConfig::default();
    cfg = add_asset_dir(&cfg, AudioAssetCategory::Bgm, &bgm1.display().to_string()).unwrap();
    cfg = add_asset_dir(&cfg, AudioAssetCategory::Bgm, &bgm2.display().to_string()).unwrap();
    cfg = add_asset_dir(&cfg, AudioAssetCategory::Sfx, &sfx1.display().to_string()).unwrap();

    let catalog = AudioAssetCatalog::scan_from_config_dir(
        Some(&dir),
        &cfg.assets,
        &AssetScanOptions::default(),
    );
    let paths: Vec<&str> = catalog.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths.len(), 3);
    assert!(
        catalog
            .entries
            .iter()
            .any(|e| e.name == "alpha" && e.category == AudioAssetCategory::Bgm)
    );
    assert!(
        catalog
            .entries
            .iter()
            .any(|e| e.name == "beta" && e.category == AudioAssetCategory::Bgm)
    );
    assert!(
        catalog
            .entries
            .iter()
            .any(|e| e.name == "click" && e.category == AudioAssetCategory::Sfx)
    );

    let _ = fs::remove_dir_all(&dir);
}
