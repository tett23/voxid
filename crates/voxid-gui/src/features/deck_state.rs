//! State of the bottom decks: the BGM selection and transition, what the decks show as playing,
//! the view of the SE pads, and the SE pads being added (root ADR 0240).

use std::collections::VecDeque;
#[cfg(not(target_family = "wasm"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_family = "wasm"))]
use std::sync::mpsc::{Receiver, TryRecvError};

use voxid::asset_catalog::AudioAssetEntry;
use voxid::config::{AudioTrackConfig, BgmDeckConfig, BgmTransitionMode};
use voxid::engine::{PlaybackSnapshot, SeQueueStatusEntry};
use voxid::ui_state::OperationId;

use crate::features::deck_playback::{DeckPlaybackView, PlaybackUpdate};

/// Minimum interval between SE queue status polls (ADR 0181).
pub const SE_QUEUE_POLL_INTERVAL_MS: u64 = 250;

/// Minimum interval between playback state polls (root ADR 0238).
pub const PLAYBACK_POLL_INTERVAL_MS: u64 = 250;

/// Asset to add as an SE pad.
#[derive(Debug, Clone)]
pub struct PendingSeAddRequest {
    pub asset: AudioAssetEntry,
    pub preferred_queue_id: Option<String>,
}

/// Request whose audio file was decoded, or could not be.
pub struct SeAddDecodeOutcome {
    pub request: PendingSeAddRequest,
    pub result: Result<voxid::file_source::DecodedAudioClip, String>,
}

/// The thread that decoded an SE pad ended without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeDecoderLost;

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
    bgm_transition_mode: BgmTransitionMode,
    bgm_fade_seconds: f32,
    se_search_query: String,
    se_search_focused: bool,
    se_page_index: usize,
    cached_se_queue_statuses: Vec<SeQueueStatusEntry>,
    last_se_queue_poll_ms: Option<u64>,
    se_add_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    se_add_rx: Option<Receiver<SeAddDecodeOutcome>>,
    se_add_in_flight: Option<PendingSeAddRequest>,
    se_add_queue: VecDeque<PendingSeAddRequest>,
}

impl DeckState {
    /// Starts with the settings of `deck` and an unknown playback state.
    #[must_use]
    pub fn new(deck: &BgmDeckConfig) -> Self {
        Self {
            deck_playback: DeckPlaybackView::default(),
            last_playback_poll_ms: None,
            bgm_selected_track_id: initial_bgm_selection(deck),
            bgm_transition_mode: deck.transition_mode,
            bgm_fade_seconds: deck.fade_seconds,
            se_search_query: String::new(),
            se_search_focused: false,
            se_page_index: 0,
            cached_se_queue_statuses: Vec::new(),
            last_se_queue_poll_ms: None,
            se_add_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            se_add_rx: None,
            se_add_in_flight: None,
            se_add_queue: VecDeque::new(),
        }
    }

    /// Takes the selection and the transition of the BGM deck from `deck` again, for a new
    /// engine. The view of the SE pads stays.
    pub fn load_bgm_settings(&mut self, deck: &BgmDeckConfig) {
        self.bgm_selected_track_id = initial_bgm_selection(deck);
        self.bgm_transition_mode = deck.transition_mode;
        self.bgm_fade_seconds = deck.fade_seconds;
    }

    // --- BGM deck and foley loops ---

    #[must_use]
    pub fn selected_bgm_track(&self) -> Option<&str> {
        self.bgm_selected_track_id.as_deref()
    }

    pub fn select_bgm_track(&mut self, track_id: impl Into<String>) {
        self.bgm_selected_track_id = Some(track_id.into());
    }

    #[must_use]
    pub const fn bgm_transition_mode(&self) -> BgmTransitionMode {
        self.bgm_transition_mode
    }

    pub const fn choose_bgm_transition(&mut self, mode: BgmTransitionMode) {
        self.bgm_transition_mode = mode;
    }

    #[must_use]
    pub const fn bgm_fade_seconds(&self) -> f32 {
        self.bgm_fade_seconds
    }

