//! `VoxidApp` adapter that searches for moved audio files while the diagnosis is open, and lets the
//! user take the found ones (root ADR 0261).

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use voxid::engine::{FaultReasonKind, FaultedSourceKind};
use voxid::missing_files::{MissingFile, MissingFileResult, MissingFileSearch, MissingFilesReport};

use super::deck_commit_adapter::ChangeResult;
use super::*;
use crate::state_actions::AudioFileRelink;

const FILES_RELINKED: ChangeResult = ChangeResult {
    done: Cow::Borrowed("Updated audio files."),
    done_with_issue: Cow::Borrowed("Updated audio files, but another issue remains"),
    failed: "Could not update the audio files.",
};
const FILES_CHANGED: &str =
    "The files have changed since the search. Close and open this diagnosis to search again.";
const FILE_REMOVED: ChangeResult = ChangeResult {
    done: Cow::Borrowed("Removed. Undo brings it back."),
    done_with_issue: Cow::Borrowed("Removed, but another issue remains"),
    failed: "Could not remove it.",
};

/// Searches for moved files until the flag is set. Tests replace it.
pub type MissingFileFinder =
    Arc<dyn Fn(&MissingFileSearch, &AtomicBool) -> MissingFilesReport + Send + Sync>;

struct RunningSearch {
    is_cancelled: Arc<AtomicBool>,
    report: Receiver<MissingFilesReport>,
}

/// Search of the open diagnosis.
pub(super) struct MissingFiles {
    finder: MissingFileFinder,
    /// Stays until its thread has ended, also after the diagnosis was closed.
    running: Option<RunningSearch>,
    /// The open diagnosis has started its one search.
    is_searched: bool,
    report: Option<MissingFilesReport>,
    /// Found files that no longer fit, looked up after the button was pressed. Those of `files`
    /// that are not in it are taken.
    checking: Option<FoundFileCheck>,
}

struct FoundFileCheck {
    files: Vec<AudioFileRelink>,
    outdated: Receiver<Vec<MissingFile>>,
}

impl Default for MissingFiles {
    fn default() -> Self {
        Self {
            finder: Arc::new(MissingFileSearch::run),
            running: None,
            is_searched: false,
            report: None,
            checking: None,
        }
    }
}

impl VoxidApp {
    #[doc(hidden)]
    pub fn set_missing_file_finder_for_test(&mut self, finder: MissingFileFinder) {
        self.missing_files.finder = finder;
    }

    /// Whether the open diagnosis waits for the result of its search.
    #[must_use]
    pub fn is_searching_missing_files(&self) -> bool {
        self.missing_files.is_searched
            && self.missing_files.report.is_none()
            && self.missing_files.running.is_some()
    }

    /// Whether a part of the places was left out.
    #[must_use]
    pub fn is_missing_file_search_incomplete(&self) -> bool {
        self.missing_files
            .report
            .as_ref()
            .is_some_and(|report| report.incomplete)
    }

    /// Found files whose track or pad still has the path that was searched for.
    #[must_use]
    pub fn found_audio_files(&self) -> Vec<AudioFileRelink> {
        let items = self.missing_files.report.iter().flat_map(|r| &r.items);
        items
            .filter(|item| self.is_still_registered(item))
            .filter_map(|item| match &item.result {
                MissingFileResult::Found { path } => Some(AudioFileRelink {
                    source_kind: item.source_kind,
                    source_id: item.source_id.clone(),
                    old_path: item.old_path.clone(),
                    path: path.clone(),
                }),
                _ => None,
            })
            .collect()
    }

    /// What the card of a missing file says about the search, when the user has to act.
    #[must_use]
    pub fn missing_file_note(&self, kind: FaultedSourceKind, id: &str) -> Option<String> {
        let mut items = self.missing_files.report.iter().flat_map(|r| &r.items);
        let item = items.find(|item| item.source_kind == kind && item.source_id == id)?;
        if !self.is_still_registered(item) {
            return None;
        }
        match &item.result {
            MissingFileResult::Found { .. } => None,
            MissingFileResult::NotFound => Some(
                "No file of this name was found in the asset folders or the original folder."
                    .to_string(),
            ),
            MissingFileResult::Ambiguous { total, paths } => {
                let noun = if *total == 1 { "file" } else { "files" };
                let mut note = format!(
                    "{total} {noun} of this name found, but it is not clear which one belongs here. Choose it yourself:"
                );
                for path in paths {
                    note.push('\n');
                    note.push_str(path);
                }
                if *total > paths.len() {
                    note.push_str("\n...");
                }
                Some(note)
            }
        }
    }

    fn is_still_registered(&self, item: &MissingFile) -> bool {
        crate::state_actions::deck_item_path(
            &self.desired_config,
            item.source_kind,
            &item.source_id,
        ) == Some(item.old_path.as_str())
    }

    /// Name on the screen of a track or a pad.
    pub(super) fn audio_file_name(&self, kind: FaultedSourceKind, id: &str) -> String {
        let config = &self.desired_config;
        let track_name = |deck: TrackDeck| {
            let mut tracks = deck.tracks(config).iter();
            tracks.find(|t| t.id == id).map(|t| t.name.clone())
        };
        let name = match kind {
            FaultedSourceKind::BgmTrack => track_name(TrackDeck::Bgm),
            FaultedSourceKind::FoleyTrack => track_name(TrackDeck::Foley),
            _ => {
                let mut pads = config.se_buttons.iter();
                pads.find(|b| b.id == id).map(|b| b.label.clone())
            }
        };
        name.unwrap_or_else(|| id.to_string())
    }

