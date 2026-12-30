//! State of the bottom decks: the BGM selection, what the decks show as playing, the view of the
//! SE pads, and the assets being added to a deck (root ADR 0240).

#[cfg(not(target_family = "wasm"))]
use std::collections::VecDeque;
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::sync::{
    Arc,
    mpsc::{Receiver, TryRecvError},
};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{AudioTrackConfig, BgmDeckConfig, BgmTransitionMode};
use voxid::engine::{PlaybackSnapshot, SeQueueStatusEntry};
#[cfg(not(target_family = "wasm"))]
use voxid::ui_state::OperationId;

use crate::features::deck_playback::{DeckPlaybackView, PlaybackUpdate};

/// Minimum interval between SE queue status polls (ADR 0181).
pub const SE_QUEUE_POLL_INTERVAL_MS: u64 = 250;

/// Minimum interval between playback state polls (root ADR 0238).
pub const PLAYBACK_POLL_INTERVAL_MS: u64 = 250;

/// Asset to add to a deck.
#[derive(Debug, Clone)]
pub struct PendingDeckAdd {
    pub asset: AudioAssetEntry,
    pub target: DeckAddTarget,
}

/// Deck that gets the asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeckAddTarget {
    Bgm,
    Foley,
    SePad { preferred_queue_id: Option<String> },
}

/// Request whose audio file was checked.
#[cfg(not(target_family = "wasm"))]
pub struct DeckAddOutcome {
    pub request: PendingDeckAdd,
    pub result: Result<(), String>,
}

/// Checks whether an audio file can be decoded. Runs on a thread.
#[cfg(not(target_family = "wasm"))]
type CheckAudioFile = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;

