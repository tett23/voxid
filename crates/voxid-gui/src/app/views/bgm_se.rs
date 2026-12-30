//! `views/bgm_se` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;
#[cfg(not(target_family = "wasm"))]
use crate::bridge::player_desk::PlayerState;
use voxid::config::FoleyPlaybackMode;
use voxid::engine::{BgmPlaybackPhase, IpcResponse};
#[cfg(not(target_family = "wasm"))]
use voxid::player::request::PlayerLink;

pub use crate::features::deck_state::{PLAYBACK_POLL_INTERVAL_MS, SE_QUEUE_POLL_INTERVAL_MS};

/// Shown on the decks when the daemon does not report the playback state (root ADR 0238).
pub const PLAYBACK_UNAVAILABLE_NOTICE: &str =
    "Playback state is unavailable. The audio player does not answer.";

/// Threshold of SE buttons above which the SE pad switches to compact list / paged mode (ADR 0041).
pub const SE_COMPACT_LIST_THRESHOLD: usize = 32;

/// Maximum number of SE buttons rendered per page in compact/paged mode (ADR 0041).
pub const SE_PAGE_SIZE: usize = 24;

// Fixed headers and controls need room for at least one row below them.
const DECK_FIXED_HEADER_HEIGHT_PX: f32 = 112.0;
const DECK_FIXED_CONTROLS_HEIGHT_PX: f32 = 190.0;
const DECK_STACKED_CARD_HEIGHT_PX: f32 = 230.0;

/// Pure layout plan for the bottom SE deck header (ADR 0056).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeHeaderLayoutPlan {
    pub left_region_wraps: bool,
    pub right_region_flex_shrink_zero: bool,
    pub se_search_box_min_width_px: f32,
    pub se_search_box_flex_shrink_zero: bool,
    pub splits_into_two_rows: bool,
    pub search_box_rendered_width_px: f32,
}

/// Minimum viewport width (px) required to render `bottom-bgm-se-deck` in 2 columns (ADR 0086).
pub const DECK_TWO_COLUMN_MIN_WIDTH_PX: f32 = 920.0;

pub const DECK_OUTER_PADDING_X_PX: f32 = 12.0;

pub const DECK_OUTER_PADDING_Y_PX: f32 = 8.0;

pub const DECK_COLUMN_GAP_PX: f32 = 12.0;

pub const DECK_LEFT_COLUMN_WEIGHT: f32 = 1.05;

pub const DECK_RIGHT_COLUMN_WEIGHT: f32 = 1.65;

/// Minimum viewport width (px) required to render `bottom-bgm-se-deck` in 3 columns (ADR 0213).
pub const DECK_THREE_COLUMN_MIN_WIDTH_PX: f32 = 1120.0;

pub const DECK_THREE_COL_BGM_WEIGHT: f32 = 1.00;
pub const DECK_THREE_COL_FOLEY_WEIGHT: f32 = 1.00;
pub const DECK_THREE_COL_SE_WEIGHT: f32 = 1.70;

/// Responsive column mode for the 3-card bottom deck (ADR 0213).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomDeckCardsMode {
    ThreeColumns,
    TwoColumnsStackedLeft,
    SingleColumn,
}

/// Pure layout plan for the 3-card bottom deck (`bgm-deck-card`, `foley-loops-card`, `se-queues-card`) (ADR 0213).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BottomDeckCardsLayoutPlan {
    pub mode: BottomDeckCardsMode,
    pub bgm_card_width_px: f32,
    pub foley_card_width_px: f32,
    pub se_card_width_px: f32,
    pub scrolls_outer_cards: bool,
}

/// Pure layout plan for the two-column / single-column bottom BGM & SE deck (ADR 0086).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BottomDeckLayoutPlan {
    pub two_columns: bool,
    pub left_card_width_px: f32,
    pub right_card_width_px: f32,
    pub scrolls_outer_cards: bool,
}

/// Pure presentation model for the Stream Deck Bridge status badge in `se-queues-header` (ADR 0086).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDeckBridgePresentation {
    pub is_active: bool,
    pub badge_label: String,
    pub endpoint_label: Option<String>,
}

/// Which decks are sounding, shown in the center toolbar while the deck is closed (root ADR 0232).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeckPlayingSummary {
    pub bgm: bool,
    pub foley: bool,
    pub se: bool,
}

impl DeckPlayingSummary {
    /// `Playing: BGM, SE` with only the sounding decks, or `None` when all are silent.
    #[must_use]
    pub fn label(self) -> Option<String> {
        let names: Vec<&str> = [(self.bgm, "BGM"), (self.foley, "Foley"), (self.se, "SE")]
            .into_iter()
            .filter_map(|(playing, name)| playing.then_some(name))
            .collect();
        (!names.is_empty()).then(|| format!("Playing: {}", names.join(", ")))
    }

    /// Whether any SE queue has an active or waiting sound.
    #[must_use]
    pub fn se_is_sounding(queues: &[voxid::engine::SeQueueStatusEntry]) -> bool {
        queues.iter().any(|q| q.active > 0 || q.queued > 0)
    }
}

/// Computes the two-column vs. single-column layout plan for `bottom-bgm-se-deck` (ADR 0086).
#[must_use]
pub fn plan_bottom_deck_layout(available_width_px: f32) -> BottomDeckLayoutPlan {
    if available_width_px.is_finite() && available_width_px >= DECK_TWO_COLUMN_MIN_WIDTH_PX {
        let content_w =
            (available_width_px - 2.0 * DECK_OUTER_PADDING_X_PX - DECK_COLUMN_GAP_PX).max(0.0);
        let total_weight = DECK_LEFT_COLUMN_WEIGHT + DECK_RIGHT_COLUMN_WEIGHT;
        let left_card_width_px = content_w * (DECK_LEFT_COLUMN_WEIGHT / total_weight);
        let right_card_width_px = content_w * (DECK_RIGHT_COLUMN_WEIGHT / total_weight);
        BottomDeckLayoutPlan {
            two_columns: true,
            left_card_width_px,
            right_card_width_px,
            scrolls_outer_cards: false,
        }
    } else {
        BottomDeckLayoutPlan {
            two_columns: false,
            left_card_width_px: 0.0,
            right_card_width_px: 0.0,
            scrolls_outer_cards: true,
        }
    }
}

/// Computes the responsive 3-card layout plan for `bottom-bgm-se-deck` (ADR 0213).
#[must_use]
pub fn plan_bottom_deck_cards_layout(available_width_px: f32) -> BottomDeckCardsLayoutPlan {
    if !available_width_px.is_finite() {
        return BottomDeckCardsLayoutPlan {
            mode: BottomDeckCardsMode::SingleColumn,
            bgm_card_width_px: 0.0,
            foley_card_width_px: 0.0,
            se_card_width_px: 0.0,
            scrolls_outer_cards: true,
        };
    }
    if available_width_px >= DECK_THREE_COLUMN_MIN_WIDTH_PX {
        let content_w =
            (available_width_px - 2.0 * DECK_OUTER_PADDING_X_PX - 2.0 * DECK_COLUMN_GAP_PX)
                .max(0.0);
        let total_weight =
            DECK_THREE_COL_BGM_WEIGHT + DECK_THREE_COL_FOLEY_WEIGHT + DECK_THREE_COL_SE_WEIGHT;
        BottomDeckCardsLayoutPlan {
            mode: BottomDeckCardsMode::ThreeColumns,
            bgm_card_width_px: content_w * (DECK_THREE_COL_BGM_WEIGHT / total_weight),
            foley_card_width_px: content_w * (DECK_THREE_COL_FOLEY_WEIGHT / total_weight),
            se_card_width_px: content_w * (DECK_THREE_COL_SE_WEIGHT / total_weight),
            scrolls_outer_cards: false,
        }
    } else if available_width_px >= DECK_TWO_COLUMN_MIN_WIDTH_PX {
        let content_w =
            (available_width_px - 2.0 * DECK_OUTER_PADDING_X_PX - DECK_COLUMN_GAP_PX).max(0.0);
        let total_weight = DECK_LEFT_COLUMN_WEIGHT + DECK_RIGHT_COLUMN_WEIGHT;
        let left_w = content_w * (DECK_LEFT_COLUMN_WEIGHT / total_weight);
        let right_w = content_w * (DECK_RIGHT_COLUMN_WEIGHT / total_weight);
        BottomDeckCardsLayoutPlan {
            mode: BottomDeckCardsMode::TwoColumnsStackedLeft,
            bgm_card_width_px: left_w,
            foley_card_width_px: left_w,
            se_card_width_px: right_w,
            scrolls_outer_cards: false,
        }
    } else {
        BottomDeckCardsLayoutPlan {
            mode: BottomDeckCardsMode::SingleColumn,
            bgm_card_width_px: 0.0,
            foley_card_width_px: 0.0,
            se_card_width_px: 0.0,
            scrolls_outer_cards: true,
        }
    }
}

/// Builds the display model for the Stream Deck Bridge status badge in `se-queues-header` (ADR 0086).
#[must_use]
pub fn stream_deck_bridge_presentation(
    enabled: bool,
    port: u16,
    bound_addr: Option<std::net::SocketAddr>,
) -> StreamDeckBridgePresentation {
    if let Some(addr) = bound_addr {
        StreamDeckBridgePresentation {
            is_active: true,
            badge_label: "Stream Deck Bridge: ON".to_string(),
            endpoint_label: Some(addr.to_string()),
        }
    } else if enabled {
        StreamDeckBridgePresentation {
            is_active: false,
            badge_label: "Stream Deck Bridge: Inactive".to_string(),
            endpoint_label: Some(format!("127.0.0.1:{port}")),
        }
    } else {
        StreamDeckBridgePresentation {
            is_active: false,
            badge_label: "Stream Deck Bridge: OFF".to_string(),
            endpoint_label: None,
        }
    }
}

