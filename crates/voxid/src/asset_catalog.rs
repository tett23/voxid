//! Audio asset catalog, filtering, empty state, and drop source mapping (ADR 0019).

use std::collections::BTreeSet;
use std::path::Path;
#[cfg(not(target_family = "wasm"))]
use std::path::PathBuf;

use crate::config::{AudioAssetCategory, AudioAssetLibraryConfig, InputSourceKind, LoopAudioRole};

/// A single audio asset entry displayed in the asset browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioAssetEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub category: AudioAssetCategory,
    pub is_manual: bool,
}

/// Filter criteria for the asset browser sidebar tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetBrowserFilter {
    pub category: Option<AudioAssetCategory>,
    pub query: String,
}

/// Empty state classification for the asset browser (ADR 0016, ADR 0019).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetBrowserEmptyState {
    None,
    NoAssetsInLibrary,
    NoAssetsInCategory(AudioAssetCategory),
    NoFilterMatches {
        category: Option<AudioAssetCategory>,
        has_query: bool,
    },
}

/// Directory scan depth and behavior options (ADR 0070).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetScanOptions {
    /// `Recorded` directories scanned non-recursively at depth 1 only.
    pub shallow_recorded_dirs: Vec<String>,
}

/// Deduplicated catalog of scanned directory assets and manual entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioAssetCatalog {
    pub entries: Vec<AudioAssetEntry>,
}

impl AudioAssetEntry {
    /// Builds a `Recorded` category entry from a recorded WAV path without touching
    /// the filesystem (ADR 0070).
    /// Returns `None` if the extension is not `.wav` (case-insensitive) or the file stem is empty.
    #[must_use]
    pub fn from_recorded_path(path: &Path) -> Option<Self> {
        let is_wav = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        if !is_wav {
            return None;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())?;
        let norm = path.to_string_lossy().trim().replace('\\', "/");
        if norm.is_empty() {
            return None;
        }
        Some(Self {
            id: make_asset_id(AudioAssetCategory::Recorded, &norm),
            name: stem.to_string(),
            path: norm,
            category: AudioAssetCategory::Recorded,
            is_manual: false,
        })
    }
}

impl AudioAssetCatalog {
    /// Scans configured directories for `.wav` files and merges `manual_assets`,
    /// deduplicating by normalized path while preferring manual entries.
    #[must_use]
    pub fn scan(library: &AudioAssetLibraryConfig) -> Self {
        Self::scan_from_config_dir(None, library, &AssetScanOptions::default())
    }

