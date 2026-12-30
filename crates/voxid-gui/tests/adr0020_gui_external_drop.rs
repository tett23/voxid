//! Integration tests for ADR 0020: GUI External Drop Category Routing & Non-Blocking Loading.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::AudioAssetCategory;
use voxid::ui_state::{AudioEngineStatus, SnapshotId, VoxidShellState};
use voxid_gui::bridge::{GuiEngineBridge, resolve_external_drop_category};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0020-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0020_i5_a3_a4_external_drop_category_and_non_blocking_loading() {
    // Category resolution rules (A3):
    assert_eq!(
        resolve_external_drop_category(
            Some(AudioAssetCategory::Bgm),
            Some(AudioAssetCategory::Sfx)
        ),
        AudioAssetCategory::Bgm
    );
    assert_eq!(
        resolve_external_drop_category(Some(AudioAssetCategory::Recorded), None),
        AudioAssetCategory::Recorded
    );
    assert_eq!(
        resolve_external_drop_category(None, Some(AudioAssetCategory::Bgm)),
        AudioAssetCategory::Bgm
    );
    assert_eq!(
        resolve_external_drop_category(None, Some(AudioAssetCategory::Sfx)),
        AudioAssetCategory::Sfx
    );
    assert_eq!(
        resolve_external_drop_category(None, Some(AudioAssetCategory::Recorded)),
        AudioAssetCategory::Recorded
    );
    assert_eq!(
        resolve_external_drop_category(None, None),
        AudioAssetCategory::Sfx
    );

    // Bridge external import (A1):
    let dir = temp_dir("i5");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    let ext_dir = dir.join("external");
    fs::create_dir_all(&ext_dir).unwrap();
    let src_wav = ext_dir.join("drop_sfx.wav");
    fs::write(&src_wav, b"RIFF-drop-sfx").unwrap();

    let bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    let report = bridge
        .import_external_assets(AudioAssetCategory::Sfx, std::slice::from_ref(&src_wav))
        .unwrap();
    assert_eq!(report.imported.len(), 1);
    assert!(report.skipped.is_empty());
    assert!(dir.join("assets").join("sfx").join("drop_sfx.wav").exists());
    assert!(src_wav.exists());

    // Non-blocking loading threshold (I5 / A4):
    let mut state = VoxidShellState::new(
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
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        },
    );
    let op_id = state
        .loading_tracker
        .start("Importing dropped audio assets...", 1000, false);

    assert_eq!(state.blocking_reason(), None);
    assert!(!state.loading_tracker.is_spinner_visible(1499));
    assert!(state.loading_tracker.is_spinner_visible(1500));

    state.loading_tracker.finish(op_id);
    assert!(!state.loading_tracker.is_spinner_visible(1500));
    assert_eq!(state.blocking_reason(), None);
}
