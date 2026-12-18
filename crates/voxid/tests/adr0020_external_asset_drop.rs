#![cfg(feature = "fs")]

//! Integration tests for ADR 0020: External File Drop Copy-to-Assets.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{AudioAssetCategory, AudioAssetDirsConfig};
use voxid::fs::{AssetImportSkipReason, import_external_assets};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0020-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0020_i1_a1_import_copies_without_modifying_or_removing_source() {
    let dir = temp_dir("i1");
    let config_path = dir.join("config.toml");
    let src_dir = dir.join("external");
    fs::create_dir_all(&src_dir).unwrap();

    let src_wav = src_dir.join("bgm.wav");
    let payload = b"RIFF\x24\x00\x00\x00WAVEfmt-test-bytes";
    fs::write(&src_wav, payload).unwrap();

    let asset_dirs = AudioAssetDirsConfig::default();

    // Boundary: empty slice produces empty report.
    let empty_report =
        import_external_assets(&config_path, &asset_dirs, AudioAssetCategory::Bgm, &[]).unwrap();
    assert!(empty_report.imported.is_empty());
    assert!(empty_report.skipped.is_empty());

    // Target directory `assets/bgm` does not exist yet and should be created automatically.
    let report = import_external_assets(
        &config_path,
        &asset_dirs,
        AudioAssetCategory::Bgm,
        std::slice::from_ref(&src_wav),
    )
    .unwrap();

    assert_eq!(report.imported.len(), 1);
    assert!(report.skipped.is_empty());

    let item = &report.imported[0];
    let expected_dest = dir.join("assets").join("bgm").join("bgm.wav");
    assert_eq!(item.source_path, src_wav);
    assert_eq!(item.dest_path, expected_dest);
    assert_eq!(item.category, AudioAssetCategory::Bgm);
    assert!(!item.renamed_on_collision);

    assert_eq!(fs::read(&expected_dest).unwrap(), payload);
    assert!(src_wav.exists(), "source file must remain after import");
    assert_eq!(
        fs::read(&src_wav).unwrap(),
        payload,
        "source file bytes must remain unmodified"
    );
}

#[test]
fn adr0020_i2_a2_import_renames_colliding_files_sequentially() {
    let dir = temp_dir("i2");
    let config_path = dir.join("config.toml");
    let sfx_dir = dir.join("assets").join("sfx");
    fs::create_dir_all(&sfx_dir).unwrap();

    fs::write(sfx_dir.join("kick.wav"), b"existing-kick").unwrap();
    fs::write(sfx_dir.join("kick-1.wav"), b"existing-kick-1").unwrap();
    fs::write(sfx_dir.join("SE.WAV"), b"existing-se").unwrap();

    let src_dir = dir.join("external");
    fs::create_dir_all(&src_dir).unwrap();
    let src_kick = src_dir.join("kick.wav");
    let src_se = src_dir.join("SE.WAV");
    fs::write(&src_kick, b"new-kick").unwrap();
    fs::write(&src_se, b"new-se").unwrap();

    let asset_dirs = AudioAssetDirsConfig::default();
    let report = import_external_assets(
        &config_path,
        &asset_dirs,
        AudioAssetCategory::Sfx,
        &[src_kick.clone(), src_se.clone()],
    )
    .unwrap();

    assert!(report.skipped.is_empty());
    assert_eq!(report.imported.len(), 2);

    assert_eq!(report.imported[0].dest_path, sfx_dir.join("kick-2.wav"));
    assert!(report.imported[0].renamed_on_collision);
    assert_eq!(fs::read(sfx_dir.join("kick-2.wav")).unwrap(), b"new-kick");

    assert_eq!(report.imported[1].dest_path, sfx_dir.join("SE-1.WAV"));
    assert!(report.imported[1].renamed_on_collision);
    assert_eq!(fs::read(sfx_dir.join("SE-1.WAV")).unwrap(), b"new-se");

    // Existing files must not be overwritten.
    assert_eq!(
        fs::read(sfx_dir.join("kick.wav")).unwrap(),
        b"existing-kick"
    );
    assert_eq!(
        fs::read(sfx_dir.join("kick-1.wav")).unwrap(),
        b"existing-kick-1"
    );
    assert_eq!(fs::read(sfx_dir.join("SE.WAV")).unwrap(), b"existing-se");
}

#[test]
fn adr0020_i3_a2_import_rejects_traversal_and_invalid_filenames() {
    let dir = temp_dir("i3");
    let config_path = dir.join("config.toml");
    let asset_dirs = AudioAssetDirsConfig::default();

    let traversal = PathBuf::from("../evil.wav");
    let backslash = dir.join("a\\b.wav");
    let root_only = PathBuf::from("/");

    let report = import_external_assets(
        &config_path,
        &asset_dirs,
        AudioAssetCategory::Sfx,
        &[traversal.clone(), backslash.clone(), root_only.clone()],
    )
    .unwrap();

    assert!(report.imported.is_empty());
    assert_eq!(report.skipped.len(), 3);
    assert_eq!(
        report.skipped[0].reason,
        AssetImportSkipReason::InvalidFileName
    );
    #[cfg(unix)]
    assert_eq!(
        report.skipped[1].reason,
        AssetImportSkipReason::InvalidFileName
    );
    #[cfg(windows)]
    assert_eq!(report.skipped[1].reason, AssetImportSkipReason::NotFound);
    assert_eq!(
        report.skipped[2].reason,
        AssetImportSkipReason::InvalidFileName
    );
    assert!(!dir.join("evil.wav").exists());
}

#[test]
fn adr0020_i4_a2_import_skips_directories_and_non_wav_files() {
    let dir = temp_dir("i4");
    let config_path = dir.join("config.toml");
    let src_dir = dir.join("external");
    let sub_dir = src_dir.join("nested_dir");
    fs::create_dir_all(&sub_dir).unwrap();

    let valid_wav = src_dir.join("valid.wav");
    let missing_wav = src_dir.join("missing.wav");
    let mp3_file = src_dir.join("track.mp3");
    let txt_file = src_dir.join("notes.txt");
    fs::write(&valid_wav, b"valid-wav-bytes").unwrap();
    fs::write(&mp3_file, b"mp3-bytes").unwrap();
    fs::write(&txt_file, b"text-bytes").unwrap();

    let asset_dirs = AudioAssetDirsConfig::default();
    let report = import_external_assets(
        &config_path,
        &asset_dirs,
        AudioAssetCategory::Recorded,
        &[
            valid_wav.clone(),
            sub_dir.clone(),
            missing_wav.clone(),
            mp3_file.clone(),
            txt_file.clone(),
        ],
    )
    .unwrap();

    assert_eq!(report.imported.len(), 2);
    assert_eq!(
        report.imported[0].dest_path,
        dir.join("recordings").join("valid.wav")
    );
    assert_eq!(
        report.imported[1].dest_path,
        dir.join("recordings").join("track.mp3")
    );

    assert_eq!(report.skipped.len(), 3);
    assert_eq!(report.skipped[0].source_path, sub_dir);
    assert_eq!(report.skipped[0].reason, AssetImportSkipReason::IsDirectory);
    assert_eq!(report.skipped[1].source_path, missing_wav);
    assert_eq!(report.skipped[1].reason, AssetImportSkipReason::NotFound);
    assert_eq!(report.skipped[2].source_path, txt_file);
    assert_eq!(
        report.skipped[2].reason,
        AssetImportSkipReason::UnsupportedExtension
    );
}