/// Computes the SE header layout plan for a given viewport width, queue count, and compact mode (ADR 0056, ADR 0086, ADR 0213).
pub fn plan_se_header_layout(
    viewport_width_px: f32,
    queue_count: usize,
    compact_mode: bool,
) -> SeHeaderLayoutPlan {
    let deck_plan = plan_bottom_deck_cards_layout(viewport_width_px);
    let available_toolbar_width_px = match deck_plan.mode {
        BottomDeckCardsMode::ThreeColumns | BottomDeckCardsMode::TwoColumnsStackedLeft => {
            (deck_plan.se_card_width_px - 20.0).max(0.0)
        }
        BottomDeckCardsMode::SingleColumn => {
            (viewport_width_px - 2.0 * DECK_OUTER_PADDING_X_PX - 20.0).max(0.0)
        }
    };
    let left_estimated_px = 180.0 + (queue_count as f32) * 145.0;
    let right_estimated_px = if compact_mode {
        SE_SEARCH_BOX_MIN_WIDTH_PX + 190.0
    } else {
        SE_SEARCH_BOX_MIN_WIDTH_PX
    };
    let splits_into_two_rows = viewport_width_px < 800.0
        || (left_estimated_px + right_estimated_px > available_toolbar_width_px);
    SeHeaderLayoutPlan {
        left_region_wraps: true,
        right_region_flex_shrink_zero: true,
        se_search_box_min_width_px: SE_SEARCH_BOX_MIN_WIDTH_PX,
        se_search_box_flex_shrink_zero: true,
        splits_into_two_rows,
        search_box_rendered_width_px: SE_SEARCH_BOX_MIN_WIDTH_PX,
    }
}

/// Content state of the bottom SE deck pad area (ADR 0076).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeDeckContentState {
    NoQueues,
    NoSeButtons,
    NoFilterMatches,
    ButtonsVisible,
}