    /// Resolves relative `asset_dirs` against `base_dir` (the parent of `config.toml`)
    /// and scans `.wav` files according to `options` (ADR 0070).
    #[must_use]
    pub fn scan_from_config_dir(
        base_dir: Option<&Path>,
        library: &AudioAssetLibraryConfig,
        options: &AssetScanOptions,
    ) -> Self {
        let mut seen_paths = BTreeSet::new();
        let mut entries = Vec::new();

        for manual in &library.manual_assets {
            let trimmed = manual.path.trim();
            if trimmed.is_empty() {
                continue;
            }
            let norm = normalize_asset_path(trimmed);
            if seen_paths.insert(norm.clone()) {
                let display_name = if manual.name.trim().is_empty() {
                    fallback_name_from_path(trimmed)
                } else {
                    manual.name.trim().to_string()
                };
                entries.push(AudioAssetEntry {
                    id: make_asset_id(manual.category, &norm),
                    name: display_name,
                    path: norm,
                    category: manual.category,
                    is_manual: true,
                });
            }
        }

        #[cfg(not(target_family = "wasm"))]
        {
            for (category, dirs) in [
                (AudioAssetCategory::Bgm, &library.asset_dirs.bgm),
                (AudioAssetCategory::Sfx, &library.asset_dirs.sfx),
                (AudioAssetCategory::Recorded, &library.asset_dirs.recorded),
            ] {
                for dir in dirs {
                    let Some(resolved) = resolve_asset_dir(base_dir, dir) else {
                        continue;
                    };
                    let recursive = if category == AudioAssetCategory::Recorded {
                        !is_shallow_recorded_dir(&resolved, options)
                    } else {
                        true
                    };
                    scan_wav_dir(
                        &resolved,
                        category,
                        recursive,
                        &mut seen_paths,
                        &mut entries,
                    );
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (base_dir, options);
        }

        sort_entries(&mut entries);

        Self { entries }
    }

    /// Registers (or returns an existing entry for) a recorded WAV file path without
    /// duplicating normalized paths (ADR 0070).
    /// Returns `None` on `wasm32` or if the path does not point to an existing `.wav` file.
    pub fn upsert_recorded_path(&mut self, path: &Path) -> Option<AudioAssetEntry> {
        #[cfg(target_family = "wasm")]
        {
            let _ = path;
            None
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if !path.is_file() {
                return None;
            }
            let parsed = AudioAssetEntry::from_recorded_path(path)?;
            let norm = normalize_asset_path(&parsed.path);
            if let Some(existing) = self.entries.iter().find(|e| e.path == norm) {
                return Some(existing.clone());
            }
            let entry = AudioAssetEntry {
                id: make_asset_id(AudioAssetCategory::Recorded, &norm),
                name: fallback_name_from_path(&norm),
                path: norm,
                category: AudioAssetCategory::Recorded,
                is_manual: false,
            };
            self.entries.push(entry.clone());
            sort_entries(&mut self.entries);
            Some(entry)
        }
    }

    /// Returns entries matching `filter`.
    #[must_use]
    pub fn filtered(&self, filter: &AssetBrowserFilter) -> Vec<&AudioAssetEntry> {
        let q = filter.query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|entry| {
                if let Some(cat) = filter.category
                    && entry.category != cat
                {
                    return false;
                }
                if !q.is_empty() {
                    let name_match = entry.name.to_lowercase().contains(&q);
                    let path_match = entry.path.to_lowercase().contains(&q);
                    if !name_match && !path_match {
                        return false;
                    }
                }
                true
            })
            .collect()
    }

    /// Classifies the current empty state according to ADR 0016 and ADR 0019 invariant `I2`.
    #[must_use]
    pub fn empty_state(&self, filter: &AssetBrowserFilter) -> AssetBrowserEmptyState {
        if self.entries.is_empty() {
            return AssetBrowserEmptyState::NoAssetsInLibrary;
        }
        if !self.filtered(filter).is_empty() {
            return AssetBrowserEmptyState::None;
        }
        let has_query = !filter.query.trim().is_empty();
        if let Some(cat) = filter.category
            && !has_query
        {
            return AssetBrowserEmptyState::NoAssetsInCategory(cat);
        }
        AssetBrowserEmptyState::NoFilterMatches {
            category: filter.category,
            has_query,
        }
    }
}

/// Maps an asset category and optional loop override to `(InputSourceKind, auto_play)`.
#[must_use]
pub const fn resolve_drop_source_kind(
    category: AudioAssetCategory,
    loop_override: Option<bool>,
) -> (InputSourceKind, bool) {
    let loop_enabled = match loop_override {
        Some(v) => v,
        None => matches!(
            category,
            AudioAssetCategory::Bgm | AudioAssetCategory::Recorded
        ),
    };
    if loop_enabled {
        (InputSourceKind::LoopAudio, true)
    } else {
        (InputSourceKind::OneShotAudio, false)
    }
}

/// Maps an asset category to its default [`LoopAudioRole`] when added as a loop input (ADR 0213).
#[must_use]
pub const fn resolve_drop_loop_role(category: AudioAssetCategory) -> LoopAudioRole {
    match category {
        AudioAssetCategory::Recorded => LoopAudioRole::Foley,
        AudioAssetCategory::Bgm | AudioAssetCategory::Sfx => LoopAudioRole::Bgm,
    }
}

/// Normalizes an asset path for deduplication.
#[must_use]
pub fn normalize_asset_path(raw: &str) -> String {
    let trimmed = raw.trim();
    #[cfg(not(target_family = "wasm"))]
    if let Ok(canon) = std::fs::canonicalize(trimmed) {
        return canon.to_string_lossy().into_owned();
    }
    trimmed.replace('\\', "/")
}

fn fallback_name_from_path(raw: &str) -> String {
    Path::new(raw)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Audio Asset")
        .to_string()
}

fn make_asset_id(category: AudioAssetCategory, norm_path: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in norm_path.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let prefix = match category {
        AudioAssetCategory::Bgm => "bgm",
        AudioAssetCategory::Sfx => "sfx",
        AudioAssetCategory::Recorded => "rec",
    };
    format!("asset-{prefix}-{hash:016x}")
}

fn sort_entries(entries: &mut [AudioAssetEntry]) {
    entries.sort_by(|a, b| {
        a.category.cmp(&b.category).then_with(|| {
            if a.category == AudioAssetCategory::Recorded {
                b.name
                    .to_lowercase()
                    .cmp(&a.name.to_lowercase())
                    .then_with(|| b.path.cmp(&a.path))
            } else {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.path.cmp(&b.path))
            }
        })
    });
}

