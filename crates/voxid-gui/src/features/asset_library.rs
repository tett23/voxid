//! State of the asset library: the catalog and its filter, the running scan and import, and the
//! asset that plays as a preview (root ADR 0240).

use std::path::PathBuf;
#[cfg(not(target_family = "wasm"))]
use std::sync::mpsc::Receiver;

use voxid::asset_catalog::{
    AssetBrowserEmptyState, AssetBrowserFilter, AssetScanOptions, AudioAssetCatalog,
    AudioAssetEntry,
};
use voxid::config::{AudioAssetCategory, AudioAssetLibraryConfig};
#[cfg(not(target_family = "wasm"))]
use voxid::fs::AssetImportReport;
use voxid::ui_state::OperationId;

/// Maximum number of recently recorded WAV paths kept for async scan reconciliation (ADR 0070).
pub const PENDING_RECORDED_PATHS_LIMIT: usize = 32;

/// Where and how to scan for assets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AssetScanSource {
    /// Directory that relative asset directories start from.
    pub base_dir: Option<PathBuf>,
    pub library: AudioAssetLibraryConfig,
    pub options: AssetScanOptions,
}

impl AssetScanSource {
    fn scan(&self) -> AudioAssetCatalog {
        AudioAssetCatalog::scan_from_config_dir(
            self.base_dir.as_deref(),
            &self.library,
            &self.options,
        )
    }
}

/// Finished scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetScanCompletion {
    /// Loading operation to finish.
    pub op_id: Option<OperationId>,
    /// `false` when a recording ended after the scan started; its result is dropped (ADR 0070).
    pub catalog_replaced: bool,
}

/// Finished import. The catalog and the status message are already updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetImportCompletion {
    /// Loading operation to finish.
    pub op_id: Option<OperationId>,
    /// `false` when the import as a whole failed. Skipped files do not count as a failure.
    pub succeeded: bool,
}

/// Assets shown in the sidebar and the work that fills the list.
#[derive(Default)]
pub struct AssetLibraryState {
    asset_catalog: AudioAssetCatalog,
    asset_filter: AssetBrowserFilter,
    asset_scan_op_id: Option<OperationId>,
    asset_scan_generation: u64,
    pending_recorded_paths: Vec<PathBuf>,
    #[cfg(not(target_family = "wasm"))]
    asset_scan_rx: Option<Receiver<(u64, AudioAssetCatalog)>>,
    asset_import_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    asset_import_rx: Option<Receiver<(Result<AssetImportReport, String>, AudioAssetCatalog)>>,
    asset_import_status: Option<String>,
    /// Asset ID currently loaded for non-persistent preview in the preview slot (ADR 0205).
    previewing_asset_input: Option<String>,
    /// Set when the pump changes preview state; the next `tick_ui` redraws (root ADR 0230).
    preview_ui_dirty: bool,
}

impl AssetLibraryState {
    #[must_use]
    pub fn new(catalog: AudioAssetCatalog) -> Self {
        Self {
            asset_catalog: catalog,
            ..Self::default()
        }
    }

    #[must_use]
    pub const fn catalog(&self) -> &AudioAssetCatalog {
        &self.asset_catalog
    }

    #[doc(hidden)]
    pub const fn catalog_mut_for_test(&mut self) -> &mut AudioAssetCatalog {
        &mut self.asset_catalog
    }

    /// Shows `catalog`, which was scanned outside of [`Self::start_scan`].
    pub fn replace_catalog(&mut self, catalog: AudioAssetCatalog) {
        self.asset_catalog = catalog;
    }

    /// Entries that match the category and the search text.
    #[must_use]
    pub fn visible_entries(&self) -> Vec<&AudioAssetEntry> {
        self.asset_catalog.filtered(&self.asset_filter)
    }

    /// Why no entries are visible.
    #[must_use]
    pub fn empty_state(&self) -> AssetBrowserEmptyState {
        self.asset_catalog.empty_state(&self.asset_filter)
    }

    /// Category to show, or `None` for all.
    #[must_use]
    pub const fn category(&self) -> Option<AudioAssetCategory> {
        self.asset_filter.category
    }

