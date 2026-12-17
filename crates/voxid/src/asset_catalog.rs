//! Audio asset catalog, filtering, empty state, and drop source mapping (ADR 0019).

use std::collections::BTreeSet;
use std::path::Path;

use crate::config::{AudioAssetCategory, AudioAssetLibraryConfig, InputSourceKind};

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

/// Deduplicated catalog of scanned directory assets and manual entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioAssetCatalog {
    pub entries: Vec<AudioAssetEntry>,
}

impl AudioAssetCatalog {
    /// Scans configured directories for `.wav` files and merges `manual_assets`,
    /// deduplicating by normalized path while preferring manual entries.
    #[must_use]
    pub fn scan(library: &AudioAssetLibraryConfig) -> Self {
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
                    scan_wav_dir(Path::new(dir), category, &mut seen_paths, &mut entries);
                }
            }
        }

        entries.sort_by(|a, b| {
            a.category
                .cmp(&b.category)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.path.cmp(&b.path))
        });

        Self { entries }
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
        None => matches!(category, AudioAssetCategory::Bgm),
    };
    if loop_enabled {
        (InputSourceKind::LoopAudio, true)
    } else {
        (InputSourceKind::OneShotAudio, false)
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

#[cfg(not(target_family = "wasm"))]
fn scan_wav_dir(
    dir: &Path,
    category: AudioAssetCategory,
    seen_paths: &mut BTreeSet<String>,
    entries: &mut Vec<AudioAssetEntry>,
) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for item in read_dir.flatten() {
        let path = item.path();
        if path.is_dir() {
            scan_wav_dir(&path, category, seen_paths, entries);
            continue;
        }
        let is_wav = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        if !is_wav {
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