#[cfg(not(target_family = "wasm"))]
fn resolve_asset_dir(base_dir: Option<&Path>, raw_dir: &str) -> Option<PathBuf> {
    let trimmed = raw_dir.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else if let Some(root) = base_dir {
        Some(root.join(path))
    } else {
        Some(path.to_path_buf())
    }
}

#[cfg(not(target_family = "wasm"))]
fn is_shallow_recorded_dir(dir: &Path, options: &AssetScanOptions) -> bool {
    if options.shallow_recorded_dirs.is_empty() {
        return false;
    }
    let raw = dir.to_string_lossy().trim().replace('\\', "/");
    let norm = normalize_asset_path(&raw);
    options.shallow_recorded_dirs.iter().any(|candidate| {
        let c_raw = candidate.trim().replace('\\', "/");
        c_raw == raw || normalize_asset_path(&c_raw) == norm
    })
}

#[cfg(not(target_family = "wasm"))]
fn scan_wav_dir(
    dir: &Path,
    category: AudioAssetCategory,
    recursive: bool,
    seen_paths: &mut BTreeSet<String>,
    entries: &mut Vec<AudioAssetEntry>,
) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for item in read_dir.flatten() {
        let path = item.path();
        if path.is_dir() {
            if recursive {
                scan_wav_dir(&path, category, true, seen_paths, entries);
            }
            continue;
        }
        if !crate::file_source::is_supported_audio_path(&path) {
            continue;
        }
        let raw = path.to_string_lossy().into_owned();
        let norm = normalize_asset_path(&raw);
        if seen_paths.insert(norm.clone()) {
            let name = fallback_name_from_path(&norm);
            entries.push(AudioAssetEntry {
                id: make_asset_id(category, &norm),
                name,
                path: norm,
                category,
                is_manual: false,
            });
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "voxid-adr0128-catalog-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn adr0128_i6_scan_multiple_asset_dirs_and_deduplicates() {
        let root = temp_dir("i6");
        let bgm_a = root.join("bgm_a");
        let bgm_b = root.join("bgm_b");
        std::fs::create_dir_all(&bgm_a).unwrap();
        std::fs::create_dir_all(&bgm_b).unwrap();
        std::fs::write(bgm_a.join("track1.wav"), b"RIFF0000WAVE").unwrap();
        std::fs::write(bgm_b.join("track2.wav"), b"RIFF0000WAVE").unwrap();

        let mut library = AudioAssetLibraryConfig::default();
        library.asset_dirs.bgm = vec![
            bgm_a.display().to_string(),
            bgm_b.display().to_string(),
            format!("{}/", bgm_a.display()),
        ];
        library.asset_dirs.sfx.clear();
        library.asset_dirs.recorded.clear();

        let catalog = AudioAssetCatalog::scan_from_config_dir(
            Some(&root),
            &library,
            &AssetScanOptions::default(),
        );
        assert_eq!(catalog.entries.len(), 2);
        let names: Vec<&str> = catalog.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["track1", "track2"]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