    #[must_use]
    pub fn search_text(&self) -> &str {
        &self.asset_filter.query
    }

    /// Shows one category, or all with `None`. The search text stays.
    pub const fn show_category(&mut self, category: Option<AudioAssetCategory>) {
        self.asset_filter.category = category;
    }

    pub fn type_search_text(&mut self, text: &str) {
        self.asset_filter.query.push_str(text);
    }

    pub fn delete_last_search_char(&mut self) {
        self.asset_filter.query.pop();
    }

    /// Shows all assets again.
    pub fn clear_filter(&mut self) {
        self.asset_filter = AssetBrowserFilter::default();
    }

    /// Shows the recordings, without the search text that could hide the newest one.
    pub fn show_recordings(&mut self) {
        self.asset_filter.category = Some(AudioAssetCategory::Recorded);
        self.asset_filter.query.clear();
    }

    /// Adds a new recording to the catalog, and to every catalog that a running scan or import
    /// returns later (ADR 0070).
    pub fn add_recording(&mut self, path: PathBuf) {
        if self.asset_catalog.upsert_recorded_path(&path).is_none()
            || self.pending_recorded_paths.contains(&path)
        {
            return;
        }
        if self.pending_recorded_paths.len() >= PENDING_RECORDED_PATHS_LIMIT {
            self.pending_recorded_paths.remove(0);
        }
        self.pending_recorded_paths.push(path);
    }

    #[cfg(not(target_family = "wasm"))]
    fn receive_catalog(&mut self, mut catalog: AudioAssetCatalog) {
        for path in &self.pending_recorded_paths {
            let _ = catalog.upsert_recorded_path(path);
        }
        self.asset_catalog = catalog;
    }

    #[must_use]
    pub const fn is_scanning(&self) -> bool {
        self.asset_scan_op_id.is_some()
    }

    /// Number of scans that recordings have made stale (ADR 0070).
    #[doc(hidden)]
    #[must_use]
    pub const fn scan_generation_for_test(&self) -> u64 {
        self.asset_scan_generation
    }

    #[doc(hidden)]
    #[cfg(not(target_family = "wasm"))]
    pub const fn scan_rx_mut_for_test(
        &mut self,
    ) -> &mut Option<Receiver<(u64, AudioAssetCatalog)>> {
        &mut self.asset_scan_rx
    }

    /// Forgets the loading operation of the scan and returns it to be finished.
    pub const fn take_scan_operation(&mut self) -> Option<OperationId> {
        self.asset_scan_op_id.take()
    }

    /// Drops the running scan because a recording ended after it started. Returns its loading
    /// operation to finish.
    pub fn discard_scan(&mut self) -> Option<OperationId> {
        self.asset_scan_generation = self.asset_scan_generation.wrapping_add(1);
        #[cfg(not(target_family = "wasm"))]
        {
            self.asset_scan_rx = None;
        }
        self.take_scan_operation()
    }