impl VoxidApp {
    /// Returns `true` when an enabled `BgmDeck` input is configured (ADR 0058, ADR 0223).
    #[must_use]
    pub fn is_bgm_deck_enabled(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().has_enabled_bgm_deck_input())
    }

    /// Returns the reason the BGM deck is disabled, or `None` when enabled (ADR 0058).
    #[must_use]
    pub fn bgm_deck_disabled_reason(&self) -> Option<&'static str> {
        (!self.is_bgm_deck_enabled()).then_some("Add a BGM Deck input to enable BGM Deck")
    }

    /// Returns `true` when an enabled `FoleyLoops` input is configured (ADR 0223).
    #[must_use]
    pub fn is_foley_deck_enabled(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().has_enabled_foley_loops_input())
    }

    /// Returns the reason foley loops cannot play, or `None` when they can (ADR 0223).
    #[must_use]
    pub fn foley_deck_disabled_reason(&self) -> Option<&'static str> {
        (!self.is_foley_deck_enabled()).then_some("Add a Foley Loops input to enable Foley Loops")
    }

    /// Returns `true` when at least one enabled `SeQueue` input is configured (ADR 0058).
    #[must_use]
    pub fn is_se_deck_enabled(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().has_enabled_se_queue_input())
    }

    /// Returns `true` when `queue_id` has a matching enabled `SeQueue` input (ADR 0058).
    #[must_use]
    pub fn is_se_queue_enabled(&self, queue_id: &str) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().is_se_queue_input_enabled(queue_id))
    }

    /// Returns the reason the SE pads are disabled, or `None` when enabled (ADR 0058).
    #[must_use]
    pub fn se_deck_disabled_reason(&self) -> Option<&'static str> {
        (!self.is_se_deck_enabled()).then_some("Add an SE Queue input to enable SE Pads")
    }

    /// Returns the BGM deck tracks as `(id, display_name)` pairs (ADR 0041, ADR 0223).
    #[must_use]
    pub fn bgm_tracks(&self) -> Vec<(String, String)> {
        self.deck_tracks(TrackDeck::Bgm)
    }

    /// Returns the foley loop tracks as `(id, display_name)` pairs (ADR 0213, ADR 0223).
    #[must_use]
    pub fn foley_loop_tracks(&self) -> Vec<(String, String)> {
        self.deck_tracks(TrackDeck::Foley)
    }

    fn deck_tracks(&self, deck: TrackDeck) -> Vec<(String, String)> {
        self.bridge.as_ref().map_or_else(Vec::new, |b| {
            deck.tracks(b.config())
                .iter()
                .map(|t| (t.id.clone(), t.name.clone()))
                .collect()
        })
    }

    /// Starts or resumes the bottom BGM deck playback (ADR 0041, ADR 0058).
    pub fn bgm_play(&mut self) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        let track_id = self.deck.selected_bgm_track().map(str::to_string);
        let mode = self.desired_config.bgm_deck.transition_mode;
        let fade = self.desired_config.bgm_deck.fade_seconds;
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_play(track_id.as_deref(), Some(mode), Some(fade)))
        {
            match res {
                Ok(()) => {
                    self.deck.request_bgm_play(track_id);
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Stops the bottom BGM deck using the active transition mode and fade duration (ADR 0041, ADR 0058).
    pub fn bgm_stop(&mut self) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        let mode = self.desired_config.bgm_deck.transition_mode;
        let fade = self.desired_config.bgm_deck.fade_seconds;
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_stop(Some(mode), Some(fade)))
        {
            match res {
                Ok(()) => {
                    self.deck.request_bgm_stop(mode);
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Button that clears an SE queue.
    pub(super) fn se_clear_button(
        &self,
        id: impl Into<gpui::SharedString>,
        queue_id: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let queue_id = queue_id.to_string();
        small_toggle(id, "Clear", false).on_click(cx.listener(move |this, _, _, cx| {
            this.clear_se_queue(&queue_id);
            cx.notify();
        }))
    }

    /// Switches the active BGM track on the bottom BGM deck (ADR 0041, ADR 0058).
    pub fn bgm_switch_track(&mut self, track_id: &str) {
        if !self.is_bgm_deck_enabled() || !self.desired_config.bgm_deck.has_track(track_id) {
            return;
        }
        self.deck.select_bgm_track(track_id);
        let mode = self.desired_config.bgm_deck.transition_mode;
        let fade = self.desired_config.bgm_deck.fade_seconds;
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_switch(track_id, Some(mode), Some(fade)))
        {
            match res {
                Ok(()) => {
                    self.deck.request_bgm_play(Some(track_id.to_string()));
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Sets the BGM deck transition mode (`Instant` or `Fade`) (ADR 0041, ADR 0058).
    pub fn bgm_set_transition_mode(&mut self, mode: voxid::config::BgmTransitionMode) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_set_transition_mode(mode))
        {
            match res {
                Ok(()) => {
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Sets the BGM deck fade duration in seconds (clamped to `0.1..=10.0`) (ADR 0041, ADR 0058).
    pub fn bgm_set_fade_seconds(&mut self, seconds: f32) {
        if !self.is_bgm_deck_enabled() {
            return;
        }
        if let Some(res) = self
            .bridge
            .as_mut()
            .map(|bridge| bridge.bgm_set_fade(seconds))
        {
            match res {
                Ok(()) => {
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Removes a BGM deck track as one undo step, closing its context menu. Playback stops only
    /// when the removed track was playing (ADR 0215, ADR 0223).
    pub fn remove_bgm_track(&mut self, track_id: &str) -> bool {
        self.edit_deck_track(
            track_id,
            StateAction::RemoveBgmTrack {
                id: track_id.to_string(),
            },
        )
    }

    /// Removes a foley loop track as one undo step (ADR 0223).
    pub fn remove_foley_track(&mut self, track_id: &str) -> bool {
        self.edit_deck_track(
            track_id,
            StateAction::RemoveFoleyTrack {
                id: track_id.to_string(),
            },
        )
    }

    /// Moves a track to the other deck as one undo step, leaving it stopped there (ADR 0223).
    pub fn move_deck_track(&mut self, from: TrackDeck, track_id: &str) -> bool {
        self.edit_deck_track(
            track_id,
            StateAction::MoveTrack {
                from,
                id: track_id.to_string(),
            },
        )
    }

    /// Whether `event` is an unmodified Delete or Backspace meant for the focused track.
    fn is_deck_track_delete_key(&self, event: &gpui::KeyDownEvent) -> bool {
        let mods = event.keystroke.modifiers;
        !self.is_text_input_focused()
            && self.active_overlay_kind() == OverlayKind::None
            && !mods.control
            && !mods.platform
            && !mods.alt
            && !mods.shift
            && !mods.function
            && matches!(event.keystroke.key.as_str(), "delete" | "backspace")
    }

    fn edit_deck_track(&mut self, track_id: &str, action: StateAction) -> bool {
        if !self.dispatch_with_undo(action) {
            return false;
        }
        if matches!(
            self.active_context_menu(),
            Some(ContextMenuState::DeckTrack { track_id: ref open_id, .. }) if open_id == track_id
        ) {
            self.close_all_context_menus();
        }
        true
    }

    /// Removes an SE pad button by `button_id` via `dispatch_with_undo`, closing its context menu
    /// and clamping `se_page_index` to the remaining visible pages (ADR 0208).
    pub fn remove_se_button(&mut self, button_id: &str) -> bool {
        if !self.dispatch_with_undo(StateAction::RemoveSeButton {
            id: button_id.to_string(),
        }) {
            return false;
        }
        if matches!(
            self.active_context_menu(),
            Some(ContextMenuState::SePad { button_id: ref open_id, .. }) if open_id == button_id
        ) {
            self.close_all_context_menus();
        }
        let (_, _, total_pages) = self.visible_se_buttons();
        self.deck.limit_se_page(total_pages);
        true
    }

    /// Triggers an SE pad button by `button_id` and enqueues it on its target FIFO queue (ADR 0041, ADR 0058).
    pub fn trigger_se_button(&mut self, button_id: &str) -> bool {
        let Some(btn) = self.bridge.as_ref().and_then(|b| {
            b.config()
                .se_buttons
                .iter()
                .find(|entry| entry.id == button_id)
                .cloned()
        }) else {
            return false;
        };
        if !self.is_se_queue_enabled(&btn.queue_id) {
            return false;
        }
        if let Some(ref mut bridge) = self.bridge {
            match bridge.se_enqueue(&btn.queue_id, &btn.id) {
                Ok(()) => {
                    self.last_error = None;
                    let _ = self.refresh_se_queue_statuses();
                    return true;
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                    return false;
                }
            }
        }
        false
    }

    /// Clears queued waiting items in the given SE queue (ADR 0041, ADR 0058).
    pub fn clear_se_queue(&mut self, queue_id: &str) {
        if !self.is_se_queue_enabled(queue_id) {
            return;
        }
        if let Some(ref mut bridge) = self.bridge {
            match bridge.se_clear_queue(queue_id) {
                Ok(()) => {
                    self.last_error = None;
                    let _ = self.refresh_se_queue_statuses();
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Follows the queues of the screen, and asks how full they are (ADR 0181). The answer is shown
    /// when it has arrived. Returns `true` when what is shown has changed.
    pub(crate) fn refresh_se_queue_statuses(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        if let Some(bridge) = &mut self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            let answer = bridge.poll_se_queue_status(true);
            let next = answer.unwrap_or_else(|| {
                bridge.with_queues_of_screen(self.deck.cached_se_queue_statuses())
            });
            return self.deck.show_se_queue_statuses(next);
        }
        let next = self.se_queue_statuses();
        self.deck.show_se_queue_statuses(next)
    }

    /// Throttled SE queue status polling for `tick_ui` (ADR 0181).
    pub(crate) fn poll_se_queue_statuses(&mut self, now_ms: u64) -> bool {
        let due = self.deck.begin_se_queue_poll(now_ms);
        #[cfg(test)]
        if due {
            self.se_queue_poll_count_for_test = self.se_queue_poll_count_for_test.saturating_add(1);
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(bridge) = &mut self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            return match bridge.poll_se_queue_status(due) {
                Some(next) => self.deck.show_se_queue_statuses(next),
                None => false,
            };
        }
        due && self.refresh_se_queue_statuses()
    }

    /// Returns the state of the decks (root ADR 0240).
    #[must_use]
    pub const fn deck(&self) -> &DeckState {
        &self.deck
    }

    #[doc(hidden)]
    pub const fn deck_mut_for_test(&mut self) -> &mut DeckState {
        &mut self.deck
    }

    /// Returns the playback state shown by the BGM deck and the foley loops (root ADR 0238).
    #[must_use]
    pub const fn deck_playback(&self) -> &DeckPlaybackView {
        self.deck.playback()
    }

    /// Asks for the playback state at most every [`PLAYBACK_POLL_INTERVAL_MS`] and shows the
    /// answer when it has arrived, returning `true` when the shown contents changed
    /// (root ADR 0238, root ADR 0243).
    pub(crate) fn poll_playback_state(&mut self, now_ms: u64) -> bool {
        let due = self.deck.is_playback_poll_due(now_ms);
        #[cfg(not(target_family = "wasm"))]
        if let Some(bridge) = &mut self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            if *bridge.daemon_lifecycle_state() == crate::tray::DaemonLifecycleState::Restarting {
                return false;
            }
            let answer = bridge.poll_playback_status(due);
            if due {
                self.deck.note_playback_poll(now_ms);
            }
            return answer.is_some_and(|answer| self.show_playback_answer(answer));
        }
        due && self.read_playback_state()
    }

    /// Asks for the playback state now, whenever the last question was (root ADR 0238). The state
    /// stays unknown until the player has answered.
    pub(crate) fn read_playback_state(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        if let Some(bridge) = &mut self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            let answer = bridge.poll_playback_status(true);
            return answer.is_some_and(|answer| self.show_playback_answer(answer));
        }
        self.wait_for_playback_state()
    }

    /// Same as [`Self::read_playback_state`], but waits for the answer.
    pub(crate) fn wait_for_playback_state(&mut self) -> bool {
        let Some(bridge) = self.bridge.as_ref() else {
            return false;
        };
        let answer = bridge.playback_status();
        let now_ms = self.now_ms();
        self.deck.note_playback_poll(now_ms);
        self.show_playback_answer(answer)
    }

    fn show_playback_answer(
        &mut self,
        answer: Result<IpcResponse, voxid::engine::EngineError>,
    ) -> bool {
        let snapshot = match answer {
            Ok(IpcResponse::Playback(snapshot)) => snapshot,
            Ok(_) => return self.deck.show_playback_unsupported(),
            Err(_) => return self.deck.forget_playback(),
        };
        let update = self
            .deck
            .show_playback(snapshot, &self.desired_config.bgm_deck);
        for id in &update.not_started {
            let name = [TrackDeck::Bgm, TrackDeck::Foley]
                .into_iter()
                .flat_map(|deck| deck.tracks(&self.desired_config))
                .find(|track| track.id == *id)
                .map_or(id.as_str(), |track| track.name.as_str());
            self.last_error = Some(format!(
                "Could not start `{name}`. Its audio file may be missing or unreadable."
            ));
        }
        update.changed
    }

    /// Shows the playback state as unknown and reads it on the next tick, for a new connection
    /// (root ADR 0238).
    pub(crate) fn invalidate_playback_state(&mut self) {
        self.deck.restart_playback_polling();
    }

    /// What keeps the player of the audio files from answering, if anything (root ADR 0262).
    fn player_fault_label(&self) -> Option<&'static str> {
        #[cfg(not(target_family = "wasm"))]
        {
            let bridge = self.bridge.as_ref()?;
            match bridge.player_state()? {
                PlayerState::Stopped => Some("PLAYER STOPPED"),
                PlayerState::NotResponding => Some("NOT RESPONDING"),
                PlayerState::Running
                    if bridge
                        .player_status()
                        .is_some_and(|status| matches!(status.link, PlayerLink::Refused(_))) =>
                {
                    Some("DAEMON OUTDATED")
                }
                PlayerState::NotStarted | PlayerState::Starting | PlayerState::Running => None,
            }
        }
        #[cfg(target_family = "wasm")]
        None
    }

    /// Whether `Start Player` is offered: the player ran and has ended (root ADR 0262).
    #[must_use]
    pub fn can_start_player(&self) -> bool {
        self.player_fault_label() == Some("PLAYER STOPPED")
    }

    /// Starts the player after it has ended. Nothing plays by itself.
    pub fn start_player(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        if let Some(bridge) = &mut self.bridge {
            self.last_error = None;
            bridge.start_player();
        }
    }

    /// The button that ends a fault of the player: it starts again, or an outdated daemon does.
    fn render_player_recovery(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let (id, label, recover): (_, _, fn(&mut Self)) = match self.player_fault_label()? {
            "PLAYER STOPPED" => ("bgm-start-player", "Start Player", Self::start_player),
            "DAEMON OUTDATED" => ("bgm-restart-daemon", "Restart Daemon", |app| {
                app.trigger_degraded_action(DegradedAction::RestartDaemon);
            }),
            _ => return None,
        };
        let button = small_toggle(id, label, false)
            .debug_selector(move || id.to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                recover(this);
                cx.notify();
            }));
        Some(button)
    }

    /// Returns the state shown at the right of the BGM deck header (root ADR 0238).
    #[must_use]
    pub fn bgm_deck_status_label(&self) -> &'static str {
        if let Some(label) = self.player_fault_label() {
            return label;
        }
        if !self.is_bgm_deck_enabled() {
            return "STOPPED";
        }
        match self.deck.playback().bgm_phase() {
            Some(BgmPlaybackPhase::Playing) => "PLAYING",
            Some(BgmPlaybackPhase::FadingOut) => "FADING OUT",
            Some(BgmPlaybackPhase::Stopped) => "STOPPED",
            None => "UNKNOWN",
        }
    }

    /// Returns the label of the BGM deck's play button (root ADR 0238).
    #[must_use]
    pub fn bgm_deck_play_label(&self) -> &'static str {
        if self.is_bgm_deck_enabled() && self.deck.playback().is_bgm_playing() {
            "Stop"
        } else {
            "Play"
        }
    }

    /// Returns the state shown at the right of the Foley Loops header (root ADR 0238).
    #[must_use]
    pub fn foley_loops_status_label(&self) -> String {
        if let Some(label) = self.player_fault_label() {
            return label.to_string();
        }
        let playing = self.deck.playback().foley_playing_count();
        if !self.is_foley_deck_enabled() {
            "STOPPED".to_string()
        } else if playing > 0 {
            format!("{playing} PLAYING")
        } else if self.has_unknown_foley_loop() {
            "UNKNOWN".to_string()
        } else {
            "STOPPED".to_string()
        }
    }

    /// Returns the state shown in the row of one foley loop (root ADR 0238).
    #[must_use]
    pub fn foley_loop_status_label(&self, track_id: &str) -> &'static str {
        if !self.is_foley_deck_enabled() {
            return "STOPPED LOOP";
        }
        match self.deck.playback().foley(track_id) {
            Some(true) => "PLAYING LOOP",
            Some(false) => "STOPPED LOOP",
            None => "UNKNOWN",
        }
    }

    fn has_unknown_foley_loop(&self) -> bool {
        self.foley_loop_tracks()
            .iter()
            .any(|(id, _)| self.deck.playback().foley(id).is_none())
    }

    /// Returns the notice for a player that does not report the playback state (root ADR 0238).
    #[must_use]
    pub fn playback_unavailable_notice(&self) -> Option<&'static str> {
        (!self.deck.playback().is_from_daemon()).then_some(PLAYBACK_UNAVAILABLE_NOTICE)
    }

    fn render_playback_notice(id: &'static str, notice: &'static str) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .w_full()
            .text_xs()
            .text_color(rgb(TEXT_MUTED))
            .child(notice)
    }

    /// Returns live SE queue status entries (ADR 0041).
    #[must_use]
    pub fn se_queue_statuses(&self) -> Vec<voxid::engine::SeQueueStatusEntry> {
        #[cfg(not(target_family = "wasm"))]
        if let Some(bridge) = &self.bridge
            && bridge.mode() == voxid::engine::RuntimeMode::AttachedClient
        {
            return bridge.with_queues_of_screen(self.deck.cached_se_queue_statuses());
        }
        self.bridge
            .as_ref()
            .and_then(|b| b.se_queue_status(None).ok())
            .unwrap_or_default()
    }

    /// Returns the content state of the bottom SE deck pad area (ADR 0076).
    #[must_use]
    pub fn se_deck_empty_state(&self) -> SeDeckContentState {
        let queues = self.se_queue_statuses();
        if queues.is_empty() {
            return SeDeckContentState::NoQueues;
        }
        let total_se_count = self
            .bridge
            .as_ref()
            .map_or(0, |b| b.config().se_buttons.len());
        if total_se_count == 0 {
            return SeDeckContentState::NoSeButtons;
        }
        let (visible_buttons, _, _) = self.visible_se_buttons();
        if visible_buttons.is_empty() {
            SeDeckContentState::NoFilterMatches
        } else {
            SeDeckContentState::ButtonsVisible
        }
    }

    /// Handles a global keyboard shortcut matching `SeButtonConfig.shortcut` (ADR 0041, ADR 0058).
    pub fn handle_se_shortcut(&mut self, key: &str) -> bool {
        let normalized = key.trim();
        if normalized.is_empty() {
            return false;
        }
        let matched_id = self.bridge.as_ref().and_then(|b| {
            let cfg = b.config();
            cfg.se_buttons
                .iter()
                .find(|btn| {
                    btn.shortcut
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(normalized))
                        && cfg.is_se_queue_input_enabled(&btn.queue_id)
                })
                .map(|btn| btn.id.clone())
        });
        if let Some(btn_id) = matched_id {
            return self.trigger_se_button(&btn_id);
        }
        false
    }

    /// Returns `true` when registered SE buttons exceed `SE_COMPACT_LIST_THRESHOLD` (32) (ADR 0041).
    #[must_use]
    pub fn is_se_compact_mode(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|b| b.config().se_buttons.len() > SE_COMPACT_LIST_THRESHOLD)
    }

    /// Returns filtered SE buttons bounded to at most `SE_PAGE_SIZE` when in compact/paged mode (ADR 0041).
    #[must_use]
    pub fn visible_se_buttons(&self) -> (Vec<voxid::config::SeButtonConfig>, usize, usize) {
        let Some(ref bridge) = self.bridge else {
            return (Vec::new(), 0, 1);
        };
        let query = self.deck.se_search_text().trim().to_ascii_lowercase();
        let filtered: Vec<voxid::config::SeButtonConfig> = bridge
            .config()
            .se_buttons
            .iter()
            .filter(|b| {
                self.layout
                    .se_selected_queue_id()
                    .is_none_or(|qid| b.queue_id == qid)
            })
            .filter(|b| {
                query.is_empty()
                    || b.label.to_ascii_lowercase().contains(&query)
                    || b.id.to_ascii_lowercase().contains(&query)
                    || b.queue_id.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let total = filtered.len();
        if !self.is_se_compact_mode() && total <= SE_COMPACT_LIST_THRESHOLD {
            return (filtered, 0, 1);
        }
        let total_pages = total.div_ceil(SE_PAGE_SIZE).max(1);
        let page = self.deck.se_page_index().min(total_pages - 1);
        let start = page * SE_PAGE_SIZE;
        let end = (start + SE_PAGE_SIZE).min(total);
        (filtered[start..end].to_vec(), page, total_pages)
    }

    fn deck_card_container(id: &'static str, height: f32) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .rounded_md()
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .min_w(px(0.0))
            .h(px(height))
            .flex_shrink_0()
            .overflow_hidden()
    }

    fn deck_list_viewport(
        id: &'static str,
        scroll: bool,
        handle: &gpui::ScrollHandle,
    ) -> gpui::Stateful<gpui::Div> {
        let list = div()
            .id(id)
            .debug_selector(move || id.to_string())
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(6.0));
        if scroll {
            let handle = handle.clone();
            list.flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .track_scroll(&handle)
                .on_scroll(move |event, window, cx| {
                    // GPUI applies the delta before on_scroll. Let the surrounding deck
                    // scroll only once the list was already at the matching edge.
                    let delta = event.delta.pixel_delta(window.line_height()).y;
                    let previous = handle.offset().y - delta;
                    let max = handle.max_offset().y;
                    if (delta < px(0.0) && previous > -max + px(0.5))
                        || (delta > px(0.0) && previous < -px(0.5))
                    {
                        cx.stop_propagation();
                    }
                })
        } else {
            list.flex_shrink_0()
        }
    }

    pub(in crate::app) fn render_bgm_deck_card(
        &self,
        two_columns: bool,
        left_card_width_px: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bgm_enabled = self.is_bgm_deck_enabled();
        let bgm_disabled_reason = self.bgm_deck_disabled_reason();
        let tracks = self.bgm_tracks();
        let active_track = self.deck.selected_bgm_track().map(str::to_string);
        let active_track_name = active_track
            .as_deref()
            .and_then(|aid| tracks.iter().find(|(tid, _)| tid == aid))
            .map(|(_, name)| name.clone());
        let is_playing = bgm_enabled && self.deck.playback().is_bgm_playing();
        let status_label = self.bgm_deck_status_label();
        let play_label = self.bgm_deck_play_label();
        let sounding = matches!(status_label, "PLAYING" | "FADING OUT");
        let playback_notice = self.playback_unavailable_notice().filter(|_| bgm_enabled);
        let mode = self.desired_config.bgm_deck.transition_mode;
        let fade_sec = self.desired_config.bgm_deck.fade_seconds;

        let mut track_row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap_1();
        for (tid, tname) in tracks {
            let tid_ctx = tid.clone();
            let on_right_click =
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.root_focus.focus(window, cx);
                    let x: f32 = event.position.x.into();
                    let y: f32 = event.position.y.into();
                    this.open_deck_track_context_menu(TrackDeck::Bgm, tid_ctx.clone(), x, y);
                    cx.notify();
                });
            if bgm_enabled {
                let selected = active_track.as_deref() == Some(tid.as_str());
                let tid_click = tid.clone();
                let tid_key = tid.clone();
                let tid_dbg = tid.clone();
                track_row = track_row.child(
                    small_toggle(format!("bgm-track-{tid}"), tname, selected)
                        .debug_selector(move || format!("bgm-track-{tid_dbg}"))
                        .max_w_full()
                        .truncate()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bgm_switch_track(&tid_click);
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Right, on_right_click)
                        .on_key_down(cx.listener(
                            move |this, event: &gpui::KeyDownEvent, _, cx| {
                                if this.is_deck_track_delete_key(event) {
                                    this.remove_bgm_track(&tid_key);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            },
                        )),
                );
            } else {
                let tid_dbg = tid.clone();
                track_row = track_row.child(
                    small_toggle_disabled(format!("bgm-track-{tid}"), tname)
                        .debug_selector(move || format!("bgm-track-{tid_dbg}"))
                        .max_w_full()
                        .truncate()
                        .on_mouse_down(MouseButton::Right, on_right_click),
                );
            }
        }

        let header_row = div()
            .id("bgm-deck-header")
            .debug_selector(|| "bgm-deck-header".to_string())
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if bgm_enabled {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    }))
                    .child("BGM Deck"),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if sounding { TEXT_INFO } else { TEXT_MUTED }))
                    .child(status_label),
            )
            .children(self.render_player_recovery(cx));

        let bgm_controls = if bgm_enabled {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    small_toggle("bgm-deck-play", play_label, is_playing)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.deck.playback().is_bgm_playing() {
                                this.bgm_stop();
                            } else {
                                this.bgm_play();
                            }
                            cx.notify();
                        }))
                        .debug_selector(|| "bgm-deck-play".to_string()),
                )
                .child(
                    small_toggle(
                        "bgm-mode-instant",
                        "Instant",
                        mode == voxid::config::BgmTransitionMode::Instant,
                    )
                    .debug_selector(|| "bgm-mode-instant".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bgm_set_transition_mode(voxid::config::BgmTransitionMode::Instant);
                        cx.notify();
                    })),
                )
                .child(
                    small_toggle(
                        "bgm-mode-fade",
                        "Fade",
                        mode == voxid::config::BgmTransitionMode::Fade,
                    )
                    .debug_selector(|| "bgm-mode-fade".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bgm_set_transition_mode(voxid::config::BgmTransitionMode::Fade);
                        cx.notify();
                    })),
                )
                .child(
                    small_toggle("bgm-fade-dec", "-0.5s", false)
                        .debug_selector(|| "bgm-fade-dec".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let shown = this.desired_config.bgm_deck.fade_seconds;
                            this.bgm_set_fade_seconds(shown - 0.5);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!("{fade_sec:.1}s")),
                )
                .child(
                    small_toggle("bgm-fade-inc", "+0.5s", false)
                        .debug_selector(|| "bgm-fade-inc".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let shown = this.desired_config.bgm_deck.fade_seconds;
                            this.bgm_set_fade_seconds(shown + 0.5);
                            cx.notify();
                        })),
                )
        } else {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    small_toggle_disabled("bgm-deck-play", "Play")
                        .debug_selector(|| "bgm-deck-play".to_string()),
                )
                .child(
                    small_toggle_disabled("bgm-mode-instant", "Instant")
                        .debug_selector(|| "bgm-mode-instant".to_string()),
                )
                .child(
                    small_toggle_disabled("bgm-mode-fade", "Fade")
                        .debug_selector(|| "bgm-mode-fade".to_string()),
                )
                .child(
                    small_toggle_disabled("bgm-fade-dec", "-0.5s")
                        .debug_selector(|| "bgm-fade-dec".to_string()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(format!("{fade_sec:.1}s")),
                )
                .child(
                    small_toggle_disabled("bgm-fade-inc", "+0.5s")
                        .debug_selector(|| "bgm-fade-inc".to_string()),
                )
        };

        let status_row = if let Some(reason) = bgm_disabled_reason {
            div()
                .id("bgm-deck-disabled-reason")
                .debug_selector(|| "bgm-deck-disabled-reason".to_string())
                .w_full()
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child(reason)
        } else {
            let track_summary = match active_track_name {
                Some(name) => format!("Active: {name} (Loop)"),
                None => "No track selected".to_string(),
            };
            div()
                .id("bgm-deck-track-summary")
                .debug_selector(|| "bgm-deck-track-summary".to_string())
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .child(track_summary),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(48.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .overflow_hidden()
                        .child(div().h_full().w_full().bg(rgb(if is_playing {
                            ACCENT_GREEN
                        } else {
                            BORDER_SUBTLE
                        }))),
                )
        };

        let fixed_header = height >= DECK_FIXED_HEADER_HEIGHT_PX;
        let fixed_controls = height >= DECK_FIXED_CONTROLS_HEIGHT_PX;
        let card = Self::deck_card_container("bgm-deck-card", height)
            .when(!fixed_header, |card| card.overflow_y_scroll())
            .drag_over::<DraggedAsset>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
            })
            .on_drop(cx.listener(|this, dragged: &DraggedAsset, _, cx| {
                let entry = AudioAssetEntry {
                    id: dragged.asset_id.clone(),
                    name: dragged.name.clone(),
                    path: dragged.path.clone(),
                    category: dragged.category,
                    is_manual: false,
                };
                this.start_add_asset(&entry, DeckAddTarget::Bgm);
                cx.notify();
            }))
            .child(header_row.flex_shrink_0());
        let controls = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(6.0))
            .child(bgm_controls.flex_shrink_0())
            .child(status_row.flex_shrink_0())
            .when_some(playback_notice, |controls, notice| {
                controls.child(Self::render_playback_notice(
                    "bgm-deck-playback-unavailable",
                    notice,
                ))
            });
        let list = Self::deck_list_viewport(
            "bgm-track-scroll",
            fixed_header,
            self.deck.bgm_list_scroll(),
        );
        let card = if fixed_controls {
            card.child(list.child(track_row)).child(controls)
        } else {
            card.child(list.child(track_row).child(controls))
        };

        if two_columns {
            card.w(px(left_card_width_px)).flex_shrink_0()
        } else {
            card.w_full().flex_shrink_0()
        }
    }

    pub(in crate::app) fn render_foley_loops_card(
        &self,
        fixed_width_px: Option<f32>,
        height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tracks = &self.desired_config.foley_loops.tracks;
        let foley_enabled = self.is_foley_deck_enabled();
        let status_label = self.foley_loops_status_label();
        let any_playing = foley_enabled && self.deck.playback().foley_playing_count() > 0;
        let playback_notice = self
            .playback_unavailable_notice()
            .filter(|_| foley_enabled && !tracks.is_empty());
        // The mixer input that carries every foley loop, so that its strip is one click away.
        let deck_cid = self
            .desired_config
            .inputs
            .iter()
            .position(|d| d.source_kind == InputSourceKind::FoleyLoops)
            .map(|idx| ChannelId(idx as u32));

        let header_row = div()
            .id("foley-loops-header")
            .debug_selector(|| "foley-loops-header".to_string())
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if foley_enabled {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    }))
                    .child("Foley Loops"),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(if any_playing { TEXT_INFO } else { TEXT_MUTED }))
                    .child(status_label),
            );

        let mut list = div()
            .id("foley-loops-list")
            .debug_selector(|| "foley-loops-list".to_string())
            .w_full()
            .flex()
            .flex_col()
            .gap_1();

        if tracks.is_empty() {
            list = list.child(
                div()
                    .id("foley-loops-empty")
                    .debug_selector(|| "foley-loops-empty".to_string())
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("Drop audio assets here or add Recorded audio."),
            );
        } else {
            for track in tracks {
                let id = track.id.clone();
                let name = track.name.clone();
                let mode = track.playback_mode;
                let (mode_label, next_mode) = match mode {
                    FoleyPlaybackMode::Loop => ("Loop", FoleyPlaybackMode::OneShot),
                    FoleyPlaybackMode::OneShot => ("One Shot", FoleyPlaybackMode::Loop),
                };
                let mode_id = id.clone();
                let mode_dbg = id.clone();
                let mode_button = small_toggle(
                    format!("foley-mode-{id}"),
                    mode_label,
                    mode == FoleyPlaybackMode::OneShot,
                )
                .flex_shrink_0()
                .debug_selector(move || format!("foley-mode-{mode_dbg}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dispatch_with_undo(StateAction::SetFoleyPlaybackMode {
                        id: mode_id.clone(),
                        mode: next_mode,
                    });
                    cx.notify();
                }));
                let playing = foley_enabled && self.deck.playback().is_foley_playing(&id);
                let row_label = self.foley_loop_status_label(&id);
                let row_dbg = id.clone();
                let select_dbg = id.clone();
                let play_dbg = id.clone();
                let key_id = id.clone();
                let ctx_id = id.clone();

                let select_btn = small_toggle(format!("foley-select-{id}"), name, false)
                    .flex_1()
                    .min_w(px(WCAG_TARGET_MIN_PX))
                    .max_w_full()
                    .truncate()
                    .debug_selector(move || format!("foley-select-{select_dbg}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(cid) = deck_cid {
                            this.state.selected_target = Some(SelectionTarget::Channel(cid));
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.root_focus.focus(window, cx);
                            let x: f32 = event.position.x.into();
                            let y: f32 = event.position.y.into();
                            this.open_deck_track_context_menu(
                                TrackDeck::Foley,
                                ctx_id.clone(),
                                x,
                                y,
                            );
                            cx.notify();
                        }),
                    )
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if this.is_deck_track_delete_key(event) {
                            this.remove_foley_track(&key_id);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }));

                let play_btn = if foley_enabled {
                    let play_id = id.clone();
                    small_toggle(
                        format!("foley-play-{id}"),
                        if playing { "Stop" } else { "Play" },
                        playing,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_foley_loop(&play_id);
                        cx.notify();
                    }))
                } else {
                    small_toggle_disabled(format!("foley-play-{id}"), "Play")
                }
                .debug_selector(move || format!("foley-play-{play_dbg}"));

                list = list.child(
                    div()
                        .id(format!("foley-row-{id}"))
                        .debug_selector(move || format!("foley-row-{row_dbg}"))
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(select_btn)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(if playing {
                                            TEXT_INFO
                                        } else {
                                            TEXT_MUTED
                                        }))
                                        .child(row_label),
                                )
                                .flex_shrink_0()
                                .child(mode_button)
                                .child(play_btn),
                        ),
                );
            }
        }

        let fixed_header = height >= DECK_FIXED_HEADER_HEIGHT_PX;
        let card = Self::deck_card_container("foley-loops-card", height)
            .when(!fixed_header, |card| card.overflow_y_scroll())
            .drag_over::<DraggedAsset>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
            })
            .on_drop(cx.listener(|this, dragged: &DraggedAsset, _, cx| {
                let entry = AudioAssetEntry {
                    id: dragged.asset_id.clone(),
                    name: dragged.name.clone(),
                    path: dragged.path.clone(),
                    category: dragged.category,
                    is_manual: false,
                };
                this.start_add_asset(&entry, DeckAddTarget::Foley);
                cx.notify();
            }))
            .child(header_row.flex_shrink_0())
            .when_some(self.foley_deck_disabled_reason(), |card, reason| {
                card.child(
                    div()
                        .id("foley-loops-disabled-reason")
                        .debug_selector(|| "foley-loops-disabled-reason".to_string())
                        .w_full()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(reason),
                )
            })
            .when_some(playback_notice, |card, notice| {
                card.child(Self::render_playback_notice(
                    "foley-loops-playback-unavailable",
                    notice,
                ))
            })
            .child(
                Self::deck_list_viewport(
                    "foley-track-scroll",
                    fixed_header,
                    self.deck.foley_list_scroll(),
                )
                .child(list.flex_shrink_0()),
            );

        if let Some(width_px) = fixed_width_px {
            card.w(px(width_px)).flex_shrink_0()
        } else {
            card.w_full().flex_shrink_0()
        }
    }

    pub(in crate::app) fn render_se_queues_card(
        &mut self,
        two_columns: bool,
        height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let se_any_enabled = self.is_se_deck_enabled();
        let se_disabled_reason = self.se_deck_disabled_reason();
        let queues = self.deck.cached_se_queue_statuses();
        let total_se_count = self
            .bridge
            .as_ref()
            .map_or(0, |b| b.config().se_buttons.len());
        let compact_mode = self.is_se_compact_mode();
        let (visible_buttons, page, total_pages) = self.visible_se_buttons();
        let (bridge_enabled, bridge_port, bridge_addr) = self.bridge.as_ref().map_or(
            (false, voxid::config::DEFAULT_LOCAL_BRIDGE_PORT, None),
            |b| {
                let cfg = &b.config().local_bridge;
                // The daemon owns the local bridge; the GUI does not know its bound address.
                (cfg.enabled, cfg.port, None)
            },
        );
        let bridge_pres = stream_deck_bridge_presentation(bridge_enabled, bridge_port, bridge_addr);
        let se_more_open = matches!(
            self.active_context_menu(),
            Some(ContextMenuState::Overflow {
                menu_id: "se-queues-more-menu",
                ..
            })
        );
        let bridge_abnormal = bridge_enabled && !bridge_pres.is_active;

        // The SE overflow menu is available while the body scrolls (root ADR 0271).
        // Normal Stream Deck Bridge status lives in Settings -> Advanced; show warning badge only if abnormal.
        let se_queues_header = div()
            .id("se-queues-header")
            .debug_selector(|| "se-queues-header".to_string())
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(if se_any_enabled {
                                TEXT_PRIMARY
                            } else {
                                TEXT_MUTED
                            }))
                            .child(format!("SE Queues ({total_se_count})")),
                    )
                    .when(bridge_abnormal, |row| {
                        row.child(
                            div()
                                .id("se-bridge-warning-badge")
                                .debug_selector(|| "se-bridge-warning-badge".to_string())
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(ACCENT_AMBER))
                                .bg(rgb(BG_WARN_SURFACE))
                                .text_xs()
                                .text_color(rgb(TEXT_WARN))
                                .child("Bridge Offline"),
                        )
                    }),
            )
            .child(
                div().flex().items_center().gap_1().child(
                    overflow_menu_trigger(
                        OverflowMenuSpec {
                            trigger_id: "se-queues-more-trigger",
                            trigger_label: "...",
                            menu_id: "se-queues-more-menu",
                        },
                        se_more_open,
                    )
                    .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                        let pos = ev.position();
                        let _ = this.toggle_overflow_menu(
                            "se-queues-more-menu",
                            (f32::from(pos.x) - 180.0).max(8.0),
                            (f32::from(pos.y) - 120.0).max(8.0),
                        );
                        cx.notify();
                    })),
                ),
            );

        let fixed_header = height >= DECK_FIXED_HEADER_HEIGHT_PX;
        let fixed_controls = height >= DECK_FIXED_CONTROLS_HEIGHT_PX;
        let mut card = Self::deck_card_container("se-queues-card", height)
            .when(!fixed_header, |card| card.overflow_y_scroll())
            .drag_over::<DraggedAsset>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
            })
            .on_drop(cx.listener(|this, dragged: &DraggedAsset, _, cx| {
                let entry = AudioAssetEntry {
                    id: dragged.asset_id.clone(),
                    name: dragged.name.clone(),
                    path: dragged.path.clone(),
                    category: dragged.category,
                    is_manual: false,
                };
                let target = this.selected_se_pad_target();
                this.start_add_asset(&entry, target);
                cx.notify();
            }))
            .child(se_queues_header.flex_shrink_0());
        if let Some(reason) = se_disabled_reason {
            card = card.child(
                div()
                    .id("se-deck-disabled-reason")
                    .debug_selector(|| "se-deck-disabled-reason".to_string())
                    .w_full()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(reason),
            );
        }

        let mut body = Self::deck_list_viewport(
            "se-content-scroll",
            fixed_header,
            self.deck.se_list_scroll(),
        );
        {
            if !queues.is_empty() {
                let mut status_row = div()
                    .id("se-queues-status-row")
                    .debug_selector(|| "se-queues-status-row".to_string())
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0));
                for q in queues {
                    let qid_dbg = q.queue_id.clone();
                    let qid_pill_dbg = q.queue_id.clone();
                    let q_enabled = self.is_se_queue_enabled(&q.queue_id);
                    let clr_btn = if q_enabled {
                        self.se_clear_button(format!("se-clr-{}", q.queue_id), &q.queue_id, cx)
                            .debug_selector(move || format!("se-clr-{qid_dbg}"))
                    } else {
                        small_toggle_disabled(format!("se-clr-{}", q.queue_id), "Clear")
                            .debug_selector(move || format!("se-clr-{qid_dbg}"))
                    };
                    let pill = div()
                        .id(format!("se-queue-pill-{}", q.queue_id))
                        .debug_selector(move || format!("se-queue-pill-{qid_pill_dbg}"))
                        .min_w(px(140.0))
                        .flex_1()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(if q.active > 0 {
                            ACCENT_GREEN
                        } else {
                            BORDER_SUBTLE
                        }))
                        .rounded_sm()
                        .px(px(7.0))
                        .py(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .child(q.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(format!("Q:{}", q.queued)),
                                        )
                                        .child(clr_btn)
                                        .flex_shrink_0(),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(if q.active > 0 {
                                    ACCENT_GREEN
                                } else {
                                    TEXT_MUTED
                                }))
                                .child(if q.active > 0 {
                                    format!("Playing: {}", q.active)
                                } else {
                                    "Idle".to_string()
                                }),
                        )
                        .when(q_enabled, |el| {
                            let qid_drop = q.queue_id.clone();
                            el.drag_over::<DraggedAsset>(|style, _, _, _| {
                                style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
                            })
                            .on_drop(cx.listener(
                                move |this, dragged: &DraggedAsset, _, cx| {
                                    cx.stop_propagation();
                                    let entry = AudioAssetEntry {
                                        id: dragged.asset_id.clone(),
                                        name: dragged.name.clone(),
                                        path: dragged.path.clone(),
                                        category: dragged.category,
                                        is_manual: false,
                                    };
                                    this.start_add_asset(
                                        &entry,
                                        DeckAddTarget::SePad {
                                            preferred_queue_id: Some(qid_drop.clone()),
                                        },
                                    );
                                    cx.notify();
                                },
                            ))
                        });
                    status_row = status_row.child(pill);
                }
                body = body.child(status_row.flex_shrink_0());
            }

            let mut left_toolbar = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    small_toggle(
                        "se-filter-all",
                        format!("All ({total_se_count})"),
                        self.layout.se_selected_queue_id().is_none(),
                    )
                    .debug_selector(|| "se-filter-all".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.layout.select_se_queue(None);
                        this.deck.show_first_se_page();
                        this.persist_ui_layout();
                        cx.notify();
                    })),
                );
            for q in queues {
                let qid_sel = q.queue_id.clone();
                let qid_dbg = q.queue_id.clone();
                let is_sel = self.layout.se_selected_queue_id() == Some(q.queue_id.as_str());
                left_toolbar = left_toolbar.child(
                    small_toggle(format!("se-q-{}", q.queue_id), q.name.clone(), is_sel)
                        .debug_selector(move || format!("se-q-{qid_dbg}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.layout.select_se_queue(Some(qid_sel.clone()));
                            this.deck.show_first_se_page();
                            this.persist_ui_layout();
                            cx.notify();
                        })),
                );
            }

            let search_label = if self.deck.se_search_text().is_empty() {
                "Filter SE...".to_string()
            } else {
                format!("Filter: {}", self.deck.se_search_text())
            };
            let mut right_toolbar = div().flex().items_center().gap_2().flex_shrink_0().child(
                small_toggle_with_icon(
                    "se-search-box",
                    render_svg_icon(
                        IconKind::Search,
                        ICON_SIZE_SM_PX,
                        if self.deck.is_se_search_focused() {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_MUTED
                        },
                    ),
                    search_label,
                    self.deck.is_se_search_focused(),
                )
                .debug_selector(|| "se-search-box".to_string())
                .role(gpui::Role::SearchInput)
                .accessibility_id("se-search-box")
                .aria_label("Filter SE")
                .aria_value(self.deck.se_search_text().to_string())
                .aria_placeholder("Filter SE...")
                .min_w(px(SE_SEARCH_BOX_MIN_WIDTH_PX))
                .flex_shrink_0()
                .justify_start()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.deck.toggle_se_search();
                    cx.notify();
                })),
            );
            if !self.deck.se_search_text().is_empty() {
                right_toolbar = right_toolbar.child(
                    small_icon_toggle(
                        "se-search-clear",
                        render_close_icon(TEXT_MUTED),
                        "Clear SE Search",
                        false,
                    )
                    .debug_selector(|| "se-search-clear".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.deck.clear_se_search_text();
                        cx.notify();
                    })),
                );
            }
            if compact_mode {
                right_toolbar = right_toolbar
                    .child(
                        small_icon_toggle(
                            "se-page-prev",
                            render_svg_icon(IconKind::ChevronLeft, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Previous SE Page",
                            false,
                        )
                        .debug_selector(|| "se-page-prev".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.deck.show_previous_se_page();
                            cx.notify();
                        })),
                    )
                    .child(div().text_sm().text_color(rgb(TEXT_MUTED)).child(format!(
                        "{}/{}",
                        page + 1,
                        total_pages
                    )))
                    .child(
                        small_icon_toggle(
                            "se-page-next",
                            render_svg_icon(IconKind::ChevronRight, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                            "Next SE Page",
                            false,
                        )
                        .debug_selector(|| "se-page-next".to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.deck.show_next_se_page(total_pages);
                            cx.notify();
                        })),
                    );
            }

            let se_pads_toolbar = div()
                .id("se-pads-toolbar")
                .debug_selector(|| "se-pads-toolbar".to_string())
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(left_toolbar)
                .child(right_toolbar);
            if fixed_controls {
                card = card.child(se_pads_toolbar.flex_shrink_0());
            } else {
                body = body.child(se_pads_toolbar.flex_shrink_0());
            }

            let content_state = if queues.is_empty() {
                SeDeckContentState::NoQueues
            } else if total_se_count == 0 {
                SeDeckContentState::NoSeButtons
            } else if visible_buttons.is_empty() {
                SeDeckContentState::NoFilterMatches
            } else {
                SeDeckContentState::ButtonsVisible
            };

            match content_state {
                SeDeckContentState::NoQueues => {
                    body = body.child(
                        div()
                            .id("se-deck-empty-no-queue")
                            .debug_selector(|| "se-deck-empty-no-queue".to_string())
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                                "No SE queues yet. Add an SE Queue to trigger soundboard pads.",
                            ))
                            .child(
                                small_toggle("se-empty-add-queue", "+ Add SE Queue", false)
                                    .debug_selector(|| "se-empty-add-queue".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_se_queue_from_deck();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                small_toggle("se-empty-open-assets", "Open Assets", false)
                                    .debug_selector(|| "se-empty-open-assets".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.layout.select_sidebar_tab(SidebarTab::Assets);
                                        this.persist_ui_layout();
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                SeDeckContentState::NoSeButtons => {
                    body = body.child(
                        div()
                            .id("se-deck-empty-no-pads")
                            .debug_selector(|| "se-deck-empty-no-pads".to_string())
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("No SE pads yet. Click + SE on SFX or Recorded items in the Assets tab."),
                            )
                            .child(
                                small_toggle("se-empty-open-assets", "Open Assets", false)
                                    .debug_selector(|| "se-empty-open-assets".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.layout.select_sidebar_tab(SidebarTab::Assets);
                                        this.persist_ui_layout();
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                SeDeckContentState::NoFilterMatches => {
                    body = body.child(
                        div()
                            .id("se-deck-empty-no-matches")
                            .debug_selector(|| "se-deck-empty-no-matches".to_string())
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("No matching SE buttons."),
                            )
                            .child(
                                small_toggle("se-filter-reset", "Reset Filter", false)
                                    .debug_selector(|| "se-filter-reset".to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.layout.select_se_queue(None);
                                        this.deck.clear_se_search_text();
                                        this.persist_ui_layout();
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                SeDeckContentState::ButtonsVisible => {
                    let mut pad_list = div()
                        .id("se-pad-list")
                        .debug_selector(|| "se-pad-list".to_string())
                        .w_full()
                        .flex_shrink_0()
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0));
                    for btn in visible_buttons {
                        let bid = btn.id.clone();
                        let bid_ctx = btn.id.clone();
                        let bid_key = btn.id.clone();
                        let bid_dbg = btn.id.clone();
                        let enabled = self.is_se_queue_enabled(&btn.queue_id);
                        let on_right_click =
                            cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.root_focus.focus(window, cx);
                                let x: f32 = event.position.x.into();
                                let y: f32 = event.position.y.into();
                                this.open_se_pad_context_menu(bid_ctx.clone(), x, y);
                                cx.notify();
                            });
                        if compact_mode {
                            let label = match btn.shortcut {
                                Some(ref k) => format!("[{k}] {}", btn.label),
                                None => btn.label.clone(),
                            };
                            let pad = if enabled {
                                small_toggle(format!("se-pad-{}", btn.id), label, false)
                                    .debug_selector(move || format!("se-pad-{bid_dbg}"))
                                    .min_w(px(145.0))
                                    .max_w_full()
                                    .truncate()
                                    .justify_start()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_se_button(&bid);
                                        cx.notify();
                                    }))
                                    .on_mouse_down(MouseButton::Right, on_right_click)
                                    .on_key_down(cx.listener(
                                        move |this, event: &gpui::KeyDownEvent, _, cx| {
                                            let key = event.keystroke.key.as_str();
                                            let mods = event.keystroke.modifiers;
                                            if !this.is_text_input_focused()
                                                && this.active_overlay_kind() == OverlayKind::None
                                                && !mods.control
                                                && !mods.platform
                                                && !mods.alt
                                                && !mods.shift
                                                && !mods.function
                                                && matches!(key, "delete" | "backspace")
                                            {
                                                this.remove_se_button(&bid_key);
                                                cx.stop_propagation();
                                                cx.notify();
                                            }
                                        },
                                    ))
                            } else {
                                small_toggle_disabled(format!("se-pad-{}", btn.id), label)
                                    .debug_selector(move || format!("se-pad-{bid_dbg}"))
                                    .min_w(px(145.0))
                                    .max_w_full()
                                    .truncate()
                                    .on_mouse_down(MouseButton::Right, on_right_click)
                            };
                            pad_list = pad_list.child(pad);
                        } else {
                            let queue_name = queues
                                .iter()
                                .find(|q| q.queue_id == btn.queue_id)
                                .map_or_else(|| btn.queue_id.clone(), |q| q.name.clone());
                            let title = match btn.shortcut {
                                Some(ref k) => format!("[{k}] {}", btn.label),
                                None => btn.label.clone(),
                            };
                            let base = div()
                                .id(format!("se-pad-{}", btn.id))
                                .debug_selector(move || format!("se-pad-{bid_dbg}"))
                                .min_w(px(116.0))
                                .max_w_full()
                                .min_h(px(WCAG_TARGET_MIN_PX))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .bg(rgb(BG_TRACK))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(if enabled {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_MUTED
                                        }))
                                        .truncate()
                                        .child(title.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(queue_name),
                                );
                            let pad = if enabled {
                                let pad_palette =
                                    control_visual_palette(ControlVisualKind::MenuItem);
                                crate::ui::apply_focus_ring(
                                    apply_interactive_feedback(base, pad_palette)
                                        .role(gpui::Role::Button)
                                        .accessibility_id(format!("se-pad-{}", btn.id))
                                        .aria_label(title),
                                    true,
                                    true,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.trigger_se_button(&bid);
                                    cx.notify();
                                }))
                                .on_mouse_down(MouseButton::Right, on_right_click)
                                .on_key_down(cx.listener(
                                    move |this, event: &gpui::KeyDownEvent, _, cx| {
                                        let key = event.keystroke.key.as_str();
                                        let mods = event.keystroke.modifiers;
                                        if !this.is_text_input_focused()
                                            && this.active_overlay_kind() == OverlayKind::None
                                            && !mods.control
                                            && !mods.platform
                                            && !mods.alt
                                            && !mods.shift
                                            && !mods.function
                                            && matches!(key, "delete" | "backspace")
                                        {
                                            this.remove_se_button(&bid_key);
                                            cx.stop_propagation();
                                            cx.notify();
                                        }
                                    },
                                ))
                            } else {
                                apply_disabled_feedback(base)
                                    .role(gpui::Role::Button)
                                    .accessibility_id(format!("se-pad-{}", btn.id))
                                    .aria_label(title)
                                    .tab_stop(false)
                                    .on_mouse_down(MouseButton::Right, on_right_click)
                            };
                            pad_list = pad_list.child(pad);
                        }
                    }
                    body = body.child(pad_list);
                }
            }
        }

        let card = card.child(body);
        if two_columns {
            card.flex_1().min_w(px(0.0))
        } else {
            card.w_full().flex_shrink_0()
        }
    }

    /// Shows or hides the bottom deck and returns whether that changed. Hiding it also releases the
    /// SE search input and closes context menus, whose anchors disappear with the deck. The caller
    /// saves with `persist_ui_layout()` (root ADR 0232).
    pub(crate) fn set_bottom_deck_visible(&mut self, visible: bool) -> bool {
        if !self.layout.set_bottom_deck_visible(visible) {
            return false;
        }
        if !visible {
            self.release_bottom_deck_input();
        }
        true
    }

    /// Ends the SE search and closes context menus after the deck was hidden (root ADR 0232).
    pub(in crate::app) fn release_bottom_deck_input(&mut self) {
        self.deck.end_se_search();
        self.close_all_context_menus();
    }

    /// Opens the bottom deck with the SE card expanded, and saves the layout (root ADR 0232).
    pub(in crate::app) fn reveal_se_deck(&mut self) {
        self.layout.expand_se_panel();
        self.set_bottom_deck_visible(true);
        self.persist_ui_layout();
    }

    /// Summarizes playback from the same state as the deck cards (root ADR 0232).
    pub(in crate::app) fn deck_playing_summary(&self) -> DeckPlayingSummary {
        DeckPlayingSummary {
            bgm: matches!(
                self.deck.playback().bgm_phase(),
                Some(BgmPlaybackPhase::Playing | BgmPlaybackPhase::FadingOut)
            ),
            foley: self.deck.playback().foley_playing_count() > 0,
            se: DeckPlayingSummary::se_is_sounding(self.deck.cached_se_queue_statuses()),
        }
    }

    /// Height of the three-pane bottom deck after clamping to the window (root ADR 0222 cached region style).
    pub(in crate::app) fn bottom_deck_effective_height_px(&self) -> f32 {
        let desired_h = clamp_deck_height(self.layout.deck_height_px());
        match *self.layout.window_root_bounds().borrow() {
            Some(b) => effective_panel_height(
                desired_h,
                DECK_HEIGHT_MIN_PX,
                (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0),
                MAIN_PANE_MIN_HEIGHT_PX,
            ),
            None => desired_h,
        }
    }

    pub(in crate::app) fn render_bottom_bgm_se_deck(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_bottom_bgm_se_deck_for_reflow(false, window, cx)
    }

    pub(in crate::app) fn render_bottom_bgm_se_deck_for_reflow(
        &mut self,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_RENDER_BGM_SE_DECK);
        let available_width_px = {
            let vp_w = f32::from(window.viewport_size().width);
            if vp_w.is_finite() && vp_w > 0.0 {
                vp_w
            } else {
                match *self.layout.window_root_bounds().borrow() {
                    Some(b) => f32::from(b.size.width),
                    None => 1280.0,
                }
            }
        };
        let deck_layout = plan_bottom_deck_cards_layout(available_width_px);
        let effective_h = self.bottom_deck_effective_height_px();
        let row_height = (effective_h - 2.0 * DECK_OUTER_PADDING_Y_PX - 1.0).max(0.0);
        let stacked_height = DECK_STACKED_CARD_HEIGHT_PX;

        let cards_grid = if narrow {
            let bgm_card = self.render_bgm_deck_card(false, 0.0, stacked_height, cx);
            let foley_card = self.render_foley_loops_card(None, stacked_height, cx);
            let se_card = self.render_se_queues_card(false, stacked_height, cx);
            div()
                .id("deck-cards-grid")
                .debug_selector(|| "deck-cards-grid".to_string())
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bgm_card)
                .child(foley_card)
                .child(se_card)
        } else {
            match deck_layout.mode {
                BottomDeckCardsMode::ThreeColumns => {
                    let bgm_card = self.render_bgm_deck_card(
                        true,
                        deck_layout.bgm_card_width_px,
                        row_height,
                        cx,
                    );
                    let foley_card = self.render_foley_loops_card(
                        Some(deck_layout.foley_card_width_px),
                        row_height,
                        cx,
                    );
                    let se_card = self.render_se_queues_card(true, row_height, cx);
                    div()
                        .id("deck-cards-grid")
                        .debug_selector(|| "deck-cards-grid".to_string())
                        .flex()
                        .flex_row()
                        .items_stretch()
                        .gap(px(DECK_COLUMN_GAP_PX))
                        .flex_1()
                        .min_h(px(0.0))
                        .h_full()
                        .overflow_hidden()
                        .child(bgm_card)
                        .child(foley_card)
                        .child(se_card)
                }
                BottomDeckCardsMode::TwoColumnsStackedLeft => {
                    let bgm_card = self.render_bgm_deck_card(false, 0.0, stacked_height, cx);
                    let foley_card = self.render_foley_loops_card(None, stacked_height, cx);
                    let se_card = self.render_se_queues_card(true, row_height, cx);
                    let left_col = div()
                        .id("deck-left-stacked-col")
                        .debug_selector(|| "deck-left-stacked-col".to_string())
                        .w(px(deck_layout.bgm_card_width_px))
                        .flex_shrink_0()
                        .h_full()
                        .min_h(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .overflow_y_scroll()
                        .child(bgm_card)
                        .child(foley_card);
                    div()
                        .id("deck-cards-grid")
                        .debug_selector(|| "deck-cards-grid".to_string())
                        .flex()
                        .flex_row()
                        .items_stretch()
                        .gap(px(DECK_COLUMN_GAP_PX))
                        .flex_1()
                        .min_h(px(0.0))
                        .h_full()
                        .overflow_hidden()
                        .child(left_col)
                        .child(se_card)
                }
                BottomDeckCardsMode::SingleColumn => {
                    let bgm_card = self.render_bgm_deck_card(false, 0.0, stacked_height, cx);
                    let foley_card = self.render_foley_loops_card(None, stacked_height, cx);
                    let se_card = self.render_se_queues_card(false, stacked_height, cx);
                    div()
                        .id("deck-cards-grid")
                        .debug_selector(|| "deck-cards-grid".to_string())
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .flex_1()
                        .min_h(px(0.0))
                        .h_full()
                        .overflow_y_scroll()
                        .child(bgm_card)
                        .child(foley_card)
                        .child(se_card)
                }
            }
        };

        let deck = div()
            .id("bottom-bgm-se-deck")
            .debug_selector(|| "bottom-bgm-se-deck".to_string())
            .w_full()
            .bg(rgb(BG_PANEL))
            .px(px(DECK_OUTER_PADDING_X_PX))
            .py(px(DECK_OUTER_PADDING_Y_PX))
            .flex()
            .flex_col()
            .child(cards_grid);
        if narrow {
            deck.border_t_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
        } else {
            deck.h(px(effective_h)).flex_shrink_0().overflow_hidden()
        }
    }

    /// Renders the right-click menu of a BGM track pill or foley loop row (ADR 0215, ADR 0223).
    pub(in crate::app) fn render_deck_track_context_menu(
        &self,
        deck: TrackDeck,
        track_id: String,
        x: f32,
        y: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 180.0_f32;
        let menu_h = 84.0_f32;
        let mx = x.clamp(4.0, (vw - menu_w - 4.0).max(4.0));
        let my = y.clamp(4.0, (vh - menu_h - 4.0).max(4.0));
        let (menu_id, move_id, move_label, remove_id, remove_label) = match deck {
            TrackDeck::Bgm => (
                "bgm-track-context-menu",
                "ctx-bgm-track-move",
                "Move to Foley Loops",
                "ctx-bgm-track-remove",
                "Remove BGM Track",
            ),
            TrackDeck::Foley => (
                "foley-track-context-menu",
                "ctx-foley-track-move",
                "Move to BGM Deck",
                "ctx-foley-track-remove",
                "Remove Foley Loop",
            ),
        };
        let move_track_id = track_id.clone();

        ContextMenuFrame::new(menu_id, mx, my)
            .width_px(menu_w)
            .child(
                pill_button_menu_item(move_id, move_label)
                    .debug_selector(move || move_id.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.move_deck_track(deck, &move_track_id);
                        this.close_all_context_menus();
                        cx.notify();
                    })),
            )
            .child(
                pill_button_danger(remove_id, remove_label)
                    .role(gpui::Role::MenuItem)
                    .debug_selector(move || remove_id.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match deck {
                            TrackDeck::Bgm => this.remove_bgm_track(&track_id),
                            TrackDeck::Foley => this.remove_foley_track(&track_id),
                        };
                        this.close_all_context_menus();
                        cx.notify();
                    })),
            )
    }

    /// Renders the `se-pad-context-menu` right-click popover for an SE pad button (ADR 0208).
    pub(in crate::app) fn render_se_pad_context_menu(
        &self,
        button_id: String,
        x: f32,
        y: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 180.0_f32;
        let menu_h = 50.0_f32;
        let mx = x.clamp(4.0, (vw - menu_w - 4.0).max(4.0));
        let my = y.clamp(4.0, (vh - menu_h - 4.0).max(4.0));
        let btn_id = button_id;

        ContextMenuFrame::new("se-pad-context-menu", mx, my)
            .width_px(menu_w)
            .child(
                pill_button_danger("ctx-se-pad-remove", "Remove SE Pad")
                    .role(gpui::Role::MenuItem)
                    .debug_selector(|| "ctx-se-pad-remove".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_se_button(&btn_id);
                        this.close_all_context_menus();
                        cx.notify();
                    })),
            )
    }

    /// Renders the `se-queues-more-menu` overflow popover holding `+ Add SE Queue` and a link to
    /// `Stream Deck Bridge` details in `Settings -> Advanced` (root ADR 0201).
    pub(in crate::app) fn render_se_queues_more_menu(
        &self,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        OverflowMenuFrame::new("se-queues-more-menu", x, y)
            .min_width_px(220.0)
            .child(
                pill_button_menu_item("se-deck-add-queue", "+ Add SE Queue")
                    .debug_selector(|| "se-deck-add-queue".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.add_se_queue_from_deck();
                        this.close_all_context_menus();
                        cx.notify();
                    })),
            )
            .child(
                pill_button_menu_item("se-bridge-open-settings", "Stream Deck Bridge Settings")
                    .debug_selector(|| "se-bridge-open-settings".to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_all_context_menus();
                        this.set_settings_tab(SettingsTab::Advanced);
                        this.open_settings_panel();
                        cx.notify();
                    })),
            )
    }
}
