//! Tests for ADR 0019: Audio Asset Catalog, Empty State, and Non-Blocking Loading Threshold.
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::asset_catalog::{
    AssetBrowserEmptyState, AssetBrowserFilter, AudioAssetCatalog, resolve_drop_source_kind,
};
use voxid::config::{
    AudioAssetCategory, AudioAssetDirsConfig, AudioAssetLibraryConfig, InputSourceKind,
    ManualAudioAsset, VoxidConfig,
};
use voxid::ui_state::{AudioEngineStatus, LOADING_THRESHOLD_MS, SnapshotId, VoxidShellState};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0019-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0019_i1_catalog_scans_three_categories_and_deduplicates() {
    let dir = temp_dir("i1");
    let bgm_dir = dir.join("bgm");
    let sfx_dir = dir.join("sfx");
    let rec_dir = dir.join("rec");
    fs::create_dir_all(&bgm_dir).unwrap();
    fs::create_dir_all(&sfx_dir).unwrap();
    fs::create_dir_all(&rec_dir).unwrap();

    let bgm_a = bgm_dir.join("a.wav");
    let bgm_upper = bgm_dir.join("b.WAV");
    let bgm_txt = bgm_dir.join("readme.txt");
    let sfx_hit = sfx_dir.join("hit.wav");
    let rec_take = rec_dir.join("take1.wav");

    fs::write(&bgm_a, b"RIFF").unwrap();
    fs::write(&bgm_upper, b"RIFF").unwrap();
    fs::write(&bgm_txt, b"ignore").unwrap();
    fs::write(&sfx_hit, b"RIFF").unwrap();
    fs::write(&rec_take, b"RIFF").unwrap();

    let library = AudioAssetLibraryConfig {
        asset_dirs: AudioAssetDirsConfig {
            bgm: vec![bgm_dir.to_string_lossy().to_string()],
            sfx: vec![sfx_dir.to_string_lossy().to_string()],
            recorded: vec![rec_dir.to_string_lossy().to_string()],
        },
        manual_assets: vec![ManualAudioAsset {
            name: "Manual A".to_string(),
            path: bgm_a.to_string_lossy().to_string(),
            category: AudioAssetCategory::Bgm,
        }],
    };

    let catalog = AudioAssetCatalog::scan(&library);
    assert_eq!(catalog.entries.len(), 4);

    let bgm_entries: Vec<_> = catalog
        .entries
        .iter()
        .filter(|e| e.category == AudioAssetCategory::Bgm)
        .collect();
    assert_eq!(bgm_entries.len(), 2);
    assert!(
        bgm_entries
            .iter()
            .any(|e| e.name == "Manual A" && e.is_manual)
    );
    assert!(bgm_entries.iter().any(|e| e.name == "b" && !e.is_manual));

    assert!(
        catalog
            .entries
            .iter()
            .any(|e| e.category == AudioAssetCategory::Sfx && e.name == "hit")
    );
    assert!(
        catalog
            .entries
            .iter()
            .any(|e| e.category == AudioAssetCategory::Recorded && e.name == "take1")
    );

    // Check TOML round-trip of VoxidConfig::assets
    let cfg = VoxidConfig {
        assets: library,
        ..VoxidConfig::default()
    };
    let toml_str = cfg.to_toml_string().unwrap();
    let parsed = VoxidConfig::from_toml_str(&toml_str).unwrap();
    assert_eq!(parsed.assets, cfg.assets);

    // Check drop source kind resolution
    assert_eq!(
        resolve_drop_source_kind(AudioAssetCategory::Bgm, None),
        (InputSourceKind::LoopAudio, true)
    );
    assert_eq!(
        resolve_drop_source_kind(AudioAssetCategory::Sfx, None),
        (InputSourceKind::OneShotAudio, false)
    );
    assert_eq!(
        resolve_drop_source_kind(AudioAssetCategory::Recorded, None),
        (InputSourceKind::LoopAudio, true)
    );
    assert_eq!(
        resolve_drop_source_kind(AudioAssetCategory::Recorded, Some(false)),
        (InputSourceKind::OneShotAudio, false)
    );
    assert_eq!(
        resolve_drop_source_kind(AudioAssetCategory::Recorded, Some(true)),
        (InputSourceKind::LoopAudio, true)
    );
}

#[test]
fn adr0019_i2_a1_asset_browser_empty_state_distinguishes_causes() {
    let empty_catalog = AudioAssetCatalog::default();
    assert_eq!(
        empty_catalog.empty_state(&AssetBrowserFilter::default()),
        AssetBrowserEmptyState::NoAssetsInLibrary
    );

    let dir = temp_dir("i2");
    let bgm_dir = dir.join("bgm");
    fs::create_dir_all(&bgm_dir).unwrap();
    fs::write(bgm_dir.join("theme.wav"), b"RIFF").unwrap();

    let library = AudioAssetLibraryConfig {
        asset_dirs: AudioAssetDirsConfig {
            bgm: vec![bgm_dir.to_string_lossy().to_string()],
            sfx: vec![],
            recorded: vec![],
        },
        manual_assets: vec![],
    };
    let catalog = AudioAssetCatalog::scan(&library);

    // Match exists
    assert_eq!(
        catalog.empty_state(&AssetBrowserFilter {
            category: Some(AudioAssetCategory::Bgm),
            query: String::new(),
        }),
        AssetBrowserEmptyState::None
    );

    // Category empty without query
    assert_eq!(
        catalog.empty_state(&AssetBrowserFilter {
            category: Some(AudioAssetCategory::Sfx),
            query: String::new(),
        }),
        AssetBrowserEmptyState::NoAssetsInCategory(AudioAssetCategory::Sfx)
    );

    // Filter mismatch with query
    assert_eq!(
        catalog.empty_state(&AssetBrowserFilter {
            category: None,
            query: "nonexistent".to_string(),
        }),
        AssetBrowserEmptyState::NoFilterMatches {
            category: None,
            has_query: true,
        }
    );
}

#[test]
fn adr0019_i5_a2_asset_scan_uses_non_blocking_loading_threshold() {
    let mut shell = VoxidShellState::new(
        SnapshotId("default".to_string()),
        vec![SnapshotId("default".to_string())],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 256,
            estimated_latency_ms: 5.33,
            latency_metrics: Default::default(),
            clock_mode: Default::default(),
            howling_mode: Default::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            config_revision: 0,
        },
    );

    let op_id = shell
        .loading_tracker
        .start("Scanning audio assets", 1_000, false);
    assert_eq!(shell.blocking_reason(), None);
    assert!(!shell.loading_tracker.is_spinner_visible(1_000));
    assert!(
        !shell
            .loading_tracker
            .is_spinner_visible(1_000 + LOADING_THRESHOLD_MS - 1)
    );
    assert_eq!(shell.blocking_reason(), None);
    assert!(
        shell
            .loading_tracker
            .is_spinner_visible(1_000 + LOADING_THRESHOLD_MS)
    );

    assert!(shell.loading_tracker.finish(op_id));
    assert!(!shell.loading_tracker.is_spinner_visible(2_000));
    assert_eq!(shell.blocking_reason(), None);
}
