//! `VoxidApp` adapters for audio files that are chosen and loaded without blocking the UI thread
//! (root ADR 0263): the file dialog, the result of a change of the deck contents, the held stops,
//! and a quit that waits for a recording to stop.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use voxid::engine::FaultedSourceKind;

use super::*;
use crate::bridge::deck_commit::{DeckCommitNews, HeldStop, StopOutcome};
use crate::tray::DaemonLifecycleState;

const TARGET_GONE: &str = "The audio item is no longer there, so nothing was changed.";

/// What the diagnosis shows after a change of audio files.
#[derive(Debug, Clone, Copy)]
pub(super) struct ChangeResult {
    pub(super) done: &'static str,
    /// Another fault remains.
    pub(super) done_with_issue: &'static str,
    /// The change was refused without a reason.
    pub(super) failed: &'static str,
}

const FILE_CHOSEN: ChangeResult = ChangeResult {
    done: "Updated audio file.",
    done_with_issue: "Updated audio file, but another issue remains",
    failed: "Could not update audio file.",
};

/// Time after which a daemon that cannot be reached no longer holds a quit, same as for one that
/// does not respond.
const UNREACHABLE_AFTER_MS: u64 = 3_000;

/// An open file dialog.
struct AudioFileChoice {
    source_id: String,
    source_kind: FaultedSourceKind,
    config_profile: Option<String>,
    op_id: OperationId,
    chosen: Receiver<Option<String>>,
}

/// Audio files on their way to the daemon, and what waits for them.
#[derive(Default)]
pub(super) struct AudioLoading {
    choice: Option<AudioFileChoice>,
    /// Shown while files load.
    op_id: Option<OperationId>,
    /// The diagnosis still has to show this.
    result_due: Option<ChangeResult>,
    /// Time of the last tick, to advance the recording time without an answer.
    ticked_at_ms: Option<u64>,
    /// Quit that waits for the held stop of the recording.
    quit_after_stop: Option<(QuitRequestSource, QuitTargetMode)>,
    /// Outcome of that quit, for the caller that can close the window.
    quit_outcome: Option<QuitRequestOutcome>,
    /// Since when the daemon cannot be reached, or restarts.
    unreachable_since_ms: Option<u64>,
}

impl VoxidApp {
    /// Returns `true` while a file dialog is open. Only one opens at a time.
    #[must_use]
    pub const fn is_choosing_audio_file(&self) -> bool {
        self.audio_loading.choice.is_some()
    }