    /// Scans on a thread. [`Self::poll_scan`] returns the completion.
    #[cfg(not(target_family = "wasm"))]
    pub fn start_scan(&mut self, op_id: OperationId, source: AssetScanSource) {
        self.asset_scan_op_id = Some(op_id);
        let generation = self.asset_scan_generation;
        let (tx, rx) = std::sync::mpsc::channel();
        self.asset_scan_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send((generation, source.scan()));
        });
    }

    /// Scans at once, because the browser has no threads.
    #[cfg(target_family = "wasm")]
    pub fn scan_now(&mut self, source: &AssetScanSource) {
        self.asset_catalog = source.scan();
    }

    /// Takes the result of the scan when it has arrived.
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_scan(&mut self) -> Option<AssetScanCompletion> {
        let (generation, catalog) = self.asset_scan_rx.as_ref()?.try_recv().ok()?;
        self.asset_scan_rx = None;
        let catalog_replaced = generation == self.asset_scan_generation;
        if catalog_replaced {
            self.receive_catalog(catalog);
        }
        Some(AssetScanCompletion {
            op_id: self.take_scan_operation(),
            catalog_replaced,
        })
    }

    #[must_use]
    pub const fn is_importing(&self) -> bool {
        self.asset_import_op_id.is_some()
    }

    /// Message about the last import, when files were skipped or it failed.
    #[must_use]
    pub fn import_status(&self) -> Option<&str> {
        self.asset_import_status.as_deref()
    }

    pub fn dismiss_import_status(&mut self) {
        self.asset_import_status = None;
    }

    #[doc(hidden)]
    pub fn set_import_status_for_test(&mut self, status: impl Into<String>) {
        self.asset_import_status = Some(status.into());
    }

    /// Forgets the loading operation of the import and returns it to be finished.
    pub const fn take_import_operation(&mut self) -> Option<OperationId> {
        self.asset_import_op_id.take()
    }

    /// Imports `paths` as `category` on a thread and scans again after it.
    /// [`Self::poll_import`] returns the completion.
    #[cfg(not(target_family = "wasm"))]
    pub fn start_import(
        &mut self,
        op_id: OperationId,
        config_path: PathBuf,
        source: AssetScanSource,
        category: AudioAssetCategory,
        paths: Vec<PathBuf>,
    ) {
        self.asset_import_op_id = Some(op_id);
        self.asset_import_status = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.asset_import_rx = Some(rx);
        std::thread::spawn(move || {
            let result = voxid::fs::import_external_assets(
                &config_path,
                &source.library.asset_dirs,
                category,
                &paths,
            )
            .map_err(|e| e.to_string());
            let _ = tx.send((result, source.scan()));
        });
    }

    /// Reports that the browser demo cannot import files.
    #[cfg(target_family = "wasm")]
    pub fn refuse_import(&mut self) {
        self.asset_import_status =
            Some("External file drop import is not supported in browser demo.".to_string());
    }

    /// Takes the result of the import when it has arrived.
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_import(&mut self) -> Option<AssetImportCompletion> {
        let (result, catalog) = self.asset_import_rx.as_ref()?.try_recv().ok()?;
        self.asset_import_rx = None;
        self.receive_catalog(catalog);
        let succeeded = result.is_ok();
        self.asset_import_status = match result {
            Ok(report) => format_import_skip_summary(&report),
            Err(err) => Some(format!("Asset import failed: {err}")),
        };
        Some(AssetImportCompletion {
            op_id: self.take_import_operation(),
            succeeded,
        })
    }

    /// ID of the asset that plays as a preview.
    #[must_use]
    pub fn previewing(&self) -> Option<&str> {
        self.previewing_asset_input.as_deref()
    }

    pub fn start_preview(&mut self, asset_id: impl Into<String>) {
        self.previewing_asset_input = Some(asset_id.into());
    }

    /// Shows no asset as playing, and returns the one that was.
    pub const fn stop_preview(&mut self) -> Option<String> {
        self.previewing_asset_input.take()
    }

    /// Makes the next tick redraw the preview, which changed outside of a user operation.
    pub const fn mark_preview_changed(&mut self) {
        self.preview_ui_dirty = true;
    }

    /// Returns whether the preview changed since the last call.
    pub const fn take_preview_change(&mut self) -> bool {
        std::mem::replace(&mut self.preview_ui_dirty, false)
    }
}