/// Decodes the whole file, so that a file broken in the middle fails too.
#[cfg(not(target_family = "wasm"))]
fn decode_audio_file(path: &Path) -> Result<(), String> {
    use voxid::file_source::{AudioFileDecoder as _, SymphoniaAudioDecoder};

    SymphoniaAudioDecoder
        .decode_stereo_48khz(path)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Addition whose file is being checked on a thread.
#[cfg(not(target_family = "wasm"))]
struct RunningDeckAdd {
    request: PendingDeckAdd,
    result_rx: Receiver<Result<(), String>>,
}

/// Track selected on the BGM deck when the user has not chosen one: the last active track, or the
/// first one.
fn initial_bgm_selection(deck: &BgmDeckConfig) -> Option<String> {
    deck.active_track_id
        .clone()
        .filter(|id| deck.has_track(id))
        .or_else(|| deck.tracks.first().map(|t| t.id.clone()))
}

fn is_poll_due(last_ms: Option<u64>, now_ms: u64, interval_ms: u64) -> bool {
    last_ms.is_none_or(|last_ms| now_ms.saturating_sub(last_ms) >= interval_ms)
}

/// State of the BGM deck, the foley loops, and the SE pads that is not part of the configuration.
pub struct DeckState {
    /// Playback state of the BGM deck and the foley loops (root ADR 0238). The playing BGM track
    /// may differ from the selection after a drop (ADR 0209).
    deck_playback: DeckPlaybackView,
    /// `None` makes the next tick read the playback state without waiting for the interval.
    last_playback_poll_ms: Option<u64>,
    bgm_selected_track_id: Option<String>,
    se_search_query: String,
    se_search_focused: bool,
    se_page_index: usize,
    bgm_list_scroll: gpui::ScrollHandle,
    foley_list_scroll: gpui::ScrollHandle,
    se_list_scroll: gpui::ScrollHandle,
    cached_se_queue_statuses: Vec<SeQueueStatusEntry>,
    last_se_queue_poll_ms: Option<u64>,
    #[cfg(not(target_family = "wasm"))]
    deck_add_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    running_deck_add: Option<RunningDeckAdd>,
    #[cfg(not(target_family = "wasm"))]
    queued_deck_adds: VecDeque<PendingDeckAdd>,
    #[cfg(not(target_family = "wasm"))]
    check_audio_file: CheckAudioFile,
}

impl DeckState {
    /// Starts with the selection of `deck` and an unknown playback state.
    #[must_use]
    pub fn new(deck: &BgmDeckConfig) -> Self {
        Self {
            deck_playback: DeckPlaybackView::default(),
            last_playback_poll_ms: None,
            bgm_selected_track_id: initial_bgm_selection(deck),
            se_search_query: String::new(),
            se_search_focused: false,
            se_page_index: 0,
            bgm_list_scroll: gpui::ScrollHandle::new(),
            foley_list_scroll: gpui::ScrollHandle::new(),
            se_list_scroll: gpui::ScrollHandle::new(),
            cached_se_queue_statuses: Vec::new(),
            last_se_queue_poll_ms: None,
            #[cfg(not(target_family = "wasm"))]
            deck_add_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            running_deck_add: None,
            #[cfg(not(target_family = "wasm"))]
            queued_deck_adds: VecDeque::new(),
            #[cfg(not(target_family = "wasm"))]
            check_audio_file: Arc::new(decode_audio_file),
        }
    }

    pub(crate) fn bgm_list_scroll(&self) -> &gpui::ScrollHandle {
        &self.bgm_list_scroll
    }

    pub(crate) fn foley_list_scroll(&self) -> &gpui::ScrollHandle {
        &self.foley_list_scroll
    }

    pub(crate) fn se_list_scroll(&self) -> &gpui::ScrollHandle {
        &self.se_list_scroll
    }

    /// Takes the selection of the BGM deck from `deck` again, for a new engine. The view of the
    /// SE pads stays.
    pub fn reset_bgm_selection(&mut self, deck: &BgmDeckConfig) {
        self.bgm_selected_track_id = initial_bgm_selection(deck);
    }

    // --- BGM deck and foley loops ---

    #[must_use]
    pub fn selected_bgm_track(&self) -> Option<&str> {
        self.bgm_selected_track_id.as_deref()
    }

    pub fn select_bgm_track(&mut self, track_id: impl Into<String>) {
        self.bgm_selected_track_id = Some(track_id.into());
    }

    /// Adjusts the selection and the playback display to an edited configuration.
    ///
    /// The engine keeps decks playing across edits, except when the playing track or the deck's
    /// enabled input goes away (ADR 0223).
    pub fn follow_config(
        &mut self,
        bgm_deck: &BgmDeckConfig,
        bgm_enabled: bool,
        foley_tracks: &[AudioTrackConfig],
        foley_enabled: bool,
    ) {
        if self
            .selected_bgm_track()
            .is_none_or(|selected| !bgm_deck.has_track(selected))
        {
            self.bgm_selected_track_id = initial_bgm_selection(bgm_deck);
        }
        self.deck_playback
            .retain_bgm(|id| bgm_enabled && id.is_none_or(|id| bgm_deck.has_track(id)));
        self.deck_playback
            .retain_foley(|id| foley_enabled && foley_tracks.iter().any(|t| t.id == id));
    }

    #[must_use]
    pub const fn playback(&self) -> &DeckPlaybackView {
        &self.deck_playback
    }

    /// Shows the BGM that the engine was asked to play, and reads the state on the next tick.
    pub fn request_bgm_play(&mut self, track_id: Option<String>) {
        self.deck_playback.request_bgm_play(track_id);
        self.last_playback_poll_ms = None;
    }

    /// Shows the BGM that the engine was asked to stop with the transition `mode`, and reads the
    /// state on the next tick.
    pub fn request_bgm_stop(&mut self, mode: BgmTransitionMode) {
        self.deck_playback
            .request_bgm_stop(mode == BgmTransitionMode::Fade);
        self.last_playback_poll_ms = None;
    }

    /// Shows the foley loop that the engine was asked to start or stop, and reads the state on
    /// the next tick.
    pub fn request_foley(&mut self, track_id: &str, playing: bool) {
        self.deck_playback.request_foley(track_id, playing);
        self.last_playback_poll_ms = None;
    }

    #[must_use]
    pub fn is_playback_poll_due(&self, now_ms: u64) -> bool {
        is_poll_due(
            self.last_playback_poll_ms,
            now_ms,
            PLAYBACK_POLL_INTERVAL_MS,
        )
    }

    /// Starts the interval to the next poll of the playback state.
    pub const fn note_playback_poll(&mut self, now_ms: u64) {
        self.last_playback_poll_ms = Some(now_ms);
    }

    /// Shows the playback state of the daemon. Selects the BGM track that started when `bgm_deck`
    /// has it: another client may have started it, and the deck names the selected one.
    pub fn show_playback(
        &mut self,
        snapshot: PlaybackSnapshot,
        bgm_deck: &BgmDeckConfig,
    ) -> PlaybackUpdate {
        let update = self.deck_playback.apply_snapshot(snapshot);
        if let Some(id) = &update.bgm_now_playing
            && bgm_deck.has_track(id)
        {
            self.bgm_selected_track_id = Some(id.clone());
        }
        update
    }

    /// Handles the answer of a daemon that does not report the playback state. Returns whether
    /// the shown contents changed.
    pub fn show_playback_unsupported(&mut self) -> bool {
        self.deck_playback.apply_unsupported()
    }

    /// Shows the playback state as unknown. Returns whether the shown contents changed.
    pub fn forget_playback(&mut self) -> bool {
        self.deck_playback.clear()
    }

    /// Shows the playback state as unknown and reads it on the next tick, for a new connection.
    pub fn restart_playback_polling(&mut self) {
        self.forget_playback();
        self.last_playback_poll_ms = None;
    }

    // --- SE pads ---

    #[must_use]
    pub fn se_search_text(&self) -> &str {
        &self.se_search_query
    }

    #[must_use]
    pub const fn is_se_search_focused(&self) -> bool {
        self.se_search_focused
    }

    /// Page of the SE pads, counted from 0. It may be past the last page.
    #[must_use]
    pub const fn se_page_index(&self) -> usize {
        self.se_page_index
    }

    pub const fn toggle_se_search(&mut self) {
        self.se_search_focused = !self.se_search_focused;
    }

    /// Ends the text input. The text keeps filtering.
    pub const fn end_se_search(&mut self) {
        self.se_search_focused = false;
    }

    pub fn type_se_search_text(&mut self, text: &str) {
        self.se_search_query.push_str(text);
        self.show_first_se_page();
    }

    pub fn delete_last_se_search_char(&mut self) {
        self.se_search_query.pop();
        self.show_first_se_page();
    }

    pub fn clear_se_search_text(&mut self) {
        self.se_search_query.clear();
        self.show_first_se_page();
    }

    pub const fn show_first_se_page(&mut self) {
        self.se_page_index = 0;
    }

    pub const fn show_previous_se_page(&mut self) {
        self.se_page_index = self.se_page_index.saturating_sub(1);
    }

    /// Goes to the next one of `total_pages`, unless the last one is shown.
    pub const fn show_next_se_page(&mut self, total_pages: usize) {
        if self.se_page_index + 1 < total_pages {
            self.se_page_index += 1;
        }
    }

    /// Goes back to the last one of `total_pages` when pads were removed (ADR 0208).
    pub fn limit_se_page(&mut self, total_pages: usize) {
        self.se_page_index = self.se_page_index.min(total_pages.saturating_sub(1));
    }

    /// SE queue status from the last poll, for rendering (ADR 0181).
    #[must_use]
    pub fn cached_se_queue_statuses(&self) -> &[SeQueueStatusEntry] {
        &self.cached_se_queue_statuses
    }

    #[doc(hidden)]
    pub const fn cached_se_queue_statuses_mut_for_test(&mut self) -> &mut Vec<SeQueueStatusEntry> {
        &mut self.cached_se_queue_statuses
    }

    /// Returns whether the shown contents changed.
    pub fn show_se_queue_statuses(&mut self, next: Vec<SeQueueStatusEntry>) -> bool {
        if next == self.cached_se_queue_statuses {
            return false;
        }
        self.cached_se_queue_statuses = next;
        true
    }

    /// Returns whether to poll the SE queue status now, and starts the next interval if so.
    pub fn begin_se_queue_poll(&mut self, now_ms: u64) -> bool {
        let due = is_poll_due(
            self.last_se_queue_poll_ms,
            now_ms,
            SE_QUEUE_POLL_INTERVAL_MS,
        );
        if due {
            self.last_se_queue_poll_ms = Some(now_ms);
        }
        due
    }

    #[doc(hidden)]
    pub const fn reset_se_queue_poll_for_test(&mut self) {
        self.last_se_queue_poll_ms = None;
    }
}

/// Assets being added to a deck (root ADR 0251).
#[cfg(not(target_family = "wasm"))]
impl DeckState {
    /// Returns `true` while an addition is being checked or queued.
    #[must_use]
    pub fn is_adding(&self) -> bool {
        self.running_deck_add.is_some() || !self.queued_deck_adds.is_empty()
    }

    /// Returns whether the same file is already being added to the same target.
    #[must_use]
    pub fn is_add_pending(&self, candidate: &PendingDeckAdd) -> bool {
        let candidate_path = canonicalize_asset_path(&candidate.asset.path);
        self.running_deck_add
            .iter()
            .map(|running| &running.request)
            .chain(&self.queued_deck_adds)
            .any(|existing| {
                existing.target == candidate.target
                    && canonicalize_asset_path(&existing.asset.path) == candidate_path
            })
    }

    /// Covers the additions up to the last queued one with `op_id`.
    pub const fn begin_add_operation(&mut self, op_id: OperationId) {
        self.deck_add_op_id = Some(op_id);
    }

    /// Checks the file of `request` on a thread, after the additions before it.
    pub fn add(&mut self, request: PendingDeckAdd) {
        if self.running_deck_add.is_none() {
            self.start_check(request);
        } else {
            self.queued_deck_adds.push_back(request);
        }
    }

    fn start_check(&mut self, request: PendingDeckAdd) {
        let (tx, result_rx) = std::sync::mpsc::channel();
        let check = Arc::clone(&self.check_audio_file);
        let path = PathBuf::from(&request.asset.path);
        std::thread::spawn(move || {
            let _ = tx.send(check(&path));
        });
        self.running_deck_add = Some(RunningDeckAdd { request, result_rx });
    }

    /// Takes the addition whose check has ended. Call [`Self::start_next_add`] after handling it.
    pub fn poll_add(&mut self) -> Option<DeckAddOutcome> {
        let result = match self.running_deck_add.as_ref()?.result_rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => {
                Err("background audio file check ended unexpectedly".to_string())
            }
            Err(TryRecvError::Empty) => return None,
        };
        let request = self.running_deck_add.take()?.request;
        Some(DeckAddOutcome { request, result })
    }

    /// Starts the next queued addition. Without one, returns the loading operation to finish.
    pub fn start_next_add(&mut self) -> Option<OperationId> {
        if let Some(next) = self.queued_deck_adds.pop_front() {
            self.start_check(next);
            return None;
        }
        self.deck_add_op_id.take()
    }

    /// Replaces the check of the files being added.
    #[doc(hidden)]
    pub fn set_audio_file_check_for_test(
        &mut self,
        check: impl Fn(&Path) -> Result<(), String> + Send + Sync + 'static,
    ) {
        self.check_audio_file = Arc::new(check);
    }
}