    /// Returns `true` until the daemon has taken every audio file and reported on them.
    #[must_use]
    pub fn is_loading_audio_files(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_loading_audio_files)
    }

    /// Whether the fault of a deck track or an SE pad is about the file before the current one.
    pub(super) fn is_deck_item_loading(&self, kind: FaultedSourceKind, id: &str) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|bridge| bridge.is_deck_item_loading(kind, id))
    }

    /// Opens a file dialog for a deck track or an SE pad and returns at once.
    /// [`Self::poll_audio_file_choice`] applies the file. Returns `true` when a dialog opened.
    pub(super) fn choose_audio_file(
        &mut self,
        source_id: String,
        source_kind: FaultedSourceKind,
    ) -> bool {
        if self.is_choosing_audio_file() {
            return false;
        }
        if !self.audio_file_picker.is_supported() {
            self.fail_audio_file("File selection dialog is not available on this platform. Update the audio file path from the channel settings.");
            return false;
        }
        if let Err(message) = self.ensure_daemon_attached() {
            self.fail_audio_file(message);
            return false;
        }
        let picker = Arc::clone(&self.audio_file_picker);
        let (tx, chosen) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("voxid-audio-file-dialog".to_string())
            .spawn(move || {
                let _ = tx.send(picker.pick_audio_file("Choose an audio file"));
            });
        if let Err(err) = spawned {
            self.fail_audio_file(format!("Could not open the file dialog: {err}"));
            return false;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing audio file...", now_ms, false);
        self.audio_loading.choice = Some(AudioFileChoice {
            source_id,
            source_kind,
            config_profile: self.desired_config.active_config_profile.clone(),
            op_id,
            chosen,
        });
        true
    }

    fn ensure_daemon_attached(&self) -> Result<(), String> {
        let attached = self.bridge.as_ref().map_or(
            Err(voxid::engine::EngineError::NotRunning),
            GuiEngineBridge::ensure_daemon_attached,
        );
        attached.map_err(|err| err.to_string())
    }

    pub(super) fn fail_audio_file(&mut self, message: impl Into<String>) {
        self.degraded_diagnosis_modal.feedback = Some(DegradedRecoveryFeedback::Failed {
            message: message.into(),
        });
    }

    /// Applies the file chosen in the dialog. Waits while a value is dragged, as
    /// [`Self::poll_deck_add`] does.
    pub(super) fn poll_audio_file_choice(&mut self) -> bool {
        if self.drag_start_config_snapshot.is_some() {
            return false;
        }
        let Some(choice) = &self.audio_loading.choice else {
            return false;
        };
        let path = match choice.chosen.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(path) => path,
            Err(TryRecvError::Disconnected) => None,
        };
        if let Some(choice) = self.audio_loading.choice.take() {
            self.state.loading_tracker.finish(choice.op_id);
            if let Some(path) = path {
                self.apply_chosen_audio_file(choice, path);
            }
        }
        true
    }

    fn apply_chosen_audio_file(&mut self, choice: AudioFileChoice, path: String) {
        if let Err(message) = self.ensure_daemon_attached() {
            self.fail_audio_file(message);
            return;
        }
        let config = &self.desired_config;
        let id = choice.source_id;
        let has_track = |deck: TrackDeck| deck.tracks(config).iter().any(|track| track.id == id);
        let (is_there, deck) = match choice.source_kind {
            FaultedSourceKind::BgmTrack => (has_track(TrackDeck::Bgm), Some(TrackDeck::Bgm)),
            FaultedSourceKind::FoleyTrack => (has_track(TrackDeck::Foley), Some(TrackDeck::Foley)),
            FaultedSourceKind::SeButton => (config.se_buttons.iter().any(|b| b.id == id), None),
            _ => (false, None),
        };
        if !is_there || config.active_config_profile != choice.config_profile {
            self.fail_audio_file(TARGET_GONE);
            return;
        }
        let action = match deck {
            Some(deck) => StateAction::SetTrackAudioFile { deck, id, path },
            None => StateAction::SetSeButtonAudioFile { id, path },
        };
        self.change_audio_files(FILE_CHOSEN, |app| app.dispatch_with_undo(action));
    }

    /// Runs `change` from the diagnosis and saves. The daemon takes the files in the background, and
    /// the diagnosis shows the result after that.
    pub(super) fn change_audio_files(
        &mut self,
        result: ChangeResult,
        change: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        if let Err(message) = self.ensure_daemon_attached() {
            self.fail_audio_file(message);
            return false;
        }
        // While the daemon loads, this saves nothing: the configuration is saved once it is taken.
        if change(self) && self.dispatch_effect(BridgeEffect::SaveConfigNow) {
            self.audio_loading.result_due = Some(result);
            self.degraded_diagnosis_modal.feedback = None;
            return true;
        }
        let message = self.last_error.clone();
        self.fail_audio_file(message.unwrap_or_else(|| result.failed.to_string()));
        false
    }

    /// Follows the audio files that the daemon loads. Runs also while the window is hidden.
    pub(super) fn poll_deck_commit(&mut self) -> bool {
        let is_dragging = self.drag_start_config_snapshot.is_some();
        self.advance_recording_time();
        let news = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.poll_deck_commit(is_dragging))
            .unwrap_or_default();
        let mut dirty = !news.is_empty();
        self.show_deck_commit_news(news);
        dirty |= self.show_audio_file_result();
        dirty |= self.follow_loading_audio();
        dirty | self.poll_quit_after_stop()
    }

    fn show_deck_commit_news(&mut self, news: DeckCommitNews) {
        if news.config_changed {
            self.show_bridge_config();
            self.drain_bridge_warnings();
        }
        if news.save_error.is_some() {
            self.last_error = news.save_error;
        }
        if let Some(message) = news.refused {
            // They hold what the daemon has refused.
            self.undo_stack.clear();
            self.redo_stack.clear();
            if self.audio_loading.result_due.take().is_some() {
                self.fail_audio_file(message.clone());
            }
            self.last_error = Some(message);
        }
        for stop in news.stops {
            self.show_stop_outcome(stop);
        }
    }

    fn show_stop_outcome(&mut self, outcome: StopOutcome) {
        match outcome {
            StopOutcome::RecordingStopped(status) => self.handle_recording_stopped(*status),
            StopOutcome::Stopped(HeldStop::Bgm { mode, .. }) => {
                let mode = mode.unwrap_or(self.desired_config.bgm_deck.transition_mode);
                self.deck.request_bgm_stop(mode);
            }
            StopOutcome::Stopped(HeldStop::Foley { track_id }) => {
                self.deck.request_foley(&track_id, false);
            }
            // The periodic question brings the counts.
            StopOutcome::Stopped(HeldStop::SeQueue { .. } | HeldStop::Recording { .. }) => {}
            StopOutcome::Failed { stop, message } => {
                if matches!(stop, HeldStop::Recording { .. }) {
                    self.audio_loading.quit_after_stop = None;
                    self.recording_status_notice = Some(message.clone());
                }
                self.last_error = Some(message);
            }
        }
    }

    /// Shows what became of a chosen file once the daemon has reported on it.
    fn show_audio_file_result(&mut self) -> bool {
        if self.is_loading_audio_files() {
            return false;
        }
        let Some(result) = self.audio_loading.result_due.take() else {
            return false;
        };
        self.show_degraded_recovery_result(result.done, result.done_with_issue);
        true
    }

    fn follow_loading_audio(&mut self) -> bool {
        match (self.is_loading_audio_files(), self.audio_loading.op_id) {
            (true, None) => {
                let now_ms = self.now_ms();
                let tracker = &mut self.state.loading_tracker;
                self.audio_loading.op_id = Some(tracker.start("Loading audio...", now_ms, false));
                true
            }
            (false, Some(op_id)) => {
                self.state.loading_tracker.finish(op_id);
                self.audio_loading.op_id = None;
                true
            }
            _ => false,
        }
    }

    /// The daemon does not tell the recording time while it decodes audio files.
    fn advance_recording_time(&mut self) {
        let now_ms = self.now_ms();
        let elapsed = self
            .audio_loading
            .ticked_at_ms
            .replace(now_ms)
            .map_or(0, |last| now_ms.saturating_sub(last));
        let is_pending = self
            .bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_deck_commit_pending);
        let status = &mut self.state.audio_status;
        if is_pending && status.recording_active {
            status.recording_elapsed_ms = status.recording_elapsed_ms.saturating_add(elapsed);
        }
    }

    pub(super) fn is_recording_stop_held(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_recording_stop_held)
    }

    /// Lets the quit wait for the held stop of the recording. Returns `false` when none is held,
    /// or when the daemon does not respond or cannot be reached and the user has to choose.
    pub(super) fn quit_after_recording_stop(
        &mut self,
        source: QuitRequestSource,
        mode: QuitTargetMode,
    ) -> bool {
        if !self.is_recording_stop_held() || !self.may_daemon_stop_soon() {
            return false;
        }
        self.audio_loading.quit_after_stop = Some((source, mode));
        self.close_overlay_of(OverlayKind::QuitConfirmation);
        true
    }

    fn may_daemon_stop_soon(&self) -> bool {
        let is_unreachable = self
            .audio_loading
            .unreachable_since_ms
            .is_some_and(|since| self.now_ms().saturating_sub(since) >= UNREACHABLE_AFTER_MS);
        !is_unreachable
            && self
                .bridge
                .as_ref()
                .is_none_or(|bridge| bridge.ensure_daemon_responds().is_ok())
    }

    fn follow_reachability(&mut self) {
        let is_unreachable = self.bridge.as_ref().is_some_and(|bridge| {
            matches!(
                bridge.daemon_lifecycle_state(),
                DaemonLifecycleState::Disconnected
                    | DaemonLifecycleState::Restarting
                    | DaemonLifecycleState::Error { .. }
            )
        });
        let since = self.audio_loading.unreachable_since_ms;
        self.audio_loading.unreachable_since_ms =
            is_unreachable.then(|| since.unwrap_or_else(|| self.now_ms()));
    }

    fn poll_quit_after_stop(&mut self) -> bool {
        self.follow_reachability();
        let Some((source, mode)) = self.audio_loading.quit_after_stop else {
            return false;
        };
        if self.is_recording_stop_held() {
            if self.may_daemon_stop_soon() {
                return false;
            }
            self.audio_loading.quit_after_stop = None;
            self.audio_loading.quit_outcome = Some(self.request_quit(source));
            return true;
        }
        self.audio_loading.quit_after_stop = None;
        if self.execute_quit(source, mode, false).is_ok() {
            self.audio_loading.quit_outcome = Some(QuitRequestOutcome::ProceedQuit(mode));
        }
        true
    }

    /// Returns how a quit ended that had waited for the recording to stop, once.
    pub fn take_quit_outcome(&mut self) -> Option<QuitRequestOutcome> {
        self.audio_loading.quit_outcome.take()
    }

    pub(super) fn cancel_quit_after_stop(&mut self) {
        self.audio_loading.quit_after_stop = None;
    }

    /// Ticks until the daemon has taken every audio file. For tests whose daemon answers.
    #[doc(hidden)]
    pub fn finish_loading_audio_for_test(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while self.is_choosing_audio_file() || self.is_loading_audio_files() {
            assert!(
                std::time::Instant::now() < deadline,
                "the loading of audio files never ends"
            );
            let _ = self.tick_ui_outcome();
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = self.tick_ui_outcome();
    }
}