    /// Follows the diagnosis: one search each time it is open with a missing file, and none after
    /// it has closed.
    pub(super) fn poll_missing_files(&mut self) -> bool {
        let is_applied = self.poll_found_file_check();
        let is_open = self.ui.is_degraded_diagnosis_open();
        if !is_open {
            self.missing_files.is_searched = false;
            self.missing_files.report = None;
            if let Some(running) = &self.missing_files.running {
                running.is_cancelled.store(true, Ordering::Relaxed);
            }
        }
        let mut dirty = is_applied;
        if let Some(running) = &self.missing_files.running {
            let report = match running.report.try_recv() {
                Err(TryRecvError::Empty) => return is_applied,
                Ok(report) => Some(report),
                Err(TryRecvError::Disconnected) => None,
            };
            let is_wanted = !running.is_cancelled.load(Ordering::Relaxed);
            self.missing_files.running = None;
            if is_wanted {
                self.missing_files.report = report;
            }
            dirty |= is_open;
        }
        if is_open && !self.missing_files.is_searched && self.has_missing_file_fault() {
            self.start_missing_file_search();
            dirty = true;
        }
        dirty
    }

    fn has_missing_file_fault(&self) -> bool {
        let diagnostics = self
            .bridge
            .as_ref()
            .and_then(GuiEngineBridge::local_io_diagnostics_snapshot);
        diagnostics.is_some_and(|diagnostics| {
            diagnostics.faulted_devices.iter().any(|fault| {
                fault.reason_kind == FaultReasonKind::FileMissing
                    && is_audio_file(fault.source_kind)
            })
        })
    }

    fn start_missing_file_search(&mut self) {
        self.missing_files.is_searched = true;
        let home_dir = std::env::home_dir();
        let search = MissingFileSearch {
            config: self.desired_config.clone(),
            base_dir: self
                .bridge
                .as_ref()
                .and_then(|bridge| bridge.asset_scan_spec().0),
            guarded_dirs: if cfg!(target_os = "macos") {
                voxid::missing_files::macos_guarded_dirs(home_dir.as_deref())
            } else {
                Vec::new()
            },
            home_dir,
            ..MissingFileSearch::default()
        };
        let finder = Arc::clone(&self.missing_files.finder);
        let is_cancelled = Arc::new(AtomicBool::new(false));
        let (tx, report) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("voxid-missing-files".to_string())
            .spawn({
                let is_cancelled = Arc::clone(&is_cancelled);
                move || {
                    let _ = tx.send(finder(&search, &is_cancelled));
                }
            });
        // Without a thread the diagnosis is as if nothing had been searched.
        if spawned.is_ok() {
            self.missing_files.running = Some(RunningSearch {
                is_cancelled,
                report,
            });
        }
    }

    /// Whether the found files are looked at again before they are taken.
    #[must_use]
    pub const fn is_checking_found_files(&self) -> bool {
        self.missing_files.checking.is_some()
    }

    /// Looks at the found files again on a thread. [`Self::poll_missing_files`] takes those that
    /// still fit.
    pub(super) fn use_found_audio_files(&mut self) -> bool {
        let files = self.found_audio_files();
        let Some(report) = self.missing_files.report.clone() else {
            return false;
        };
        if files.is_empty() || self.is_checking_found_files() {
            return false;
        }
        let config = self.desired_config.clone();
        let (tx, outdated) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("voxid-found-files".to_string())
            .spawn(move || {
                let _ = tx.send(report.outdated(&config));
            });
        if let Err(err) = spawned {
            self.fail_audio_file(format!("Could not check the files: {err}"));
            return false;
        }
        self.missing_files.checking = Some(FoundFileCheck { files, outdated });
        true
    }

    /// Takes the checked files as one change with one undo step. Waits while a value is dragged.
    fn poll_found_file_check(&mut self) -> bool {
        if self.drag_start_config_snapshot.is_some() {
            return false;
        }
        let Some(check) = &self.missing_files.checking else {
            return false;
        };
        let outdated = match check.outdated.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(outdated) => Some(outdated),
            Err(TryRecvError::Disconnected) => None,
        };
        let Some(mut check) = self.missing_files.checking.take() else {
            return false;
        };
        match outdated {
            Some(outdated) => {
                check.files.retain(|file| {
                    !outdated.iter().any(|item| {
                        item.source_kind == file.source_kind && item.source_id == file.source_id
                    })
                });
                if let Some(report) = &mut self.missing_files.report {
                    report.items.retain(|item| !outdated.contains(item));
                }
            }
            None => check.files.clear(),
        }
        if check.files.is_empty() {
            self.fail_audio_file(FILES_CHANGED);
            return true;
        }
        self.change_audio_files(FILES_RELINKED, |app| {
            app.dispatch_with_undo(StateAction::RelinkAudioFiles { files: check.files })
        });
        true
    }

    /// Removes the track or the pad of a missing file. The file system is not touched.
    pub(super) fn remove_faulted_audio_file(&mut self, kind: FaultedSourceKind, id: &str) -> bool {
        self.change_audio_files(FILE_REMOVED, |app| match kind {
            FaultedSourceKind::BgmTrack => app.remove_bgm_track(id),
            FaultedSourceKind::FoleyTrack => app.remove_foley_track(id),
            FaultedSourceKind::SeButton => app.remove_se_button(id),
            _ => false,
        })
    }
}

pub(super) const fn is_audio_file(kind: FaultedSourceKind) -> bool {
    matches!(
        kind,
        FaultedSourceKind::BgmTrack | FaultedSourceKind::FoleyTrack | FaultedSourceKind::SeButton
    )
}