#[cfg(not(target_family = "wasm"))]
fn canonicalize_asset_path(path: &str) -> PathBuf {
    let raw = Path::new(path);
    std::fs::canonicalize(raw).unwrap_or_else(|_| raw.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use voxid::config::AudioAssetCategory;
    use voxid::engine::BgmPlaybackPhase;
    use voxid::ui_state::LoadingTracker;

    fn track(id: &str) -> AudioTrackConfig {
        AudioTrackConfig {
            playback_mode: Default::default(),
            id: id.to_string(),
            name: id.to_string(),
            path: format!("{id}.wav"),
        }
    }

    fn bgm_deck(ids: &[&str]) -> BgmDeckConfig {
        BgmDeckConfig {
            tracks: ids.iter().map(|id| track(id)).collect(),
            ..BgmDeckConfig::default()
        }
    }

    fn request(name: &str, target: DeckAddTarget) -> PendingDeckAdd {
        PendingDeckAdd {
            asset: AudioAssetEntry {
                id: name.to_string(),
                name: name.to_string(),
                path: format!("/absent/{name}.wav"),
                category: AudioAssetCategory::Sfx,
                is_manual: true,
            },
            target,
        }
    }

    fn se_pad(queue: &str) -> DeckAddTarget {
        DeckAddTarget::SePad {
            preferred_queue_id: Some(queue.to_string()),
        }
    }

    fn wait_for_add(deck: &mut DeckState) -> DeckAddOutcome {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(outcome) = deck.poll_add() {
                return outcome;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn removed_track_loses_selection_and_playback() {
        let mut deck = DeckState::new(&bgm_deck(&["a", "b"]));
        assert_eq!(deck.selected_bgm_track(), Some("a"));
        deck.select_bgm_track("b");
        deck.request_bgm_play(Some("b".to_string()));
        deck.request_foley("rain", true);

        deck.follow_config(&bgm_deck(&["a", "b"]), true, &[track("rain")], true);
        assert_eq!(deck.selected_bgm_track(), Some("b"));
        assert!(deck.playback().is_bgm_playing() && deck.playback().is_foley_playing("rain"));

        deck.follow_config(&bgm_deck(&["a"]), true, &[track("rain")], false);
        assert_eq!(deck.selected_bgm_track(), Some("a"));
        assert!(!deck.playback().is_bgm_playing() && !deck.playback().is_foley_playing("rain"));
    }

    #[test]
    fn stopping_fades_out_only_with_the_fade_transition() {
        let mut deck = DeckState::new(&bgm_deck(&["a"]));
        deck.request_bgm_play(Some("a".to_string()));
        deck.request_bgm_stop(BgmTransitionMode::Fade);
        assert_eq!(
            deck.playback().bgm_phase(),
            Some(BgmPlaybackPhase::FadingOut)
        );
        deck.request_bgm_stop(BgmTransitionMode::Instant);
        assert_eq!(deck.playback().bgm_phase(), Some(BgmPlaybackPhase::Stopped));
    }

    #[test]
    fn playback_requests_are_polled_without_waiting() {
        let mut deck = DeckState::new(&bgm_deck(&["a", "b"]));
        assert!(deck.is_playback_poll_due(0));
        deck.note_playback_poll(0);
        assert!(!deck.is_playback_poll_due(PLAYBACK_POLL_INTERVAL_MS - 1));
        assert!(deck.is_playback_poll_due(PLAYBACK_POLL_INTERVAL_MS));
        deck.request_foley("rain", true);
        assert!(deck.is_playback_poll_due(1));
        deck.note_playback_poll(1);
        deck.restart_playback_polling();
        assert!(deck.is_playback_poll_due(1));

        let playing = |id: &str| PlaybackSnapshot {
            settled: true,
            bgm_phase: BgmPlaybackPhase::Playing,
            bgm_track_id: Some(id.to_string()),
            foley_playing: Vec::new(),
        };
        assert!(
            deck.show_playback(playing("b"), &bgm_deck(&["a", "b"]))
                .changed
        );
        assert_eq!(deck.selected_bgm_track(), Some("b"));
        deck.show_playback(playing("unknown"), &bgm_deck(&["a", "b"]));
        assert_eq!(deck.selected_bgm_track(), Some("b"));
    }

    #[test]
    fn se_search_starts_at_the_first_page() {
        let mut deck = DeckState::new(&BgmDeckConfig::default());
        for _ in 0..5 {
            deck.show_next_se_page(3);
        }
        assert_eq!(deck.se_page_index(), 2);
        deck.limit_se_page(2);
        assert_eq!(deck.se_page_index(), 1);
        deck.type_se_search_text("ab");
        assert_eq!(deck.se_page_index(), 0);
        deck.show_next_se_page(3);
        deck.delete_last_se_search_char();
        assert_eq!((deck.se_search_text(), deck.se_page_index()), ("a", 0));
        deck.toggle_se_search();
        deck.show_next_se_page(3);
        deck.clear_se_search_text();
        assert_eq!((deck.se_search_text(), deck.se_page_index()), ("", 0));
        assert!(deck.is_se_search_focused());
        deck.end_se_search();
        assert!(!deck.is_se_search_focused());
    }

    #[test]
    fn additions_run_one_after_another() {
        let op = LoadingTracker::default().start("add", 0, false);
        let mut deck = DeckState::new(&BgmDeckConfig::default());
        deck.begin_add_operation(op);
        deck.add(request("a", se_pad("q-1")));
        deck.add(request("b", DeckAddTarget::Bgm));
        assert!(deck.is_add_pending(&request("a", se_pad("q-1"))));
        assert!(deck.is_add_pending(&request("b", DeckAddTarget::Bgm)));
        for other in [se_pad("q-2"), DeckAddTarget::Bgm, DeckAddTarget::Foley] {
            assert!(!deck.is_add_pending(&request("a", other)));
        }

        let first = wait_for_add(&mut deck);
        assert_eq!(first.request.asset.name, "a");
        assert!(first.result.is_err(), "the file does not exist");
        assert_eq!(deck.start_next_add(), None);
        assert_eq!(wait_for_add(&mut deck).request.asset.name, "b");
        assert_eq!(deck.start_next_add(), Some(op));
        assert!(!deck.is_adding());
    }
}