    /// Changes the fade duration and returns it clamped to the allowed range (ADR 0041).
    pub fn change_bgm_fade(&mut self, seconds: f32) -> f32 {
        self.bgm_fade_seconds = BgmDeckConfig::clamp_fade_seconds(seconds);
        self.bgm_fade_seconds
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

    /// Shows the BGM that the engine was asked to stop with the chosen transition, and reads the
    /// state on the next tick.
    pub fn request_bgm_stop(&mut self) {
        self.deck_playback
            .request_bgm_stop(self.bgm_transition_mode == BgmTransitionMode::Fade);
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

    // --- SE pads being added (ADR 0210) ---

    /// Returns `true` while an SE pad addition is decoding or queued.
    #[must_use]
    pub fn is_adding_se(&self) -> bool {
        self.se_add_in_flight.is_some() || !self.se_add_queue.is_empty()
    }

    /// Returns whether one loading operation already covers the additions.
    #[must_use]
    pub const fn has_se_add_operation(&self) -> bool {
        self.se_add_op_id.is_some()
    }

    /// Covers the additions up to the last queued one with `op_id`.
    pub const fn begin_se_add_operation(&mut self, op_id: OperationId) {
        self.se_add_op_id = Some(op_id);
    }

    /// Returns whether the same file is already being added to the same queue.
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn is_se_add_pending(&self, candidate: &PendingSeAddRequest) -> bool {
        let candidate_path = canonicalize_se_add_path(&candidate.asset.path);
        let matches_req = |existing: &PendingSeAddRequest| {
            existing.preferred_queue_id == candidate.preferred_queue_id
                && canonicalize_se_add_path(&existing.asset.path) == candidate_path
        };
        self.se_add_in_flight.as_ref().is_some_and(matches_req)
            || self.se_add_queue.iter().any(matches_req)
    }

    /// Decodes the file of `request` on a thread, after the additions before it.
    #[cfg(not(target_family = "wasm"))]
    pub fn add_se(&mut self, request: PendingSeAddRequest) {
        if self.se_add_in_flight.is_none() {
            self.spawn_se_add_worker(request);
        } else {
            self.se_add_queue.push_back(request);
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_se_add_worker(&mut self, request: PendingSeAddRequest) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.se_add_rx = Some(rx);
        self.se_add_in_flight = Some(request.clone());
        std::thread::spawn(move || {
            use voxid::file_source::AudioFileDecoder as _;
            let result = voxid::file_source::SymphoniaAudioDecoder
                .decode_stereo_48khz(Path::new(&request.asset.path))
                .map_err(|e| e.to_string());
            let _ = tx.send(SeAddDecodeOutcome { request, result });
        });
    }

    /// Takes the answer of the decoder when there is one. Call [`Self::start_next_se_add`] after
    /// handling it.
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_se_add(&mut self) -> Option<Result<SeAddDecodeOutcome, SeDecoderLost>> {
        let answer = match self.se_add_rx.as_ref()?.try_recv() {
            Ok(outcome) => Ok(outcome),
            Err(TryRecvError::Disconnected) => Err(SeDecoderLost),
            Err(TryRecvError::Empty) => return None,
        };
        self.se_add_rx = None;
        self.se_add_in_flight = None;
        Some(answer)
    }

    /// Starts the next queued addition. Without one, returns the loading operation to finish.
    #[cfg(not(target_family = "wasm"))]
    pub fn start_next_se_add(&mut self) -> Option<OperationId> {
        if let Some(next) = self.se_add_queue.pop_front() {
            self.spawn_se_add_worker(next);
            return None;
        }
        self.se_add_op_id.take()
    }

    /// Makes the running decoder look like it ended without an answer.
    #[doc(hidden)]
    #[cfg(not(target_family = "wasm"))]
    pub fn lose_se_decoder_for_test(&mut self) {
        self.se_add_rx = Some(std::sync::mpsc::channel().1);
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn se_add_in_flight_for_test(&self) -> Option<&PendingSeAddRequest> {
        self.se_add_in_flight.as_ref()
    }
}

#[cfg(not(target_family = "wasm"))]
fn canonicalize_se_add_path(path: &str) -> PathBuf {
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

    fn request(name: &str, queue: &str) -> PendingSeAddRequest {
        PendingSeAddRequest {
            asset: AudioAssetEntry {
                id: name.to_string(),
                name: name.to_string(),
                path: format!("/absent/{name}.wav"),
                category: AudioAssetCategory::Sfx,
                is_manual: true,
            },
            preferred_queue_id: Some(queue.to_string()),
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
        deck.request_bgm_stop();
        assert_eq!(
            deck.playback().bgm_phase(),
            Some(BgmPlaybackPhase::FadingOut)
        );
        deck.choose_bgm_transition(BgmTransitionMode::Instant);
        deck.request_bgm_stop();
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
    fn se_additions_run_one_after_another() {
        let op = LoadingTracker::default().start("add", 0, false);
        let mut deck = DeckState::new(&BgmDeckConfig::default());
        deck.begin_se_add_operation(op);
        deck.add_se(request("a", "q-1"));
        deck.add_se(request("b", "q-1"));
        assert!(deck.is_se_add_pending(&request("a", "q-1")));
        assert!(deck.is_se_add_pending(&request("b", "q-1")));
        assert!(!deck.is_se_add_pending(&request("a", "q-2")));

        let deadline = Instant::now() + Duration::from_secs(10);
        let next = |deck: &mut DeckState| loop {
            if let Some(answer) = deck.poll_se_add() {
                let outcome = answer.unwrap();
                assert!(outcome.result.is_err(), "the file does not exist");
                return outcome.request.asset.name;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(next(&mut deck), "a");
        assert_eq!(deck.start_next_se_add(), None);
        assert_eq!(next(&mut deck), "b");
        assert_eq!(deck.start_next_se_add(), Some(op));
        assert!(!deck.is_adding_se() && !deck.has_se_add_operation());
    }

    #[test]
    fn lost_se_decoder_is_reported() {
        let mut deck = DeckState::new(&BgmDeckConfig::default());
        deck.add_se(request("a", "q-1"));
        deck.lose_se_decoder_for_test();
        assert!(matches!(deck.poll_se_add(), Some(Err(SeDecoderLost))));
        assert!(!deck.is_adding_se());
        assert!(deck.poll_se_add().is_none());
    }
}
