//! `VoxidApp` adapters for audio files that are chosen and loaded without blocking the UI thread
//! (root ADR 0263): the file dialog, the result of a change that the daemon carries out in the
//! background, the held stops, and a quit that waits for a recording to stop. Changes of devices
//! are followed the same way, and a quit waits for what should be silent (root ADR 0278).

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use voxid::edit::DeviceKind;
use voxid::engine::FaultedSourceKind;
use voxid::ui_state::LOADING_THRESHOLD_MS;

use super::*;
use crate::bridge::deck_commit::{BackgroundCommitNews, PendingDeviceChange, StopOutcome};
use crate::bridge::player_desk::{PlayerNews, follow_items};
use crate::quit_guard::turning_off_quit_plan;
use crate::tray::DaemonLifecycleState;

const TARGET_GONE: &str = "The audio item is no longer there, so nothing was changed.";

/// What the diagnosis shows after a change.
#[derive(Debug, Clone)]
pub(super) struct ChangeResult {
    pub(super) done: Cow<'static, str>,
    /// Another fault remains.
    pub(super) done_with_issue: Cow<'static, str>,
    /// The change was refused without a reason.
    pub(super) failed: &'static str,
}

const FILE_CHOSEN: ChangeResult = ChangeResult {
    done: Cow::Borrowed("Updated audio file."),
    done_with_issue: Cow::Borrowed("Updated audio file, but another issue remains"),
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

/// Quit that waits for the held stop of the recording, or for devices to be silent.
#[derive(Clone, Copy)]
struct WaitingQuit {
    source: QuitRequestSource,
    mode: QuitTargetMode,
    /// The dialog about the devices has opened, and closing it ends the wait.
    is_shown: bool,
}

/// Changes on their way to the daemon, and what waits for them.
#[derive(Default)]
pub(super) struct AudioLoading {
    choice: Option<AudioFileChoice>,
    /// Since when the daemon carries out changes.
    since_ms: Option<u64>,
    /// Shown while it does so.
    ops: Vec<(String, OperationId)>,
    /// The diagnosis still has to show this.
    result_due: Option<ChangeResult>,
    /// Time of the last tick, to advance the recording time without an answer.
    ticked_at_ms: Option<u64>,
    quit_after_stop: Option<WaitingQuit>,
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

    /// Returns `true` until the daemon has taken every change that it carries out in the
    /// background, and has reported on them.
    #[must_use]
    pub fn is_applying_changes(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_applying_changes)
    }

    /// What to show for a device whose change is not in the sound yet. Short waits show nothing,
    /// so that nothing flickers.
    #[must_use]
    pub fn pending_device_change(
        &self,
        direction: IoDirection,
        id: &str,
    ) -> Option<PendingDeviceChange> {
        let kind = match direction {
            IoDirection::Input => DeviceKind::Input,
            IoDirection::Output => DeviceKind::Output,
        };
        let change = self.bridge.as_ref()?.pending_device_change(kind, id)?;
        let is_long = self
            .audio_loading
            .since_ms
            .is_some_and(|since| self.now_ms().saturating_sub(since) >= LOADING_THRESHOLD_MS);
        (is_long || change == PendingDeviceChange::NotApplied).then_some(change)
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
            self.show_after_background_commit(result);
            return true;
        }
        let message = self.last_error.clone();
        self.fail_audio_file(message.unwrap_or_else(|| result.failed.to_string()));
        false
    }

    /// Shows `result` in the diagnosis once the daemon has reported on the change.
    pub(super) fn show_after_background_commit(&mut self, result: ChangeResult) {
        self.audio_loading.result_due = Some(result);
        self.degraded_diagnosis_modal.feedback = None;
    }

    /// Follows the changes that the daemon carries out. Runs also while the window is hidden.
    pub(super) fn poll_background_commit(&mut self) -> bool {
        let is_dragging = self.drag_start_config_snapshot.is_some();
        self.advance_recording_time();
        let news = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.poll_background_commit(is_dragging))
            .unwrap_or_default();
        let mut dirty = !news.is_empty();
        self.show_background_commit_news(news);
        dirty |= self.show_change_result();
        dirty |= self.follow_applying_changes();
        dirty | self.poll_quit_after_stop()
    }

    fn show_background_commit_news(&mut self, news: BackgroundCommitNews) {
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
        self.show_player_news(news.player);
    }

    /// Follows the player (root ADR 0262).
    fn show_player_news(&mut self, news: PlayerNews) {
        for (from, to) in &news.others {
            // Undoing an own change must not undo that of another program.
            for config in self.undo_stack.iter_mut().chain(&mut self.redo_stack) {
                *config = follow_items(std::mem::take(config), from, to);
            }
        }
        if news.changed {
            self.show_bridge_config();
        }
        if let Some(message) = news.refused {
            // They hold what the player has refused.
            self.undo_stack.clear();
            self.redo_stack.clear();
            if self.audio_loading.result_due.take().is_some() {
                self.fail_audio_file(message.clone());
            }
            self.last_error = Some(message);
        }
        if let Some(message) = news.not_played {
            self.deck.restart_playback_polling();
            self.last_error = Some(message);
        }
        if let Some(notice) = news.notice {
            self.last_error = Some(notice);
        }
    }

    fn show_stop_outcome(&mut self, outcome: StopOutcome) {
        match outcome {
            StopOutcome::RecordingStopped(status) => self.handle_recording_stopped(*status),
            StopOutcome::Failed { message } => {
                self.audio_loading.quit_after_stop = None;
                self.recording_status_notice = Some(message.clone());
                self.last_error = Some(message);
            }
        }
    }

    /// Shows what became of a change once the daemon has reported on it.
    fn show_change_result(&mut self) -> bool {
        if self.is_applying_changes() {
            return false;
        }
        let Some(result) = self.audio_loading.result_due.take() else {
            return false;
        };
        self.show_degraded_recovery_result(&result.done, &result.done_with_issue);
        true
    }

    fn follow_applying_changes(&mut self) -> bool {
        let labels = self
            .bridge
            .as_ref()
            .map(GuiEngineBridge::applying_labels)
            .unwrap_or_default();
        let now_ms = self.now_ms();
        let since_ms = (!labels.is_empty()).then(|| self.audio_loading.since_ms.unwrap_or(now_ms));
        self.audio_loading.since_ms = since_ms;
        let shown = self.audio_loading.ops.iter().map(|(label, _)| label);
        if shown.eq(&labels) {
            return false;
        }
        let tracker = &mut self.state.loading_tracker;
        for (_, op_id) in self.audio_loading.ops.drain(..) {
            tracker.finish(op_id);
        }
        // Another wording does not start the wait anew.
        let since_ms = since_ms.unwrap_or(now_ms);
        self.audio_loading.ops = labels
            .into_iter()
            .map(|label| (label.clone(), tracker.start(label, since_ms, false)))
            .collect();
        true
    }

    /// The daemon does not tell the recording time while it carries out a commit.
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
            .is_some_and(GuiEngineBridge::is_background_commit_pending);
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

    /// Whether `mode` ends the process while a device that should be silent may still play
    /// (root ADR 0278).
    fn must_silence_before_quit(&self, mode: QuitTargetMode) -> bool {
        super::quit_controller::leaves_daemon_running(mode, self.resident.is_tray_active())
            && self
                .bridge
                .as_ref()
                .is_some_and(GuiEngineBridge::is_silencing)
    }

    /// Lets the quit wait until the devices that should be silent are so, and shows that. Returns
    /// `false` when there is nothing to wait for.
    pub(super) fn quit_after_silencing(
        &mut self,
        source: QuitRequestSource,
        mode: QuitTargetMode,
    ) -> bool {
        if !self.must_silence_before_quit(mode) {
            return false;
        }
        self.audio_loading.quit_after_stop = Some(WaitingQuit {
            source,
            mode,
            is_shown: true,
        });
        self.open_confirmation_overlay(OverlayState::QuitConfirmation(QuitConfirmationState {
            source,
            plan: turning_off_quit_plan(mode),
        }));
        self.restore_window_from_hidden();
        true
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
        self.close_overlay_of(OverlayKind::QuitConfirmation);
        if !self.quit_after_silencing(source, mode) {
            self.audio_loading.quit_after_stop = Some(WaitingQuit {
                source,
                mode,
                is_shown: false,
            });
        }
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
        let Some(quit) = self.audio_loading.quit_after_stop else {
            return false;
        };
        let WaitingQuit { source, mode, .. } = quit;
        if quit.is_shown && self.ui.quit_confirmation().is_none() {
            self.audio_loading.quit_after_stop = None;
            return true;
        }
        // The choice to quit anyway is there from the start, so the wait has no end of its own.
        if self.must_silence_before_quit(mode) {
            return !quit.is_shown && self.quit_after_silencing(source, mode);
        }
        if self.is_recording_stop_held() {
            if self.may_daemon_stop_soon() {
                return false;
            }
            self.audio_loading.quit_after_stop = None;
            self.close_overlay_of(OverlayKind::QuitConfirmation);
            self.audio_loading.quit_outcome = Some(self.request_quit(source));
            return true;
        }
        self.audio_loading.quit_after_stop = None;
        if self.execute_quit(source, mode, false) == Ok(true) {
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

    /// Ticks until the daemon has taken every change. For tests whose daemon answers.
    #[doc(hidden)]
    pub fn finish_loading_audio_for_test(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut asked = None;
        loop {
            if self.is_choosing_audio_file() || self.is_applying_changes() {
                asked = None;
            } else if let Some(bridge) = &mut self.bridge {
                if asked.is_none() {
                    asked = bridge.ask_player_again_for_test();
                }
                if asked.is_none_or(|asked| bridge.has_player_settled_for_test(asked)) {
                    break;
                }
            } else {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the changes are never applied: {:?}, choosing {}, error {:?}",
                self.bridge.as_ref().map(GuiEngineBridge::applying_labels),
                self.is_choosing_audio_file(),
                self.last_error
            );
            let _ = self.tick_ui_outcome();
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = self.tick_ui_outcome();
    }
}