#[cfg(not(target_family = "wasm"))]
fn format_import_skip_summary(report: &voxid::fs::AssetImportReport) -> Option<String> {
    if report.skipped.is_empty() {
        return None;
    }
    let details: Vec<String> = report
        .skipped
        .iter()
        .take(3)
        .map(|item| {
            let name = item
                .source_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| item.source_path.display().to_string());
            let reason = match &item.reason {
                voxid::fs::AssetImportSkipReason::NotFound => "not found",
                voxid::fs::AssetImportSkipReason::IsDirectory => "directory",
                voxid::fs::AssetImportSkipReason::UnsupportedExtension => {
                    "unsupported audio format"
                }
                voxid::fs::AssetImportSkipReason::InvalidFileName => "invalid filename",
                voxid::fs::AssetImportSkipReason::CopyFailed(msg) => msg.as_str(),
            };
            format!("{name} ({reason})")
        })
        .collect();
    let extra = report.skipped.len().saturating_sub(3);
    if extra > 0 {
        Some(format!(
            "Skipped {} item(s): {}, +{extra} more",
            report.skipped.len(),
            details.join(", ")
        ))
    } else {
        Some(format!(
            "Skipped {} item(s): {}",
            report.skipped.len(),
            details.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use voxid::ui_state::LoadingTracker;

    fn entry(name: &str, category: AudioAssetCategory) -> AudioAssetEntry {
        AudioAssetEntry {
            id: name.to_string(),
            name: name.to_string(),
            path: format!("/{name}.wav"),
            category,
            is_manual: true,
        }
    }

    fn poll<T>(mut poll: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(result) = poll() {
                return result;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn filter_narrows_the_entries_and_recordings_reset_the_search() {
        let mut assets = AssetLibraryState::new(AudioAssetCatalog {
            entries: vec![
                entry("kick", AudioAssetCategory::Sfx),
                entry("song", AudioAssetCategory::Bgm),
            ],
        });
        assert_eq!(assets.visible_entries().len(), 2);
        assets.show_category(Some(AudioAssetCategory::Bgm));
        assert_eq!(assets.visible_entries()[0].name, "song");
        assets.type_search_text("kick");
        assert!(matches!(
            assets.empty_state(),
            AssetBrowserEmptyState::NoFilterMatches { .. }
        ));
        assets.delete_last_search_char();
        assert_eq!(assets.search_text(), "kic");
        assets.show_recordings();
        assert_eq!(assets.category(), Some(AudioAssetCategory::Recorded));
        assert_eq!(assets.search_text(), "");
        assets.clear_filter();
        assert_eq!(assets.visible_entries().len(), 2);
    }

    #[test]
    fn scan_result_is_dropped_after_a_recording_and_keeps_new_recordings() {
        let mut ops = LoadingTracker::default();
        let mut assets = AssetLibraryState::default();
        let op = ops.start("scan", 0, false);
        assets.start_scan(op, AssetScanSource::default());
        // Take the result before the recording makes it stale.
        let result = assets.asset_scan_rx.as_ref().unwrap().recv().unwrap();
        assert_eq!(assets.discard_scan(), Some(op));
        assert!(!assets.is_scanning());
        assert_eq!(assets.poll_scan(), None, "the receiver is gone");

        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(result).unwrap();
        assets.asset_scan_rx = Some(rx);
        assert_eq!(
            assets.poll_scan(),
            Some(AssetScanCompletion {
                op_id: None,
                catalog_replaced: false
            })
        );

        let recorded = std::env::temp_dir().join(format!("vx240-rec-{}.wav", std::process::id()));
        std::fs::write(&recorded, b"").unwrap();
        assets.add_recording(recorded.clone());
        let op = ops.start("scan", 0, false);
        assets.start_scan(op, AssetScanSource::default());
        assert_eq!(
            poll(|| assets.poll_scan()),
            AssetScanCompletion {
                op_id: Some(op),
                catalog_replaced: true
            }
        );
        assert_eq!(assets.catalog().entries.len(), 1);
        std::fs::remove_file(&recorded).unwrap();
    }

    #[test]
    fn import_failure_is_shown_until_dismissed() {
        let mut assets = AssetLibraryState::default();
        let (tx, rx) = std::sync::mpsc::channel();
        assets.asset_import_rx = Some(rx);
        assert_eq!(assets.poll_import(), None);
        tx.send((Err("disk full".to_string()), AudioAssetCatalog::default()))
            .unwrap();
        assert!(!assets.poll_import().unwrap().succeeded);
        assert_eq!(
            assets.import_status(),
            Some("Asset import failed: disk full")
        );
        assets.dismiss_import_status();
        assert_eq!(assets.import_status(), None);
    }

    #[test]
    fn preview_change_is_reported_once() {
        let mut assets = AssetLibraryState::default();
        assets.start_preview("a");
        assert_eq!(assets.previewing(), Some("a"));
        assert!(!assets.take_preview_change());
        assert_eq!(assets.stop_preview().as_deref(), Some("a"));
        assets.mark_preview_changed();
        assert!(assets.take_preview_change());
        assert!(!assets.take_preview_change());
    }
}
